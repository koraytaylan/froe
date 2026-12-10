//! `ReaderProbe.java` (`tests/fixtures/clean-room/wp4a-charsets/reader.tsv.gz`):
//! `InputStreamReader` and `BufferedReader` read by read over a stream
//! that logs its calls. The probe's header describes the case format.

use super::probes::clean_room::{self, Case, Outcome};
use super::{hex_bytes, random};
use crate::java_charset::Charset;
use crate::java_charset::buffered::BufferedReader;
use crate::java_charset::reader::{ByteSource, InputStreamReader, ReadError};
use crate::java_charset::stream::Bound;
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

/// The probe's `LoggingStream`.
struct LoggingStream {
    bytes: Vec<u8>,
    position: usize,
    trickle: usize,
    zero: bool,
    log: Runs,
}

impl LoggingStream {
    fn new(bytes: Vec<u8>, kind: &str) -> Self {
        let (trickle, zero) = match kind.strip_prefix("trickle") {
            Some(rest) => match rest.strip_suffix('z') {
                Some(number) => (number.parse().expect("trickle"), true),
                None => (rest.parse().expect("trickle"), false),
            },
            None => (usize::MAX, kind == "zero"),
        };
        Self {
            bytes,
            position: 0,
            trickle,
            zero,
            log: Runs::default(),
        }
    }
}

impl ByteSource for LoggingStream {
    type Error = std::convert::Infallible;

    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        let length = buffer.len();
        let got = if length == 0 {
            Some(0)
        } else if self.position >= self.bytes.len() {
            None
        } else {
            let count = length
                .min(self.bytes.len() - self.position)
                .min(self.trickle);
            buffer[..count].copy_from_slice(&self.bytes[self.position..self.position + count]);
            self.position += count;
            Some(count)
        };
        let shown = got.map_or_else(|| "-1".to_owned(), |count| count.to_string());
        self.log.add(format!("r{length}:{shown}"));
        Ok(got)
    }

    fn available(&mut self) -> usize {
        let answer = if self.zero {
            0
        } else {
            self.bytes.len() - self.position
        };
        self.log.add(format!("a{answer}"));
        answer
    }
}

/// The probe's byte descriptor.
fn expand(descriptor: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for part in descriptor.split('+') {
        let (kind, rest) = part.split_at(1);
        match kind {
            "h" => out.extend(hex_bytes(rest)),
            "f" => {
                let (count, unit) = rest.split_once('.').expect("f<count>.<hex>");
                let unit = hex_bytes(unit);
                for _ in 0..count.parse::<usize>().expect("count") {
                    out.extend_from_slice(&unit);
                }
            }
            "r" => {
                let (length, seed) = rest.split_once('.').expect("r<length>.<seed>");
                out.extend(random(
                    length.parse().expect("length"),
                    seed.parse().expect("seed"),
                ));
            }
            _ => panic!("descriptor part {part}"),
        }
    }
    out
}

/// What the probe writes for a throw.
fn thrown(error: &ReadError<std::convert::Infallible>) -> String {
    match error {
        ReadError::Coding(result) => {
            let (class, message) = result.exception().expect("an error");
            format!("!{class}:{message}")
        }
        ReadError::Stream(never) => match *never {},
    }
}

struct Scenario {
    stream: LoggingStream,
    reader: InputStreamReader,
    buffered: Option<BufferedReader>,
    digest: Sha256,
    units: usize,
}

impl Scenario {
    fn add(&mut self, units: &[u16]) {
        for unit in units {
            self.digest.update(&unit.to_be_bytes());
        }
        self.units += units.len();
    }

