//! The zip stream as froe's callers drive it, against the image's own
//! Tika 1.28.5 and commons-io 2.21.0 (`wp6-zip/TikaZipProbe.java`, whose
//! header documents the input and every trace token).
//!
//! Each run is replayed twice over fresh streams:
//! - the *drivers* pass runs froe's own consumers: `Entry::read_all`
//!   (`IOUtils.toString`), `Entry::read_as_tika_stream` (an embedded
//!   picture's `TikaInputStream`), 65,536-byte reads, and a script on
//!   [`BufferedEntry`] fed by the Tika read (`IptcAnpaParser`);
//! - the *requests* pass makes exactly the zip-stream calls Java's
//!   consumers made (`IOUtils`, `TikaInputStream`, `XMLReaderUtils`), as
//!   read from the expected trace, and checks each result and the source
//!   position after it.
//!
//! The `getNextEntry` tokens and the consumers' summaries come from the
//! drivers pass, the per-call tokens from the requests pass.

use std::cell::Cell;
use std::rc::Rc;

use super::probe_tests::{Trace, thrown};
use super::{BufferedEntry, DataEnd, ZipError, ZipInputStream};
use crate::checksum::crc32;
use crate::clean_room::{self, Case, Outcome};
use crate::java_charset::Charset;
use crate::tika::ExtractionError;
use crate::tika::odf::support::Entry;
use crate::tika::sink::Halt;

/// One trace token; `at` is the source position and the past-end flag
/// after the call, rendered as `@POS` with `!` the first time the flag is
/// up.
struct Token {
    text: String,
    at: Option<(u64, bool)>,
}

impl Token {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            at: None,
        }
    }

    fn at(text: impl Into<String>, zip: &ZipInputStream<'_>, past: &Cell<bool>) -> Self {
        Self {
            text: text.into(),
            at: Some((zip.position(), past.get())),
        }
    }
}

/// A zip-stream call a Java consumer made.
enum Request {
    Read(usize),
    Byte,
    Available,
    Skip,
}

/// What one entry's `getNextEntry` and consumer left in the trace.
struct EntryTrace {
    next: Token,
    action: char,
    summary: Vec<Token>,
}

/// The probe's exception text, with the characters its tokens reserve
/// replaced.
fn exception(error: &ZipError) -> String {
    thrown(error).replace(';', ",").replace('@', "#")
}

/// A caller's failure, as the probe writes the exception it wraps.
fn halt_text(halt: &Halt) -> String {
    match halt {
        Halt::Error(ExtractionError::Failed { reason }) => {
            let text = reason.replacen(": ", ":", 1);
            format!("!{text}").replace(';', ",").replace('@', "#")
        }
        other => format!("?{other:?}"),
    }
}

fn read_text(result: &Result<Option<usize>, ZipError>) -> String {
    match result {
        Ok(Some(count)) => count.to_string(),
        Ok(None) => "-1".to_owned(),
        Err(error) => exception(error),
    }
}

/// The archive, and the zero run inserted into it if any.
struct Archive {
    data: Vec<u8>,
    sparse: Option<(usize, usize)>,
}

impl Archive {
    fn stream(&self) -> ZipInputStream<'_> {
        match self.sparse {
            Some((at, length)) => ZipInputStream::sparse(&self.data, at, length),
            None => ZipInputStream::new(&self.data),
        }
    }
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
        .collect()
}

/// The expected tokens of each run, folded runs expanded.
fn expected_runs(case: &Case) -> Vec<Vec<String>> {
    let Outcome::Returned { result } = &case.expected else {
        return Vec::new();
    };
    let mut runs = vec![Vec::new()];
    for token in result.split(';').filter(|token| !token.is_empty()) {
        if token == "#" {
            runs.push(Vec::new());
            continue;
        }
        let (text, repeat) = match token.rsplit_once('*') {
            Some((text, count)) if count.bytes().all(|byte| byte.is_ascii_digit()) => {
                (text, count.parse().expect("count"))
            }
            _ => (token, 1),
        };
        let run = runs.last_mut().expect("a run");
        for _ in 0..repeat {
            run.push(text.to_owned());
        }
    }
    runs
}

