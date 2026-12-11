//! `PDFBox` 2.0.35's direction handling of extracted text:
//! `PDFTextStripper.handleDirection` (over [`crate::java::bidi`], the
//! image's `java.text.Bidi`) with its `BidiMirroring.txt` map, and
//! `TextPosition.getVisuallyOrderedUnicode`.
//!
//! Both follow `PDFBox`'s own code (Apache-2.0). Spec:
//! `docs/clean-room/spec-java-bidi.md` §1. Written clean-room; no JDK or
//! prior-port source consulted.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::java::bidi::{Bidi, DIRECTION_DEFAULT_LEFT_TO_RIGHT, reorder_visually};
use crate::java::unicode::character::is_mirrored;
use crate::tika::pdf::font_data::unicode::{
    RIGHT_TO_LEFT, RIGHT_TO_LEFT_ARABIC, character_directionality,
};

use super::strings::reverse;

/// `MIRRORING_CHAR_MAP`: `PDFBox`'s `BidiMirroring.txt` read as its
/// `parseBidiFile` does, each code point cast to a `char` and a later
/// line replacing an earlier one.
fn mirroring() -> &'static HashMap<u16, u16> {
    static MAP: OnceLock<HashMap<u16, u16>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        for line in include_str!("bidi-mirroring.txt").lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let (from, to) = line.split_once(' ').expect("bidi-mirroring.txt: a pair");
            let unit = |field: &str| {
                u32::from_str_radix(field, 16).expect("bidi-mirroring.txt: hex") as u16
            };
            map.insert(unit(from), unit(to));
        }
        map
    })
}

/// `String.codePointAt(index)`: the supplementary code point when a high
/// surrogate there is followed by a low one, else the unit itself.
fn code_point_at(text: &[u16], index: usize) -> u32 {
    let unit = text[index];
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&next) = text.get(index + 1)
        && (0xDC00..0xE000).contains(&next)
    {
        return 0x1_0000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(next) - 0xDC00);
    }
    u32::from(unit)
}

/// `handleDirection(word)`: the word as is when `java.text.Bidi` (default
/// left-to-right) finds it purely left-to-right; else its runs in visual
/// order, each odd-level run reversed unit by unit with mirrored
/// characters replaced from the map.
pub(crate) fn handle_direction(word: &[u16]) -> Vec<u16> {
    let bidi = Bidi::new(word, DIRECTION_DEFAULT_LEFT_TO_RIGHT);
    if !bidi.is_mixed() && bidi.base_level() == 0 {
        return word.to_vec();
    }
    let count = bidi.run_count();
    let levels: Vec<i32> = (0..count)
        .map(|run| i32::from(bidi.run_level(run)))
        .collect();
    let mut runs: Vec<usize> = (0..count).collect();
    reorder_visually(&levels, &mut runs);

    let mut result = Vec::with_capacity(word.len());
    for &run in &runs {
        let (start, end) = (bidi.run_start(run), bidi.run_limit(run));
        if levels[run] & 1 != 0 {
            for at in (start..end).rev() {
                let character = word[at];
                if is_mirrored(code_point_at(word, at)) {
                    result.push(*mirroring().get(&character).unwrap_or(&character));
                } else {
                    result.push(character);
                }
            }
        } else {
            result.extend_from_slice(&word[start..end]);
        }
    }
    result
}

/// `TextPosition.getVisuallyOrderedUnicode()`: the text reversed
/// (`StringBuilder.reverse`) when it holds more than one code point and
/// one of them is R or AL to `Character.getDirectionality`.
pub(crate) fn visually_ordered_unicode(text: &[u16]) -> Vec<u16> {
    let mut index = 0;
    while index < text.len() {
        let point = code_point_at(text, index);
        let next = index + if point >= 0x1_0000 { 2 } else { 1 };
        let directionality = character_directionality(point);
        if matches!(directionality, Some(RIGHT_TO_LEFT | RIGHT_TO_LEFT_ARABIC))
            && (index != 0 || next < text.len())
        {
            return reverse(text);
        }
        index = next;
    }
    text.to_vec()
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{handle_direction, visually_ordered_unicode};
    use crate::java::bidi::{Bidi, DIRECTION_DEFAULT_LEFT_TO_RIGHT};

    fn units(hex: &str) -> Vec<u16> {
        (0..hex.len())
            .step_by(4)
            .map(|at| u16::from_str_radix(&hex[at..at + 4], 16).expect("hex unit"))
            .collect()
    }

    fn hex(units: &[u16]) -> String {
        units.iter().fold(String::new(), |mut out, unit| {
            let _ = write!(out, "{unit:04x}");
            out
        })
    }

    /// The image's full sample lines of `bidi-vectors.txt` (pdf-text pack;
    /// see its README): `LINE INDEX KIND TEXT BASE MIXED LEVELS RUNS
    /// HANDLE_DIRECTION VISUAL`, texts as hex UTF-16 units. Only these
    /// lines are checked: redrawing the digested strings would need the
    /// generator, a dirty-room tool.
    #[test]
    fn the_image_sample_lines_match() {
        let text = crate::tika::test_fixtures::text("pdf-text", "bidi-vectors.txt");
        let mut failures = Vec::new();
        let mut count = 0;
        for line in text.lines().filter(|line| line.starts_with("LINE ")) {
            let fields: Vec<&str> = line.split(' ').collect();
            assert_eq!(fields.len(), 10, "{line}");
            let word = units(fields[3]);
            let bidi = Bidi::new(&word, DIRECTION_DEFAULT_LEFT_TO_RIGHT);
            let levels = (0..word.len()).fold(String::new(), |mut out, at| {
                let _ = write!(out, "{:02x}", bidi.level_at(at));
                out
            });
            let runs: Vec<String> = (0..bidi.run_count())
                .map(|run| {
                    let (start, limit) = (bidi.run_start(run), bidi.run_limit(run));
                    format!("{start}:{limit}:{}", bidi.run_level(run))
                })
                .collect();
            let actual = [
                bidi.base_level().to_string(),
                u8::from(bidi.is_mixed()).to_string(),
                levels,
                runs.join(","),
                hex(&handle_direction(&word)),
                hex(&visually_ordered_unicode(&word)),
            ];
            if actual.iter().zip(&fields[4..]).any(|(a, e)| a != e) {
                failures.push(format!("{line}\n  actual {}", actual.join(" ")));
            }
            count += 1;
        }
        assert_eq!(count, 541, "the pack's sample lines");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
