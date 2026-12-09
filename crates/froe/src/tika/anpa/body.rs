//! `IptcAnpaParser.parseBody`, statement by statement.
//!
//! Strings are the parser's `String`s of `(char) (b & 0xff)`, kept as
//! bytes; `toLowerCase(Locale.ROOT)` of such a string is the Latin-1 lower
//! case, which keeps its length.

use super::WireFormat;
use super::section::at;
use crate::tika::sink::{Halt, Step};

const CT: u8 = 0x5E;
const LT: u8 = 0x3C;
const CR: u8 = 0x0D;
const LF: u8 = 0x0A;
const SP: u8 = 0x20;
const TB: u8 = 0x09;

/// What `loadProperties` keeps.
#[derive(Debug, Default)]
pub(super) struct Fields {
    pub(super) body: Vec<u8>,
    pub(super) title: Vec<u8>,
    pub(super) heading: Vec<u8>,
    pub(super) author: Vec<u8>,
    pub(super) source: Vec<u8>,
    pub(super) datetime: Vec<u8>,
}

impl Fields {
    /// The parts the text shows: the cleaned title and body.
    pub(super) fn text_parts(&self) -> (Vec<u8>, Vec<u8>) {
        (super::clean(&self.title), super::clean(&self.body))
    }
}

/// `String.toLowerCase(Locale.ROOT)` of a Latin-1 string.
fn lower(value: &[u8]) -> Vec<u8> {
    value
        .iter()
        .map(|&byte| match byte {
            b'A'..=b'Z' | 0xC0..=0xD6 | 0xD8..=0xDE => byte + 0x20,
            other => other,
        })
        .collect()
}

/// `String.indexOf(String)`.
fn index_of(value: &[u8], needle: &[u8]) -> Option<usize> {
    value
        .windows(needle.len())
        .position(|window| window == needle)
}

/// `String.substring(begin, end)`, or its `StringIndexOutOfBoundsException`.
fn substring(value: &[u8], begin: isize, end: usize) -> Step<&[u8]> {
    match usize::try_from(begin) {
        Ok(begin) if begin <= end && end <= value.len() => Ok(&value[begin..end]),
        _ => Err(Halt::failed(
            "StringIndexOutOfBoundsException in IptcAnpaParser.parseBody",
        )),
    }
}

/// `indexOf` as Java answers it: -1 when absent.
fn java_index_of(value: &[u8], needle: &[u8]) -> isize {
    index_of(value, needle).map_or(-1, usize::cast_signed)
}

/// The `term` of the author and source branches: the first `<`, `=` (and
/// `\n` for authors) or the length, the length again when that is 0.
fn term(line: &[u8], with_newline: bool) -> usize {
    let mut term = line.len();
    for needle in [b"<".as_slice(), b"=", b"\n"] {
        if needle == b"\n" && !with_newline {
            continue;
        }
        if let Some(index) = index_of(line, needle) {
            term = term.min(index);
        }
    }
    if term > 0 { term } else { line.len() }
}

/// `(read < value.length) ? value[read++] : 0x00`.
fn next_or_zero(value: &[u8], read: &mut usize) -> u8 {
    if *read < value.len() {
        *read += 1;
        value[*read - 1]
    } else {
        0
    }
}

/// `parseBody`.
#[expect(
    clippy::cognitive_complexity,
    reason = "a statement-by-statement port of IptcAnpaParser.parseBody"
)]
pub(super) fn parse_body(mut value: Vec<u8>, format: WireFormat) -> Step<Fields> {
    let mut fields = Fields::default();
    let mut read = 0usize;
    let mut done = false;
    while !done && read < value.len() {
        // The heading: `^...<` and the line end.
        while read < value.len() {
            let mut next = value[read];
            read += 1;
            if next == CT {
                next = next_or_zero(&value, &mut read);
                while next != LT && next != CR && next != LF {
                    fields.heading.push(next);
                    next = next_or_zero(&value, &mut read);
                    if read >= value.len() {
                        break;
                    }
                }
                if next == LT {
                    next = next_or_zero(&value, &mut read);
                }
                while !fields.heading.is_empty() && (next == CR || next == LF) {
                    next = next_or_zero(&value, &mut read);
                    if next != CR && next != LF {
                        read -= 1;
                    }
                }
            } else if format == WireFormat::Reuters {
                // Reuters headings lack the `^`: push one back.
                if next != SP && next != TB && next != CR && next != LF && read == 1 {
                    value.insert(0, 0);
                }
                read -= 1;
                value[read] = CT;
                continue;
            }
            break;
        }
        // The title.
        while read < value.len() {
            let mut next = value[read];
            read += 1;
            if next == CT {
                next = next_or_zero(&value, &mut read);
                while next != LT && next != CT && next != CR && next != LF {
                    fields.title.push(next);
                    next = next_or_zero(&value, &mut read);
                    if read >= value.len() {
                        break;
                    }
                }
                if next == CT {
                    read -= 1;
                }
                if next == LT {
                    next = next_or_zero(&value, &mut read);
                }
                while !fields.title.is_empty() && (next == CR || next == LF) {
                    next = next_or_zero(&value, &mut read);
                    if next != CR && next != LF {
                        read -= 1;
                    }
                }
            } else {
                if format == WireFormat::Bloomberg && next == TB {
                    read -= 1;
                    value[read] = CT;
                    continue;
                }
                if format == WireFormat::Reuters {
                    if next != SP && next != TB && next != CR && next != LF {
                        read = read.checked_sub(1).ok_or_else(out_of_bounds)?;
                    }
                    read = read.checked_sub(1).ok_or_else(out_of_bounds)?;
                    at(&value, read)?;
                    value[read] = CT;
                    continue;
                }
            }
            break;
        }
        meta_lines(&mut value, &mut read, format, &mut fields)?;
        done = true;
    }
    Ok(fields)
}

