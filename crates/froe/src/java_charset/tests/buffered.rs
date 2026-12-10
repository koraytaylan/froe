//! `BufferedReaderProbe.java`
//! (`tests/fixtures/clean-room/wp4a-charsets/buffered-reader.tsv.gz` and
//! `buffered-reader-fuzz-seed-20261212.tsv.gz`): `BufferedReader` call by
//! call over a scripted reader that logs its calls. The probe's header
//! describes the case format.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::probes::clean_room::{self, Case, Outcome};
use crate::java_charset::buffered::{BufferedReader, UnitSource};
use crate::sha256::{Sha256, lower_hex};
use std::fmt::Write as _;

/// Equal neighbouring results written once with a count.
#[derive(Default)]
struct Runs {
    out: String,
    last: Option<String>,
    count: usize,
}

impl Runs {
    fn add(&mut self, result: String) {
        if self.last.as_ref() == Some(&result) {
            self.count += 1;
            return;
        }
        self.flush();
        self.last = Some(result);
        self.count = 1;
    }

    fn flush(&mut self) {
        let Some(last) = self.last.take() else {
            return;
        };
        if !self.out.is_empty() {
            self.out.push(',');
        }
        self.out.push_str(&last);
        if self.count > 1 {
            write!(self.out, "x{}", self.count).expect("a String takes writes");
        }
    }

    fn finish(mut self) -> String {
        self.flush();
        self.out
    }
}

