//! Magic: `MagicDetector` (tika-core 1.28.5) as `MagicMatch` runs it over
//! the prefix `MimeTypes` read, and the clauses `MimeTypesReader` builds
//! of the `match` elements (`AndClause`, `OrClause`,
//! `MinShouldMatchClause`).

use crate::regex::{Pattern, RegexError};

/// `MagicDetector` with the offsets, pattern and mask it parsed.
pub(super) struct Detector {
    /// The masked pattern, `patternLength` bytes.
    pattern: Vec<u8>,
    /// The mask, `patternLength` bytes (`0xFF` past the given mask).
    mask: Vec<u8>,
    /// `type="regex"`: the pattern compiled, matched with `lookingAt`.
    regex: Option<Pattern>,
    /// `type="stringignorecase"`.
    ignore_case: bool,
    /// `offsetRangeBegin`.
    begin: usize,
    /// `offsetRangeEnd`.
    end: usize,
    /// `length`: 8 KiB for a regex, `patternLength` otherwise.
    length: usize,
}

/// `Clause`.
pub(super) enum Clause {
    /// `MagicMatch`.
    Match(Detector),
    /// `AndClause`.
    And(Vec<Clause>),
    /// `OrClause`.
    Or(Vec<Clause>),
    /// `MinShouldMatchClause`.
    MinShouldMatch(usize, Vec<Clause>),
}

/// Evaluating a clause: Java's verdict, or froe's refusal (a regex whose
/// outcome froe's engine does not decide).
pub(super) type Verdict = Result<bool, String>;