fn out_of_bounds() -> Halt {
    Halt::failed("ArrayIndexOutOfBoundsException in IptcAnpaParser.parseBody")
}

/// The metadata lines and the body text that follow the title.
#[expect(
    clippy::cognitive_complexity,
    clippy::too_many_lines,
    reason = "a statement-by-statement port of the metadata loop of IptcAnpaParser.parseBody"
)]
fn meta_lines(value: &mut [u8], read: &mut usize, format: WireFormat, fields: &mut Fields) -> Step {
    let mut meta_started = false;
    let mut long_line: &[u8] = b"";
    let mut long_key: &[u8];
    while *read < value.len() {
        let mut next = value[*read];
        *read += 1;
        if next == SP || next == TB || next == CR || next == LF {
            continue;
        }
        if next != CT {
            // The main body: until a zero byte, dropping the last byte.
            while *read < value.len() && next != 0 {
                fields.body.push(next);
                next = next_or_zero(value, read);
                if *read >= value.len() {
                    break;
                }
            }
            continue;
        }
        next = next_or_zero(value, read);
        let mut line = Vec::new();
        while next != LT && next != CT && next != CR && next != LF && next != 0 {
            line.push(next);
            next = next_or_zero(value, read);
            if *read >= value.len() {
                break;
            }
        }
        if next == CT {
            *read -= 1;
        }
        if next == LT {
            next = next_or_zero(value, read);
        }
        while next == CR || next == LF {
            next = next_or_zero(value, read);
            if next != CR && next != LF {
                *read -= 1;
            }
        }
        let lowered = lower(&line);
        if lowered.starts_with(b"by") || long_line == b"bdy_author" {
            long_key = b"bdy_author";
            if long_line == long_key {
                line.insert(0, b' ');
            }
            let term = term(&line, true);
            let begin = java_index_of(&line, b" ");
            fields
                .author
                .extend_from_slice(substring(&line, begin, term)?);
            meta_started = true;
            long_line = if index_of(&line, b"=").is_some() && long_line != long_key {
                long_key
            } else {
                b""
            };
        } else if format == WireFormat::Bloomberg {
            const BYLINE: &[u8] = b"   by ";
            if let Some(at_byline) = index_of(&lowered, BYLINE) {
                long_key = b"bdy_author";
                let term = term(&line, true);
                let begin = (at_byline + BYLINE.len()).cast_signed();
                fields
                    .author
                    .extend_from_slice(substring(&line, begin, term)?);
                fields.author.push(b' ');
                meta_started = true;
                long_line = if index_of(&line, b"=").is_some() && long_line != long_key {
                    long_key
                } else {
                    b""
                };
            } else if lowered.starts_with(b"c.") {
                if next == TB {
                    *read -= 1;
                    value[*read] = CT;
                }
            } else {
                let trimmed = super::java_trim(&lowered);
                if trimmed.starts_with(b"(") && trimmed.ends_with(b")") && next == TB {
                    *read -= 1;
                    value[*read] = CT;
                }
            }
        } else if lowered.starts_with(b"eds") || long_line == b"bdy_source" {
            long_key = b"bdy_source";
            if long_line == long_key {
                line.insert(0, b' ');
            }
            let term = term(&line, false);
            let begin = java_index_of(&line, b" ") + 1;
            fields
                .source
                .extend_from_slice(substring(&line, begin, term)?);
            fields.source.push(b' ');
            meta_started = true;
            long_line = if long_line == long_key { b"" } else { long_key };
        } else if meta_started {
            fields.body.push(b' ');
            fields.body.extend_from_slice(&line);
            fields.body.extend_from_slice(b" , ");
        } else {
            fields.title.extend_from_slice(b" , ");
            fields.title.extend_from_slice(&line);
        }
    }
    Ok(())
}