/// The zip-stream calls of each entry in one run's expected tokens.
fn requests(tokens: &[String]) -> Vec<Vec<Request>> {
    let mut entries: Vec<Vec<Request>> = Vec::new();
    for token in tokens {
        if token.starts_with('E') {
            entries.push(Vec::new());
            continue;
        }
        let Some(current) = entries.last_mut() else {
            continue;
        };
        let bytes = token.as_bytes();
        let request = match bytes[0] {
            b'r' => token[1..]
                .split(':')
                .next()
                .and_then(|length| length.parse().ok())
                .map(Request::Read),
            b'b' if token.starts_with("b:") => Some(Request::Byte),
            b'a' if bytes.len() > 1 && bytes[1..].iter().all(u8::is_ascii_digit) => {
                Some(Request::Available)
            }
            b'k' => Some(Request::Skip),
            _ => None,
        };
        if let Some(request) = request {
            current.push(request);
        }
    }
    entries
}

/// The requests pass: Java's zip-stream calls for the `m`, `t` and `x`
/// entries, with froe's result and position after each.
fn requests_pass(
    archive: &Archive,
    actions: &[char],
    requests: &[Vec<Request>],
) -> Vec<Vec<Token>> {
    let past = Rc::new(Cell::new(false));
    let mut zip = archive.stream();
    zip.watch_end(Rc::clone(&past));
    let mut entries = Vec::new();
    for index in 0.. {
        if !matches!(zip.next_entry(), Ok(Some(_))) {
            break;
        }
        let action = actions.get(index).copied().unwrap_or('n');
        let mut tokens = Vec::new();
        match action {
            'm' | 't' | 'x' => {
                for request in requests.get(index).map_or(&[][..], Vec::as_slice) {
                    tokens.push(replay(&mut zip, &past, request));
                }
            }
            'd' => {
                let mut buffer = vec![0u8; 65_536];
                while let Ok(Some(_)) = zip.read(&mut buffer) {}
            }
            'a' => {
                entries.push(tokens);
                break;
            }
            _ => {}
        }
        entries.push(tokens);
    }
    entries
}

fn replay(zip: &mut ZipInputStream<'_>, past: &Cell<bool>, request: &Request) -> Token {
    match *request {
        Request::Read(length) => {
            let mut buffer = vec![0u8; length];
            let result = zip.read(&mut buffer);
            Token::at(format!("r{length}:{}", read_text(&result)), zip, past)
        }
        Request::Byte => {
            let mut buffer = [0u8; 1];
            let result = zip.read(&mut buffer).map(|count| count.map(|_| 1));
            Token::at(format!("b:{}", read_text(&result)), zip, past)
        }
        Request::Available => Token::plain(format!("a{}", zip.available())),
        // froe's callers never skip the zip stream: a skip is a divergence.
        Request::Skip => Token::plain("k?"),
    }
}

/// The `m` action: the mimetype entry read whole and decoded as UTF-8.
fn read_mimetype(zip: &mut ZipInputStream<'_>, past: &Cell<bool>) -> Token {
    let mut entry = Entry::over(zip);
    let text = match entry.read_all() {
        Ok(bytes) => {
            let units = Charset::for_name("UTF-8")
                .expect("UTF-8")
                .decode_complete(&bytes);
            let big_endian: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
            format!("M{:x},{}", crc32(&big_endian), units.len())
        }
        Err(halt) => format!("M{}", halt_text(&halt)),
    };
    Token::at(text, zip, past)
}

/// The `t` action: a picture entry read as a Tika stream.
fn read_picture(zip: &mut ZipInputStream<'_>, past: &Cell<bool>, summary: &mut Vec<Token>) {
    let before = past.get();
    let mut entry = Entry::over(zip);
    let tika = entry.read_as_tika_stream(&mut |_| true);
    let mut previous = 0;
    for (read, &(delivered, position)) in tika.reads.iter().enumerate() {
        let last = read + 1 == tika.reads.len();
        if last && tika.end.is_err() {
            break;
        }
        let count = if last {
            -1
        } else {
            (delivered - previous) as i64
        };
        summary.push(Token::plain(format!("t{count}@{position}")));
        previous = delivered;
    }
    let delivered = tika.reads.last().map_or(0, |&(delivered, _)| delivered);
    let end = match &tika.end {
        Ok(()) => "-1".to_owned(),
        Err(halt) => halt_text(halt),
    };
    let flag = if past.get() && !before { "!" } else { "" };
    summary.push(Token::plain(format!(
        "T{delivered},{end}@{}{flag}",
        zip.position()
    )));
}