impl Clause {
    /// `eval(data)`.
    pub(super) fn eval(&self, data: &[u8]) -> Verdict {
        match self {
            Self::Match(detector) => detector.matches(data),
            Self::And(clauses) => {
                for clause in clauses {
                    if !clause.eval(data)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Or(clauses) => {
                for clause in clauses {
                    if clause.eval(data)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::MinShouldMatch(min, clauses) => {
                let mut matches = 0;
                for clause in clauses {
                    if clause.eval(data)? {
                        matches += 1;
                        if matches >= *min {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
        }
    }

    /// `size()`.
    pub(super) fn size(&self) -> usize {
        match self {
            Self::Match(detector) => detector.pattern.len(),
            Self::And(clauses) => clauses.iter().map(Self::size).sum(),
            Self::Or(clauses) | Self::MinShouldMatch(_, clauses) => {
                clauses.iter().map(Self::size).max().unwrap_or(0)
            }
        }
    }
}

impl Detector {
    /// `MagicDetector.parse(type, offset, value, mask)`, `None` where Java
    /// throws (the registry never does).
    pub(super) fn parse(
        kind: &str,
        offset: Option<&str>,
        value: &str,
        mask: Option<&str>,
    ) -> Option<Self> {
        let (begin, end) = match offset {
            None => (0, 0),
            Some(offset) => match offset.split_once(':') {
                None => {
                    let start = offset.parse().ok()?;
                    (start, start)
                }
                Some((start, end)) => (start.parse().ok()?, end.parse().ok()?),
            },
        };
        let pattern = decode_value(value, kind)?;
        let mask = match mask {
            Some(mask) => Some(decode_value(mask, kind)?),
            None => None,
        };
        let is_regex = kind == "regex";
        let pattern_length = pattern.len().max(mask.as_ref().map_or(0, Vec::len));
        let full_mask: Vec<u8> = (0..pattern_length)
            .map(|i| {
                mask.as_ref()
                    .and_then(|mask| mask.get(i))
                    .copied()
                    .unwrap_or(0xFF)
            })
            .collect();
        let masked: Vec<u8> = (0..pattern_length)
            .map(|i| pattern.get(i).map_or(0, |b| b & full_mask[i]))
            .collect();
        if end < begin {
            return None;
        }
        let regex = if is_regex {
            // `Pattern.compile(new String(pattern, UTF_8))`, matched with
            // `lookingAt`: the same as `matches` with any tail allowed.
            let source = String::from_utf8_lossy(&masked);
            Some(Pattern::compile(&format!("(?:{source})(?s:.*)")).ok()?)
        } else {
            None
        };
        Some(Self {
            pattern: masked,
            mask: full_mask,
            regex,
            ignore_case: kind == "stringignorecase",
            begin,
            end,
            length: if is_regex { 8 * 1024 } else { pattern_length },
        })
    }

    /// `detect(new ByteArrayInputStream(data), …) != OCTET_STREAM`.
    fn matches(&self, data: &[u8]) -> Verdict {
        // The skip to `begin` fails when the data ends before it.
        if data.len() < self.begin {
            return Ok(false);
        }
        let range = self.end - self.begin;
        // The buffer: what the stream holds past `begin`, zero-padded.
        let mut buffer = vec![0_u8; self.length + range];
        let available = (data.len() - self.begin).min(buffer.len());
        buffer[..available].copy_from_slice(&data[self.begin..self.begin + available]);
        if let Some(regex) = &self.regex {
            // `ISO_8859_1.decode`: one character per byte.
            let text: Vec<char> = buffer.iter().map(|&b| char::from(b)).collect();
            for start in 0..=range {
                let region: String = text[start..start + self.length].iter().collect();
                match regex.matches(&region) {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(RegexError::TooComplex(_)) => {
                        return Err(
                            "a magic regex whose outcome froe's engine does not decide".into()
                        );
                    }
                    Err(error) => return Err(format!("a magic regex froe cannot run: {error:?}")),
                }
            }
            return Ok(false);
        }
        if available < self.length {
            return Ok(false);
        }
        for start in 0..=range {
            let found = (0..self.length).all(|j| {
                let mut masked = i32::from(buffer[start + j] as i8) & i32::from(self.mask[j] as i8);
                if self.ignore_case && (0..0x80).contains(&masked) {
                    // `Character.toLowerCase(int)`; a negative value is no
                    // code point and stays.
                    masked = i32::from((masked as u8).to_ascii_lowercase());
                }
                masked == i32::from(self.pattern[j] as i8)
            });
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// `MagicDetector.decodeValue`.
fn decode_value(value: &str, kind: &str) -> Option<Vec<u8>> {
    let (digits, radix) = match value.strip_prefix("0x") {
        Some(hex) => (hex, 16),
        None => (value, 8),
    };
    Some(match kind {
        "string" | "regex" | "unicodeLE" | "unicodeBE" => decode_string(value, kind)?,
        "stringignorecase" => decode_string(&value.to_lowercase(), kind)?,
        "byte" => digits.as_bytes().to_vec(),
        "host16" | "little16" => {
            let i = i32::from_str_radix(digits, radix).ok()?;
            vec![i as u8, (i >> 8) as u8]
        }
        "big16" => {
            let i = i32::from_str_radix(digits, radix).ok()?;
            vec![(i >> 8) as u8, i as u8]
        }
        "host32" | "little32" => {
            let i = i64::from_str_radix(digits, radix).ok()?;
            vec![i as u8, (i >> 8) as u8, (i >> 16) as u8, (i >> 24) as u8]
        }
        "big32" => {
            let i = i64::from_str_radix(digits, radix).ok()?;
            vec![(i >> 24) as u8, (i >> 16) as u8, (i >> 8) as u8, i as u8]
        }
        _ => return None,
    })
}

/// `MagicDetector.decodeString`: `0x` hex, else the escapes `\\`, `\xHH`,
/// `\r`, `\n` and up to three octal digits; each character then one byte
/// (two for `unicodeLE`/`unicodeBE`).
fn decode_string(value: &str, kind: &str) -> Option<Vec<u8>> {
    if let Some(hex) = value.strip_prefix("0x") {
        return (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok())
            .collect();
    }
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut decoded: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < units.len() {
        if units[i] != u16::from(b'\\') {
            decoded.push(units[i]);
            i += 1;
            continue;
        }
        let next = *units.get(i + 1)?;
        if next == u16::from(b'\\') {
            decoded.push(next);
            i += 2;
        } else if next == u16::from(b'x') {
            let hex = String::from_utf16(units.get(i + 2..i + 4)?).ok()?;
            decoded.push(u16::from_str_radix(&hex, 16).ok()?);
            i += 4;
        } else if next == u16::from(b'r') {
            decoded.push(u16::from(b'\r'));
            i += 2;
        } else if next == u16::from(b'n') {
            decoded.push(u16::from(b'\n'));
            i += 2;
        } else {
            let mut j = i + 1;
            while j < i + 4
                && j < units.len()
                && (u16::from(b'0')..=u16::from(b'9')).contains(&units[j])
            {
                j += 1;
            }
            // `Short.decode("0" + digits).byteValue()`: octal.
            let octal = String::from_utf16(&units[i + 1..j]).ok()?;
            let number = if octal.is_empty() {
                0
            } else {
                i32::from_str_radix(&octal, 8).ok()?
            };
            // `CharArrayWriter.write` of the signed byte: 0x80 and up widen.
            decoded.push(i16::from(number as u8 as i8) as u16);
            i = j;
        }
    }
    Some(match kind {
        "unicodeLE" => decoded
            .iter()
            .flat_map(|&c| [c as u8, (c >> 8) as u8])
            .collect(),
        "unicodeBE" => decoded
            .iter()
            .flat_map(|&c| [(c >> 8) as u8, c as u8])
            .collect(),
        _ => decoded.iter().map(|&c| c as u8).collect(),
    })
}
