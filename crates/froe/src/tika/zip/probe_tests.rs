//! The zip drivers against the `wp6-zip` probe vectors
//! (`tests/fixtures/clean-room/wp6-zip/ZipProbe.java`, whose header
//! documents every trace format replayed here). Each case replays the
//! probe's script through froe and rebuilds the same trace.

use std::fmt::Write as _;

use super::buffered::{Buffered, Source};
use super::{IO_EXCEPTION, ZipError, ZipInputStream};
use crate::checksum::{Crc32, crc32};
use crate::clean_room::{self, Case, Outcome};
use crate::zlib::{CompressionLevel, Deflater, FlushMode, Inflater, Strategy, Wrapper};

/// The probe's trace: tokens joined by `;`, runs of one token folded into
/// `TOKEN*COUNT`, and past [`TRACE_LIMIT`] folded tokens only a count and
/// CRC-32 of the rest (`HCOUNT,CRC`).
#[derive(Default)]
pub(super) struct Trace {
    /// Hash past [`WIDE_TRACE_LIMIT`] instead (`TikaZipProbe`'s limit).
    pub(super) wide: bool,
    text: String,
    emitted: usize,
    hidden: Crc32,
    hidden_count: usize,
    last: Option<String>,
    repeat: usize,
}

/// `Trace.LIMIT` in the probe.
const TRACE_LIMIT: usize = 300;
/// `Trace.LIMIT` in `TikaZipProbe`.
const WIDE_TRACE_LIMIT: usize = 4000;

impl Trace {
    pub(super) fn add(&mut self, token: impl Into<String>) {
        let token = token.into();
        if self.last.as_deref() == Some(token.as_str()) {
            self.repeat += 1;
            return;
        }
        self.flush();
        self.last = Some(token);
        self.repeat = 1;
    }

    /// Adds the `;`-terminated tokens of a source log.
    fn add_log(&mut self, log: &str) {
        for token in log.split_terminator(';') {
            self.add(token);
        }
    }

    fn flush(&mut self) {
        if let Some(last) = self.last.take() {
            let mut folded = last;
            if self.repeat > 1 {
                let _ = write!(folded, "*{}", self.repeat);
            }
            folded.push(';');
            let limit = if self.wide {
                WIDE_TRACE_LIMIT
            } else {
                TRACE_LIMIT
            };
            if self.emitted < limit {
                self.text.push_str(&folded);
                self.emitted += 1;
            } else {
                self.hidden.update(folded.as_bytes());
                self.hidden_count += 1;
            }
        }
    }

    pub(super) fn finish(mut self) -> String {
        self.flush();
        if self.hidden_count > 0 {
            let _ = write!(
                self.text,
                "H{},{:x};",
                self.hidden_count,
                self.hidden.finish()
            );
        }
        self.text
    }
}

pub(super) fn thrown(error: &ZipError) -> String {
    match &error.message {
        Some(message) => format!("!{}:{message}", error.class),
        None => format!("!{}", error.class),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[2 * index..2 * index + 2], 16).expect("hex"))
        .collect()
}

fn ints(list: &str) -> Vec<i64> {
    list.split(',')
        .map(|value| value.parse().expect("number"))
        .collect()
}

// ---- ZipInputStream ----

fn zip_trace(archive: &[u8], sizes: &[usize], mask: u64) -> String {
    let mut trace = Trace::default();
    let mut zip = ZipInputStream::new(archive);
    zip.record_source();
    let mut errors = 0;
    let mut size_index = 0;
    let mut entry_index = 0u32;
    let mut steps = 0;
    trace.add(format!("v{}", zip.available()));
    'outer: while steps < 200_000 {
        steps += 1;
        let next = zip.next_entry();
        trace.add_log(&zip.take_source_log());
        let entry = match next {
            Err(error) => {
                trace.add(thrown(&error));
                trace.add(format!("v{}", zip.available()));
                errors += 1;
                if errors >= 3 {
                    break;
                }
                continue;
            }
            Ok(None) => {
                trace.add("END");
                trace.add(format!("v{}", zip.available()));
                break;
            }
            Ok(Some(entry)) => entry,
        };
        let crc = if entry.crc == -1 {
            "-1".to_owned()
        } else {
            format!("{:x}", entry.crc)
        };
        trace.add(format!(
            "E{},{},{},{},{crc}",
            hex(entry.name.as_bytes()),
            entry.method,
            entry.size,
            entry.compressed_size
        ));
        trace.add(format!("v{}", zip.available()));
        let read = (mask >> (entry_index & 63)) & 1 != 0;
        entry_index += 1;
        if !read {
            continue;
        }
        let mut crc = Crc32::new();
        while steps < 200_000 {
            steps += 1;
            let length = sizes[size_index % sizes.len()];
            size_index += 1;
            let mut buffer = vec![0u8; length];
            let result = zip.read(&mut buffer);
            trace.add_log(&zip.take_source_log());
            match result {
                Err(error) => {
                    trace.add(format!("{}@{:x}", thrown(&error), crc.finish()));
                    trace.add(format!("v{}", zip.available()));
                    errors += 1;
                    if errors >= 3 {
                        break 'outer;
                    }
                    continue 'outer;
                }
                Ok(None) => {
                    trace.add(format!("r-1,{:x}", crc.finish()));
                    trace.add(format!("v{}", zip.available()));
                    break;
                }
                Ok(Some(count)) => {
                    crc.update(&buffer[..count]);
                    trace.add(format!("r{count}a{}", zip.available()));
                }
            }
        }
    }
    trace.add(format!("P{}", zip.position()));
    trace.finish()
}