    /// One operation: its result as the probe writes it.
    fn apply(&mut self, op: &str, repeat: bool) -> Result<String, String> {
        let (kind, number) = op.split_at(1);
        let number: usize = if number.is_empty() {
            0
        } else {
            number.parse().expect("operand")
        };
        let Self {
            stream,
            reader,
            buffered,
            ..
        } = self;
        let mut inner = Bound { reader, stream };
        match kind {
            "s" => {
                let unit = match buffered {
                    Some(buffered) => buffered.read(&mut inner),
                    None => inner.reader.read_unit(inner.stream),
                }
                .map_err(|error| thrown(&error))?;
                Ok(match unit {
                    Some(unit) => {
                        self.add(&[unit]);
                        if repeat {
                            "u".to_owned()
                        } else {
                            format!("{unit:04x}")
                        }
                    }
                    None => "-1".to_owned(),
                })
            }
            "c" => {
                let mut out = vec![0; number];
                let count = match buffered {
                    Some(buffered) => buffered.read_into(&mut inner, &mut out),
                    None => inner.reader.read(inner.stream, &mut out),
                }
                .map_err(|error| thrown(&error))?;
                Ok(match count {
                    Some(count) => {
                        self.add(&out[..count]);
                        count.to_string()
                    }
                    None => "-1".to_owned(),
                })
            }
            "y" => {
                let ready = match buffered {
                    Some(buffered) => buffered.ready(&mut inner).map_err(|error| thrown(&error))?,
                    None => inner.reader.ready(inner.stream),
                };
                Ok(if ready { "t" } else { "f" }.to_owned())
            }
            "m" => {
                buffered.as_mut().expect("a BufferedReader").mark(number);
                Ok("ok".to_owned())
            }
            "R" => buffered
                .as_mut()
                .expect("a BufferedReader")
                .reset()
                .map(|()| "ok".to_owned())
                .map_err(|error| format!("!java.io.IOException:{}", error.message())),
            "l" => {
                let line = buffered
                    .as_mut()
                    .expect("a BufferedReader")
                    .read_line(&mut inner)
                    .map_err(|error| thrown(&error))?;
                Ok(match line {
                    Some(mut line) => {
                        let length = line.len();
                        line.push(u16::from(b'\n'));
                        self.add(&line);
                        length.to_string()
                    }
                    None => "null".to_owned(),
                })
            }
            _ => panic!("operation {op}"),
        }
    }
}

fn scenario(case: &Case) -> Outcome {
    let parts: Vec<&str> = case.identifier.split('/').collect();
    let [charset, reader, stream, script, _] = parts[..] else {
        panic!("case id {}", case.identifier);
    };
    let charset = Charset::fixed(charset);
    let decoder = if reader.ends_with("report") {
        charset.new_reporting_decoder()
    } else {
        charset.new_decoder()
    };
    let mut scenario = Scenario {
        stream: LoggingStream::new(expand(&case.input), stream),
        reader: InputStreamReader::new(decoder),
        buffered: reader.starts_with("br").then(BufferedReader::new),
        digest: Sha256::new(),
        units: 0,
    };
    let mut ops = Runs::default();
    for operation in script.split(' ') {
        let repeat = operation.ends_with('*');
        let op = operation.trim_end_matches('*');
        loop {
            match scenario.apply(op, repeat) {
                Err(thrown) => {
                    ops.add(thrown);
                    break;
                }
                Ok(result) => {
                    let done = result == "-1" || result == "null";
                    ops.add(result);
                    if done || !repeat {
                        break;
                    }
                }
            }
        }
    }
    let sha = lower_hex(&scenario.digest.finish());
    Outcome::returned(&format!(
        "ops={};out={}:{};log={}",
        ops.finish(),
        scenario.units,
        &sha[..16],
        scenario.stream.log.finish()
    ))
}

#[test]
fn readers_read_as_the_image_does() {
    let vectors = clean_room::load("wp4a-charsets/reader.tsv.gz");
    vectors.compare(scenario).assert_conforms();
}

/// The same scenarios over the multi-byte charsets (`WP4b`,
/// `MultiByteReaderProbe.java`).
#[test]
fn multi_byte_readers_read_as_the_image_does() {
    let vectors = clean_room::load("wp4b-charsets/reader.tsv.gz");
    vectors.compare(scenario).assert_conforms();
}