/// The `IOException` the scripted reader throws, by message.
#[derive(Debug)]
struct Failed(&'static str);

/// The probe's `ScriptedReader`.
struct Scripted {
    text: Vec<u16>,
    position: usize,
    reads: Vec<String>,
    next_read: usize,
    readies: Vec<u8>,
    next_ready: usize,
    then: u8,
    log: Runs,
}

impl Scripted {
    fn new(text: Vec<u16>, reads: &str, readiness: &str) -> Self {
        let (readies, then) = readiness.split_once(':').expect("<answers>:<then>");
        Self {
            text,
            position: 0,
            reads: if reads.is_empty() {
                Vec::new()
            } else {
                reads.split(',').map(str::to_owned).collect()
            },
            next_read: 0,
            readies: readies.bytes().collect(),
            next_ready: 0,
            then: then.as_bytes()[0],
            log: Runs::default(),
        }
    }
}

impl UnitSource for Scripted {
    type Error = Failed;

    fn read(&mut self, out: &mut [u16]) -> Result<Option<usize>, Failed> {
        let length = out.len();
        let left = self.text.len() - self.position;
        let limit = match self.reads.get(self.next_read) {
            Some(answer) => {
                self.next_read += 1;
                if answer == "x" {
                    self.log.add(format!("r{length}:x"));
                    return Err(Failed("read failed"));
                }
                answer.parse::<usize>().expect("a read answer")
            }
            None => usize::MAX,
        };
        let got = if limit == 0 || length == 0 {
            Some(0)
        } else if left == 0 {
            None
        } else {
            Some(length.min(limit).min(left))
        };
        if let Some(count) = got {
            out[..count].copy_from_slice(&self.text[self.position..self.position + count]);
            self.position += count;
        }
        let shown = got.map_or_else(|| "-1".to_owned(), |count| count.to_string());
        self.log.add(format!("r{length}:{shown}"));
        Ok(got)
    }

    fn ready(&mut self) -> Result<bool, Failed> {
        let answer = if let Some(&answer) = self.readies.get(self.next_ready) {
            self.next_ready += 1;
            answer
        } else if self.then == b'r' {
            if self.position < self.text.len() {
                b't'
            } else {
                b'f'
            }
        } else {
            self.then
        };
        self.log.add(format!("y{}", char::from(answer)));
        match answer {
            b'x' => Err(Failed("ready failed")),
            answer => Ok(answer == b't'),
        }
    }
}

/// The probe's text descriptor.
fn expand(descriptor: &str) -> Vec<u16> {
    let mut out = Vec::new();
    if descriptor.is_empty() {
        return out;
    }
    for part in descriptor.split('+') {
        let (count, units) = match part.split_once('*') {
            Some((count, units)) => (count.parse().expect("a count"), units),
            None => (1, part),
        };
        let units: Vec<u16> = units
            .chars()
            .map(|unit| match unit {
                '^' => 0x0d,
                '~' => 0x0a,
                '@' => 0xfeff,
                other => u16::try_from(u32::from(other)).expect("an ASCII unit"),
            })
            .collect();
        for _ in 0..count {
            out.extend_from_slice(&units);
        }
    }
    out
}

fn thrown(error: &Failed) -> String {
    format!("!java.io.IOException:{}", error.0)
}

struct Run {
    source: Scripted,
    reader: BufferedReader,
    digest: Sha256,
    units: usize,
}

impl Run {
    fn add(&mut self, units: &[u16]) {
        for unit in units {
            self.digest.update(&unit.to_be_bytes());
        }
        self.units += units.len();
    }

    fn apply(&mut self, kind: u8, number: usize, repeat: bool) -> Result<String, String> {
        let source = &mut self.source;
        let reader = &mut self.reader;
        match kind {
            b's' => match reader.read(source).map_err(|error| thrown(&error))? {
                Some(unit) => {
                    self.add(&[unit]);
                    Ok(if repeat {
                        "u".to_owned()
                    } else {
                        format!("{unit:04x}")
                    })
                }
                None => Ok("-1".to_owned()),
            },
            b'c' => {
                let mut out = vec![0; number];
                match reader
                    .read_into(source, &mut out)
                    .map_err(|error| thrown(&error))?
                {
                    Some(count) => {
                        self.add(&out[..count]);
                        Ok(count.to_string())
                    }
                    None => Ok("-1".to_owned()),
                }
            }
            b'y' => Ok(if reader.ready(source).map_err(|error| thrown(&error))? {
                "t"
            } else {
                "f"
            }
            .to_owned()),
            b'm' => {
                reader.mark(number);
                Ok("ok".to_owned())
            }
            b'R' => reader
                .reset()
                .map(|()| "ok".to_owned())
                .map_err(|error| format!("!java.io.IOException:{}", error.message())),
            b'l' => match reader.read_line(source).map_err(|error| thrown(&error))? {
                Some(mut line) => {
                    let length = line.len();
                    line.push(0x0a);
                    self.add(&line);
                    Ok(length.to_string())
                }
                None => Ok("null".to_owned()),
            },
            b'k' => Ok(reader
                .skip(source, number)
                .map_err(|error| thrown(&error))?
                .to_string()),
            _ => panic!("operation {}", char::from(kind)),
        }
    }
}

fn scenario(case: &Case) -> Outcome {
    let input = case.input_text().expect("an escaped input");
    let fields: Vec<&str> = input.split(';').collect();
    let [text, reads, readiness, script] = fields[..] else {
        panic!("input {input}");
    };
    let mut run = Run {
        source: Scripted::new(expand(text), reads, readiness),
        reader: BufferedReader::new(),
        digest: Sha256::new(),
        units: 0,
    };
    let mut ops = Runs::default();
    for operation in script.split(' ') {
        let repeat = operation.ends_with('*');
        let op = operation.trim_end_matches('*');
        let kind = op.as_bytes()[0];
        let number = if op.len() > 1 {
            op[1..].parse().expect("an operand")
        } else {
            0
        };
        loop {
            match run.apply(kind, number, repeat) {
                Err(thrown) => {
                    ops.add(thrown);
                    break;
                }
                Ok(result) => {
                    let done = result == "-1"
                        || result == "null"
                        || (matches!(kind, b'k' | b'c') && result == "0");
                    ops.add(result);
                    if done || !repeat {
                        break;
                    }
                }
            }
        }
    }
    let sha = lower_hex(&run.digest.finish());
    Outcome::returned(&format!(
        "ops={};out={}:{};log={}",
        ops.finish(),
        run.units,
        &sha[..16],
        run.source.log.finish()
    ))
}

#[test]
fn buffered_reader_matches_the_image() {
    clean_room::load("wp4a-charsets/buffered-reader.tsv.gz")
        .compare(scenario)
        .assert_conforms();
}

#[test]
fn buffered_reader_matches_the_image_on_random_scripts() {
    clean_room::load("wp4a-charsets/buffered-reader-fuzz-seed-20261212.tsv.gz")
        .compare(scenario)
        .assert_conforms();
}

/// The full fuzz corpus, when `FROE_WP4A_BUFFERED_FUZZ` names its file
/// (relative to `tests/fixtures/clean-room`).
#[test]
fn buffered_reader_matches_the_image_on_the_full_fuzz_corpus() {
    let Ok(path) = std::env::var("FROE_WP4A_BUFFERED_FUZZ") else {
        return;
    };
    clean_room::load(&path).compare(scenario).assert_conforms();
}