fn zip_case(case: &Case) -> Outcome {
    let mut fields = case.input.split('/');
    let archive = unhex(fields.next().expect("archive"));
    let sizes: Vec<usize> = ints(fields.next().expect("sizes"))
        .into_iter()
        .map(|size| size as usize)
        .collect();
    let mask = u64::from_str_radix(fields.next().expect("mask"), 16).expect("hex mask");
    Outcome::returned(&zip_trace(&archive, &sizes, mask))
}

fn name_case(case: &Case) -> Outcome {
    let (name, _flag) = case.input.split_once('/').expect("name/flag");
    let name = unhex(name);
    // The probe's archive: one STORED entry holding "x" under `name`.
    let mut archive = Vec::new();
    archive.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    archive.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    archive.extend_from_slice(&crc32(b"x").to_le_bytes());
    archive.extend_from_slice(&1u32.to_le_bytes());
    archive.extend_from_slice(&1u32.to_le_bytes());
    archive.extend_from_slice(&(name.len() as u16).to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&name);
    archive.push(b'x');
    Outcome::returned(&match ZipInputStream::new(&archive).next_entry() {
        Ok(Some(entry)) => format!("E{}", hex(entry.name.as_bytes())),
        Ok(None) => "null".to_owned(),
        Err(error) => thrown(&error),
    })
}

#[test]
fn zip_input_stream_matches_the_image_on_hand_built_archives() {
    clean_room::load("wp6-zip/zip.tsv.gz")
        .compare(zip_case)
        .assert_conforms();
}

#[test]
fn zip_input_stream_matches_the_image_on_seeded_random_archives() {
    clean_room::load("wp6-zip/zip-fuzz-seed-20261211.tsv.gz")
        .compare(zip_case)
        .assert_conforms();
}

#[test]
fn entry_names_decode_as_the_image_decodes_them() {
    clean_room::load("wp6-zip/names.tsv.gz")
        .compare(name_case)
        .assert_conforms();
}

// ---- Inflater ----

fn inflater_flags(inflater: &Inflater) -> String {
    let mut flags = String::new();
    if inflater.finished() {
        flags.push('f');
    }
    if inflater.needs_input() {
        flags.push('n');
    }
    if inflater.needs_dictionary() {
        flags.push('d');
    }
    flags
}

fn inflater_state(count: usize, inflater: &Inflater) -> String {
    format!(
        "{count}/{}/{}/{}/{}",
        inflater.remaining(),
        inflater.bytes_read(),
        inflater.bytes_written(),
        inflater_flags(inflater)
    )
}

