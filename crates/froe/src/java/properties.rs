//! `java.util.Properties`: logical lines spliced across odd backslashes,
//! the three separator characters, the escape decoding, and the
//! last-duplicate-wins rule.

use crate::error::{Error, Result};

/// Decodes the key/value entries produced by `Properties.load(Reader)`. Java
/// strings are represented as UTF-16 code units so even escaped surrogate code
/// units can be retained without manufacturing invalid Rust `char`s.
pub(crate) fn parse_java_properties(content: &str) -> Result<Vec<(Vec<u16>, Vec<u16>)>> {
    let mut properties = Vec::new();
    for line in java_property_logical_lines(content) {
        let (key, value) = split_java_property(&line);
        properties.push((
            decode_java_property_component(key)?,
            decode_java_property_component(value)?,
        ));
    }
    Ok(properties)
}

pub(crate) fn java_property_logical_lines(content: &str) -> Vec<Vec<char>> {
    let characters: Vec<char> = content.chars().collect();
    let mut lines = Vec::new();
    let mut logical = Vec::new();
    let mut continuation = false;
    let mut cursor = 0usize;

    while cursor < characters.len() {
        let start = cursor;
        while cursor < characters.len() && !matches!(characters[cursor], '\r' | '\n') {
            cursor += 1;
        }
        let line_terminated = cursor < characters.len();
        let end = cursor;
        let mut crlf = false;
        if line_terminated {
            let terminator = characters[cursor];
            cursor += 1;
            if terminator == '\r' && cursor < characters.len() && characters[cursor] == '\n' {
                cursor += 1;
                crlf = true;
            }
        }

        let natural = &characters[start..end];
        let first_content = natural
            .iter()
            .position(|character| !is_java_property_whitespace(*character))
            .unwrap_or(natural.len());
        let natural = &natural[first_content..];
        // Observed behaviour (inventory R57 vectors): while the logical line
        // has no characters yet, even after a continuation, a blank or
        // comment line ends it and nothing is produced.
        if logical.is_empty()
            && natural
                .first()
                .is_none_or(|character| matches!(*character, '#' | '!'))
        {
            continuation = false;
            continue;
        }

        let trailing_backslashes = natural
            .iter()
            .rev()
            .take_while(|character| **character == '\\')
            .count();
        let continues = trailing_backslashes % 2 == 1;
        let append_end = natural.len() - usize::from(continues);
        logical.extend_from_slice(&natural[..append_end]);
        if continues && line_terminated {
            continuation = true;
            // Observed behaviour: a continuation `\r` whose logical line is
            // still empty does not absorb the `\n` after it; that `\n` reads
            // as a blank line.
            if crlf && logical.is_empty() {
                cursor -= 1;
            }
            continue;
        }

        if !logical.is_empty() {
            lines.push(std::mem::take(&mut logical));
        } else if continues && !line_terminated {
            // Observed behaviour: a lone backslash at end of input still
            // yields one property, with an empty key and an empty value.
            lines.push(Vec::new());
        }
        continuation = false;
    }

    // Java removes an odd terminal backslash and returns the accumulated line
    // when EOF follows a continuation marker without another physical line.
    if continuation || !logical.is_empty() {
        lines.push(logical);
    }
    lines
}

/// Splits one logical line (leading whitespace already removed) into its raw,
/// still-escaped key and value, as the `Properties.load(Reader)` Javadoc
/// describes: the key runs up to the first `=`, `:` or whitespace that is not
/// preceded by an escaping backslash; then whitespace is skipped, at most one
/// `=` or `:` is skipped, and whitespace is skipped again; the rest is the
/// value.
///
/// Written clean-room (inventory R57) from that Javadoc and the probe vectors
/// under `tests/fixtures/clean-room/r57-properties/`; no JDK or prior-port
/// source consulted.
pub(crate) fn split_java_property(line: &[char]) -> (&[char], &[char]) {
    let mut key_end = 0usize;
    while let Some(&character) = line.get(key_end) {
        if character == '\\' {
            // The escaped character, whatever it is, belongs to the key.
            key_end = (key_end + 2).min(line.len());
            continue;
        }
        if matches!(character, '=' | ':') || is_java_property_whitespace(character) {
            break;
        }
        key_end += 1;
    }

    let skip_whitespace = |from: usize| {
        line[from..]
            .iter()
            .position(|character| !is_java_property_whitespace(*character))
            .map_or(line.len(), |offset| from + offset)
    };
    let mut value_start = skip_whitespace(key_end);
    if line
        .get(value_start)
        .is_some_and(|character| matches!(*character, '=' | ':'))
    {
        value_start = skip_whitespace(value_start + 1);
    }
    (&line[..key_end], &line[value_start..])
}