/// The drivers pass: `getNextEntry` and froe's own consumers.
fn drivers_pass(
    archive: &Archive,
    actions: &[char],
    script: &str,
    requests: &[Vec<Request>],
) -> Vec<EntryTrace> {
    let past = Rc::new(Cell::new(false));
    let mut zip = archive.stream();
    zip.watch_end(Rc::clone(&past));
    let mut entries = Vec::new();
    for index in 0.. {
        let next = match zip.next_entry() {
            Ok(Some(_)) => Token::at("E", &zip, &past),
            Ok(None) => Token::at("END", &zip, &past),
            Err(error) => Token::at(format!("E{}", exception(&error)), &zip, &past),
        };
        let ended = next.text != "E";
        let action = if ended {
            ' '
        } else {
            actions.get(index).copied().unwrap_or('n')
        };
        let mut summary = Vec::new();
        match action {
            'm' => summary.push(read_mimetype(&mut zip, &past)),
            't' => read_picture(&mut zip, &past, &mut summary),
            'x' => {
                for request in requests.get(index).map_or(&[][..], Vec::as_slice) {
                    replay(&mut zip, &past, request);
                }
            }
            'd' => {
                let mut buffer = vec![0u8; 65_536];
                loop {
                    let result = zip.read(&mut buffer);
                    summary.push(Token::at(
                        format!("r65536:{}", read_text(&result)),
                        &zip,
                        &past,
                    ));
                    if !matches!(result, Ok(Some(_))) {
                        break;
                    }
                }
            }
            'a' => {
                let mut entry = Entry::over(&mut zip);
                let tika = entry.read_as_tika_stream(&mut |_| true);
                let end = match (&tika.end, tika.throws_again) {
                    (Ok(()), _) => DataEnd::Ends,
                    (Err(_), true) => DataEnd::Throws,
                    (Err(_), false) => DataEnd::ThrowsOnce,
                };
                let length = tika.bytes.len()
                    + if end == DataEnd::ThrowsOnce {
                        tika.lost.len()
                    } else {
                        0
                    };
                let mut stream = BufferedEntry::new(length, &tika.fills, end);
                run_script(&mut stream, script, &mut summary);
            }
            _ => {}
        }
        entries.push(EntryTrace {
            next,
            action,
            summary,
        });
        if ended || action == 'a' {
            break;
        }
    }
    entries
}

fn buffered_read(result: Result<Option<usize>, super::Threw>) -> String {
    match result {
        Ok(Some(count)) => count.to_string(),
        Ok(None) => "-1".to_owned(),
        Err(_) => "!".to_owned(),
    }
}

/// The probe's `runScript` on froe's model of the entry's
/// `TikaInputStream`, with the zip-stream calls the model makes.
fn run_script(stream: &mut BufferedEntry<'_>, script: &str, tokens: &mut Vec<Token>) {
    let push = |stream: &mut BufferedEntry<'_>, tokens: &mut Vec<Token>, text: String| {
        tokens.extend(stream.take_log().into_iter().map(Token::plain));
        tokens.push(Token::plain(text));
    };
    for op in script.split(',').filter(|op| !op.is_empty()) {
        let argument = &op[1..];
        let number = || argument.parse::<usize>().expect("number");
        match op.as_bytes()[0] {
            b'D' => {
                let text = if stream.detect().is_ok() { "D" } else { "D!" };
                push(stream, tokens, text.to_owned());
            }
            b'F' => {
                stream.mark(524_288);
                let read = buffered_read(stream.read(524_288));
                push(stream, tokens, format!("F{read}"));
                let reset = if stream.reset().is_ok() { "z" } else { "z!" };
                push(stream, tokens, reset.to_owned());
            }
            b'A' => {
                let available = stream.available();
                push(stream, tokens, format!("A{available}"));
            }
            b'M' => {
                stream.mark(number());
                push(stream, tokens, "M".to_owned());
            }
            b'R' => {
                let read = buffered_read(stream.read(number()));
                push(stream, tokens, format!("R{read}"));
            }
            b'Z' => {
                let reset = if stream.reset().is_ok() { "Z" } else { "Z!" };
                push(stream, tokens, reset.to_owned());
            }
            b'K' => {
                let skipped = match stream.skip(number()) {
                    Ok(skipped) => skipped.to_string(),
                    Err(_) => "!".to_owned(),
                };
                push(stream, tokens, format!("K{skipped}"));
            }
            b'S' => {
                let (maximum, percent) = argument.split_once('.').expect("S<kind>.<percent>");
                let maximum: usize = maximum.parse().expect("kind");
                let percent: usize = percent.parse().expect("percent");
                let available = stream.available();
                let size = maximum.min(available);
                stream.mark(size);
                let result = stream.read(size);
                let count = match result {
                    Ok(Some(count)) => count,
                    _ => 0,
                };
                let read = buffered_read(result);
                let reset_ok = stream.reset().is_ok();
                let reset = if reset_ok { "z" } else { "z!" };
                let skip = if count > 0 && percent > 0 && reset_ok {
                    match stream.skip(count * percent / 100) {
                        Ok(skipped) => skipped.to_string(),
                        Err(_) => "!".to_owned(),
                    }
                } else {
                    "-".to_owned()
                };
                push(
                    stream,
                    tokens,
                    format!("S{available},{read},{reset},{skip}"),
                );
            }
            other => panic!("unknown op {}", other as char),
        }
    }
}