fn inflater_trace(
    input: &[u8],
    wrapper: Wrapper,
    ins: &[usize],
    outs: &[usize],
    resets: usize,
) -> String {
    let mut trace = Trace::default();
    let mut inflater = Inflater::new(wrapper);
    for round in 0..=resets {
        if round > 0 {
            inflater.reset();
            trace.add("R");
            trace.add(inflater_state(0, &inflater));
        }
        let (mut position, mut in_index, mut out_index, mut calls) = (0, 0, 0, 0);
        let mut crc = Crc32::new();
        let mut failed = false;
        while calls < 100_000 {
            calls += 1;
            if inflater.needs_input() {
                if position >= input.len() && calls > 1 {
                    trace.add("E");
                    break;
                }
                let count = ins[in_index % ins.len()].min(input.len() - position);
                in_index += 1;
                inflater.set_input(&input[position..position + count]);
                position += count;
                trace.add(format!("I{count}"));
            }
            let length = outs[out_index % outs.len()];
            out_index += 1;
            let mut output = vec![0u8; length];
            let count = match inflater.inflate(&mut output) {
                Ok(count) => count,
                Err(error) => {
                    trace.add(format!(
                        "X{}/{}/{}/{}",
                        error.zlib_message(),
                        inflater.remaining(),
                        inflater.bytes_read(),
                        inflater.bytes_written()
                    ));
                    if failed {
                        break;
                    }
                    failed = true;
                    continue;
                }
            };
            crc.update(&output[..count]);
            trace.add(inflater_state(count, &inflater));
            if inflater.finished() || inflater.needs_dictionary() {
                break;
            }
            if count == 0 && length > 0 && position >= input.len() && inflater.needs_input() {
                trace.add("E");
                break;
            }
        }
        trace.add(format!("A{:x}", inflater.adler()));
        trace.add(format!("C{:x}", crc.finish()));
    }
    trace.finish()
}

fn inflater_case(case: &Case) -> Outcome {
    let fields: Vec<&str> = case.input.split('/').collect();
    let sizes =
        |field: &str| -> Vec<usize> { ints(field).into_iter().map(|size| size as usize).collect() };
    let wrapper = if fields[1] == "1" {
        Wrapper::Raw
    } else {
        Wrapper::Zlib
    };
    Outcome::returned(&inflater_trace(
        &unhex(fields[0]),
        wrapper,
        &sizes(fields[2]),
        &sizes(fields[3]),
        fields[4].parse().expect("resets"),
    ))
}

#[test]
fn inflater_matches_the_image_call_by_call() {
    clean_room::load("wp6-zip/inflater.tsv.gz")
        .compare(inflater_case)
        .assert_conforms();
}

#[test]
fn inflater_matches_the_image_on_seeded_random_streams() {
    clean_room::load("wp6-zip/inflater-fuzz-seed-20261211.tsv.gz")
        .compare(inflater_case)
        .assert_conforms();
}

// ---- Deflater ----

/// `IllegalArgumentException` without a message: the image's answer to a
/// bad level in the constructor, a bad strategy, or a bad flush.
const ILLEGAL: &str = "!java.lang.IllegalArgumentException";

fn strategy(value: i64) -> Option<Strategy> {
    match value {
        0 => Some(Strategy::Default),
        1 => Some(Strategy::Filtered),
        2 => Some(Strategy::HuffmanOnly),
        _ => None,
    }
}

fn flush(value: i64) -> Option<FlushMode> {
    match value {
        0 => Some(FlushMode::None),
        2 => Some(FlushMode::Sync),
        3 => Some(FlushMode::Full),
        _ => None,
    }
}

fn deflater_flags(deflater: &Deflater) -> String {
    let mut flags = String::new();
    if deflater.finished() {
        flags.push('f');
    }
    if deflater.needs_input() {
        flags.push('n');
    }
    flags
}

fn level(value: i64) -> Option<CompressionLevel> {
    i32::try_from(value).ok().and_then(CompressionLevel::new)
}

/// One `deflate` call of the script, as its trace token or exception.
fn deflate_call(
    deflater: &mut Deflater,
    length: usize,
    mode: i64,
    output: &mut Vec<u8>,
) -> Result<usize, String> {
    let mode = flush(mode).ok_or_else(|| ILLEGAL.to_owned())?;
    let mut buffer = vec![0u8; length];
    let count = deflater
        .deflate(&mut buffer, mode)
        .map_err(|error| format!("!{}", error.to_string().replacen(": ", ":", 1)))?;
    output.extend_from_slice(&buffer[..count]);
    Ok(count)
}