pub(crate) fn decode_java_property_component(component: &[char]) -> Result<Vec<u16>> {
    let mut decoded = Vec::with_capacity(component.len());
    let mut cursor = 0usize;
    while cursor < component.len() {
        let character = component[cursor];
        cursor += 1;
        if character != '\\' {
            push_java_property_character(&mut decoded, character);
            continue;
        }
        let Some(&escaped) = component.get(cursor) else {
            return Err(Error::InvalidFormat {
                details: "malformed trailing escape in manifest properties".to_owned(),
            });
        };
        cursor += 1;
        match escaped {
            't' => decoded.push('\t' as u16),
            'n' => decoded.push('\n' as u16),
            'r' => decoded.push('\r' as u16),
            'f' => decoded.push('\u{c}' as u16),
            'u' => {
                let mut value = 0u32;
                for _ in 0..4 {
                    let Some(&digit) = component.get(cursor) else {
                        return Err(malformed_java_unicode_escape());
                    };
                    cursor += 1;
                    let Some(digit) = java_hex_digit(digit) else {
                        return Err(malformed_java_unicode_escape());
                    };
                    value = value * 16 + digit;
                }
                decoded.push(value as u16);
            }
            _ => push_java_property_character(&mut decoded, escaped),
        }
    }
    Ok(decoded)
}

pub(crate) fn push_java_property_character(decoded: &mut Vec<u16>, character: char) {
    let mut encoded = [0u16; 2];
    decoded.extend_from_slice(character.encode_utf16(&mut encoded));
}

pub(crate) fn malformed_java_unicode_escape() -> Error {
    Error::InvalidFormat {
        details: "malformed \\uXXXX escape in manifest properties".to_owned(),
    }
}

pub(crate) fn java_hex_digit(character: char) -> Option<u32> {
    match character {
        '0'..='9' => Some(character as u32 - '0' as u32),
        'a'..='f' => Some(character as u32 - 'a' as u32 + 10),
        'A'..='F' => Some(character as u32 - 'A' as u32 + 10),
        _ => None,
    }
}

pub(crate) fn java_property_ascii(value: &str) -> Vec<u16> {
    value.bytes().map(u16::from).collect()
}

pub(crate) fn is_java_property_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\u{c}')
}

#[cfg(test)]
mod tests {
    use super::{malformed_java_unicode_escape, parse_java_properties};
    use crate::clean_room::{self, Case, Outcome};

    fn hex_units(units: &[u16]) -> String {
        units
            .iter()
            .map(|unit| format!("{unit:x}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// `PropertiesProbe`'s result column: the entries in `put` order.
    fn load(case: &Case) -> Outcome {
        let text = case.input_text().expect("well-formed probe text");
        match parse_java_properties(&text) {
            Ok(entries) => Outcome::returned(
                &entries
                    .iter()
                    .map(|(key, value)| format!("{}/{}", hex_units(key), hex_units(value)))
                    .collect::<Vec<_>>()
                    .join(";"),
            ),
            Err(error) if error.to_string() == malformed_java_unicode_escape().to_string() => {
                Outcome::threw(
                    "java.lang.IllegalArgumentException",
                    "Malformed \\uxxxx encoding.",
                )
            }
            Err(error) => Outcome::threw("froe", &error.to_string()),
        }
    }

    /// Hand-picked texts: separators, whitespace runs, escapes, continuations,
    /// comments and malformed `\u` escapes (inventory R57).
    #[test]
    fn hand_picked_texts_match_the_image() {
        clean_room::load("r57-properties/hand.tsv")
            .compare(load)
            .assert_conforms();
    }

    /// Every text of up to four units over the probe's 13-unit alphabet.
    #[test]
    fn exhaustive_short_texts_match_the_image() {
        clean_room::load("r57-properties/sweep-4.tsv.gz")
            .compare(load)
            .assert_conforms();
    }

    /// 20,000 seeded random texts built from separator, escape and
    /// line-structure pieces.
    #[test]
    fn seeded_random_texts_match_the_image() {
        clean_room::load("r57-properties/fuzz-seed-20261211.tsv.gz")
            .compare(load)
            .assert_conforms();
    }

    /// Every `*.tsv.gz` in `FROE_R57_FUZZ_DIRECTORY`: the uncommitted full
    /// parity corpus (`sweep 5`, large `fuzz` runs; process.md §4.5).
    #[test]
    #[ignore = "runs the uncommitted full corpus; set FROE_R57_FUZZ_DIRECTORY"]
    fn full_parity_corpus_matches_the_image() {
        let directory =
            std::env::var("FROE_R57_FUZZ_DIRECTORY").expect("set FROE_R57_FUZZ_DIRECTORY");
        let cases = clean_room::compare_directory(&directory, load);
        eprintln!("{cases} cases conform");
    }
}