/// One case: every run, each rendered as the probe's trace.
fn caller_case(case: &Case) -> Outcome {
    let mut fields = case.input.split('|');
    let data = hex_bytes(fields.next().expect("archive"));
    let runs = fields.next().expect("runs");
    let sparse = match fields.next().expect("sparse") {
        "-" => None,
        spec => {
            let (at, length) = spec.split_once(',').expect("OFFSET,LENGTH");
            Some((at.parse().expect("offset"), length.parse().expect("length")))
        }
    };
    let archive = Archive { data, sparse };
    let expected = expected_runs(case);
    let mut text = String::new();
    for (index, run) in runs.split('/').enumerate() {
        if index > 0 {
            text.push_str("#;");
        }
        let (actions, script) = run.split_once(':').expect("ACTIONS:SCRIPT");
        let actions: Vec<char> = actions.chars().collect();
        let requests = requests(expected.get(index).map_or(&[][..], Vec::as_slice));
        let replayed = requests_pass(&archive, &actions, &requests);
        let driven = drivers_pass(&archive, &actions, script, &requests);
        let mut trace = Trace::default();
        trace.wide = true;
        let mut reported = false;
        let mut render = |token: &Token, trace: &mut Trace| match token.at {
            None => trace.add(token.text.clone()),
            Some((position, past)) => {
                let flag = if past && !reported {
                    reported = true;
                    "!"
                } else {
                    ""
                };
                trace.add(format!("{}@{position}{flag}", token.text));
            }
        };
        for (entry, driven) in driven.iter().enumerate() {
            render(&driven.next, &mut trace);
            if matches!(driven.action, 'm' | 't' | 'x') {
                for token in replayed.get(entry).map_or(&[][..], Vec::as_slice) {
                    render(token, &mut trace);
                }
            }
            for token in &driven.summary {
                render(token, &mut trace);
            }
        }
        text.push_str(&trace.finish());
    }
    Outcome::returned(&text)
}

#[test]
fn the_zip_stream_serves_odf_and_tika_callers_as_the_image_does() {
    clean_room::load("wp6-zip/callers.tsv.gz")
        .compare(caller_case)
        .assert_conforms();
}

#[test]
fn the_zip_stream_serves_seeded_random_callers_as_the_image_does() {
    clean_room::load("wp6-zip/callers-fuzz-seed-20261211.tsv.gz")
        .compare(caller_case)
        .assert_conforms();
}

/// Entries past 4 GiB: about 70 GiB of inflation and CRC in all, so the
/// test runs on request (`--ignored`, in a release build).
#[test]
#[ignore = "inflates about 70 GiB; run with --ignored in a release build"]
fn entries_past_four_gibibytes_read_as_in_the_image() {
    clean_room::load("wp6-zip/large.tsv.gz")
        .compare(caller_case)
        .assert_conforms();
}

/// The local corpus (`FROE_WP6_CALLERS_DIRECTORY`): every
/// `callers-fuzz-*.tsv.gz` in it.
#[test]
#[ignore = "needs the local corpus in FROE_WP6_CALLERS_DIRECTORY"]
fn the_local_caller_corpus_matches_the_image() {
    let directory = std::env::var("FROE_WP6_CALLERS_DIRECTORY")
        .expect("FROE_WP6_CALLERS_DIRECTORY names the corpus directory");
    let mut paths: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable corpus directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().contains("callers-fuzz-"))
        .collect();
    paths.sort();
    let mut compared = 0;
    for path in paths {
        let file = clean_room::load(path.to_str().expect("UTF-8 path"));
        let comparison = file.compare(caller_case);
        comparison.assert_conforms();
        compared += comparison.compared;
        eprintln!("{}: {} cases conform", path.display(), comparison.compared);
    }
    assert!(compared > 0, "no corpus files in {directory}");
}