fn deflater_trace(input: &[u8], script: &str) -> String {
    let mut trace = Trace::default();
    let mut output = Vec::new();
    let mut deflater: Option<Deflater> = None;
    for token in script.split(' ') {
        let (op, argument) = token.split_at(1);
        let step = (|| -> Result<(), String> {
            if op == "n" {
                let values = ints(argument);
                let level = level(values[0]).ok_or_else(|| ILLEGAL.to_owned())?;
                let wrapper = if values[2] == 1 {
                    Wrapper::Raw
                } else {
                    Wrapper::Zlib
                };
                let mut created = Deflater::new(level, wrapper);
                if values[1] != -1 {
                    created.set_strategy(strategy(values[1]).ok_or_else(|| ILLEGAL.to_owned())?);
                }
                deflater = Some(created);
                trace.add("n");
                return Ok(());
            }
            let deflater = deflater.as_mut().expect("the scripts construct first");
            match op {
                "i" => {
                    let (from, to) = argument.split_once('-').expect("range");
                    deflater.set_input(
                        &input[from.parse::<usize>().expect("from")
                            ..to.parse::<usize>().expect("to")],
                    );
                }
                "l" => {
                    let level = level(argument.parse().expect("level")).ok_or_else(|| {
                        "!java.lang.IllegalArgumentException:invalid compression level".to_owned()
                    })?;
                    deflater.set_level(level);
                }
                "s" => deflater.set_strategy(
                    strategy(argument.parse().expect("strategy"))
                        .ok_or_else(|| ILLEGAL.to_owned())?,
                ),
                "f" => deflater.finish(),
                "r" => deflater.reset(),
                "d" => {
                    let values = ints(argument);
                    let count = deflate_call(deflater, values[0] as usize, values[1], &mut output)?;
                    trace.add(format!(
                        "{count}/{}/{}/{}",
                        deflater.bytes_read(),
                        deflater.bytes_written(),
                        deflater_flags(deflater)
                    ));
                }
                "D" | "F" => {
                    let values = ints(argument);
                    let length = values[0] as usize;
                    let mode = if op == "D" { values[1] } else { 0 };
                    let (mut calls, mut total) = (0, 0);
                    while calls < 20_000 {
                        if op == "F" && deflater.finished() {
                            break;
                        }
                        let count = deflate_call(deflater, length, mode, &mut output)?;
                        calls += 1;
                        total += count;
                        if op == "D"
                            && (deflater.finished() || (deflater.needs_input() && count < length))
                        {
                            break;
                        }
                    }
                    trace.add(format!(
                        "{op}{calls}/{total}/{}/{}/{}",
                        deflater.bytes_read(),
                        deflater.bytes_written(),
                        deflater_flags(deflater)
                    ));
                }
                _ => panic!("bad token {token}"),
            }
            Ok(())
        })();
        if let Err(exception) = step {
            trace.add(exception);
        }
    }
    trace.add(if output.len() <= 256 {
        format!("O{}", hex(&output))
    } else {
        format!("O{},{:x}", output.len(), crc32(&output))
    });
    trace.finish()
}

fn deflater_case(case: &Case) -> Outcome {
    let (input, script) = case.input.split_once('/').expect("input/script");
    Outcome::returned(&deflater_trace(&unhex(input), script))
}

#[test]
fn deflater_matches_the_image_call_by_call() {
    clean_room::load("wp6-zip/deflater.tsv.gz")
        .compare(deflater_case)
        .assert_conforms();
}

#[test]
fn deflater_matches_the_image_on_seeded_random_scripts() {
    clean_room::load("wp6-zip/deflater-fuzz-seed-20261211.tsv.gz")
        .compare(deflater_case)
        .assert_conforms();
}

// ---- BufferedInputStream ----

/// The probe's scripted, logging source.
struct ScriptSource {
    data: Vec<u8>,
    position: usize,
    boundaries: bool,
    list: Vec<usize>,
    list_index: usize,
    available: u8,
    throw_at_end: bool,
    end_seen: bool,
    log: String,
}

impl ScriptSource {
    fn cap(&mut self, length: usize) -> usize {
        let mut count = length.min(self.data.len() - self.position);
        if !self.list.is_empty() {
            if self.boundaries {
                let boundary = self
                    .list
                    .iter()
                    .copied()
                    .filter(|&value| value > self.position && value < self.data.len())
                    .min()
                    .unwrap_or(self.data.len());
                count = count.min(boundary - self.position);
            } else {
                count = count.min(self.list[self.list_index % self.list.len()]);
                self.list_index += 1;
            }
        }
        count
    }
}

impl Source for ScriptSource {
    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        let length = buffer.len();
        let result = if length == 0 {
            Some(0)
        } else if self.position >= self.data.len() {
            if self.throw_at_end {
                let _ = write!(self.log, "s{length}:!;");
                return Err(ZipError::new(IO_EXCEPTION, "end"));
            }
            self.end_seen = true;
            None
        } else {
            let count = self.cap(length).max(1);
            buffer[..count].copy_from_slice(&self.data[self.position..self.position + count]);
            self.position += count;
            Some(count)
        };
        let _ = write!(
            self.log,
            "s{length}:{};",
            result.map_or(-1, |count| count as i64)
        );
        Ok(result)
    }

    fn available(&mut self) -> usize {
        let result = match self.available {
            b'z' => 0,
            b'o' => usize::from(!self.end_seen),
            b'w' => 1,
            _ => self.data.len() - self.position,
        };
        let _ = write!(self.log, "a:{result};");
        result
    }

    fn skip(&mut self, count: u64) -> u64 {
        let skipped = count.min((self.data.len() - self.position) as u64);
        self.position += skipped as usize;
        let _ = write!(self.log, "k{count}:{skipped};");
        skipped
    }
}

fn buffered_trace(length: usize, source: &str, size: usize, ops: &str) -> String {
    let parts: Vec<&str> = source.splitn(4, ',').collect();
    let source = ScriptSource {
        data: (0..length).map(|index| (index * 31 + 7) as u8).collect(),
        position: 0,
        boundaries: parts[0] == "f",
        list: if parts[3].is_empty() {
            Vec::new()
        } else {
            parts[3]
                .split(':')
                .map(|value| value.parse().expect("list"))
                .collect()
        },
        list_index: 0,
        available: parts[1].as_bytes()[0],
        throw_at_end: parts[2] == "1",
        end_seen: false,
        log: String::new(),
    };
    let mut stream = Buffered::new(source, size);
    let mut trace = Trace::default();
    for token in ops.split(' ').filter(|token| !token.is_empty()) {
        let (op, argument) = token.split_at(1);
        let number = || -> i64 { argument.parse().expect("number") };
        let result: Result<Option<String>, ZipError> = match op {
            "r" => {
                let mut buffer = vec![0u8; number() as usize];
                stream.read(&mut buffer).map(|count| {
                    Some(match count {
                        Some(0) => "r0".to_owned(),
                        Some(count) => format!("r{count},{:x}", crc32(&buffer[..count])),
                        None => "r-1".to_owned(),
                    })
                })
            }
            "b" => stream
                .read_byte()
                .map(|byte| Some(format!("b{}", byte.map_or(-1, i64::from)))),
            "m" => {
                stream.mark(number().max(0) as usize);
                Ok(None)
            }
            "R" => stream.reset().map(|()| Some("R".to_owned())),
            "k" => stream
                .skip(number() as u64)
                .map(|count| Some(format!("k{count}"))),
            "a" => Ok(Some(format!("a{}", stream.available()))),
            _ => panic!("bad token {token}"),
        };
        trace.add_log(&std::mem::take(&mut stream.source.log));
        match result {
            Ok(Some(token)) => trace.add(token),
            Ok(None) => {}
            Err(error) => trace.add(thrown(&error)),
        }
    }
    trace.add(format!("P{}", stream.source.position));
    trace.finish()
}

fn buffered_case(case: &Case) -> Outcome {
    let fields: Vec<&str> = case.input.splitn(4, '/').collect();
    Outcome::returned(&buffered_trace(
        fields[0].parse().expect("length"),
        fields[1],
        fields[2].parse().expect("buffer size"),
        fields[3],
    ))
}

#[test]
fn buffered_input_stream_matches_the_image() {
    clean_room::load("wp6-zip/buffered.tsv.gz")
        .compare(buffered_case)
        .assert_conforms();
}

#[test]
fn buffered_input_stream_matches_the_image_on_seeded_random_scripts() {
    clean_room::load("wp6-zip/buffered-fuzz-seed-20261211.tsv.gz")
        .compare(buffered_case)
        .assert_conforms();
}

/// The local parity corpora (not committed): every `*.tsv` or `*.tsv.gz`
/// under `FROE_WP6_PARITY_DIRECTORY`, compared by the mode its name starts
/// with (`zip-`, `inflater-`, `deflater-`, `buffered-`).
#[test]
#[ignore = "needs the local parity corpus: FROE_WP6_PARITY_DIRECTORY"]
fn the_local_parity_corpus_matches_the_image() {
    let directory = std::env::var("FROE_WP6_PARITY_DIRECTORY")
        .expect("FROE_WP6_PARITY_DIRECTORY names the corpus directory");
    let mut paths: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable corpus directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    let mut compared = 0;
    for path in paths {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let implementation: fn(&Case) -> Outcome = if name.starts_with("zip-") {
            zip_case
        } else if name.starts_with("inflater-") {
            inflater_case
        } else if name.starts_with("deflater-") {
            deflater_case
        } else if name.starts_with("buffered-") {
            buffered_case
        } else {
            continue;
        };
        let file = clean_room::load(path.to_str().expect("UTF-8 path"));
        let comparison = file.compare(implementation);
        comparison.assert_conforms();
        compared += comparison.compared;
        eprintln!("{name}: {} cases conform", comparison.compared);
    }
    assert!(compared > 0, "no corpus files in {directory}");
}
