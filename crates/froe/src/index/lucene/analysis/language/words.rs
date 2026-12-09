//! Word sets, and the readers that fill them from resources.
//!
//! [`TermSet`] is `CharArraySet`: exact UTF-16 membership, or — when built
//! to ignore case — membership after `Character.toLowerCase` per code
//! point (per `char` before `LUCENE_31`, whose `CharacterUtils` did not
//! know surrogate pairs). The readers are `WordlistLoader`'s and the
//! factories' `getWordSet` / `getSnowballWordSet`, line for line:
//! `BufferedReader.readLine` terminators, `String.trim`, the comment rules.

use std::collections::HashSet;

use super::args::split_file_names;
use super::{BuildError, MatchVersion, ResourceLoader};
use crate::index::lucene::analysis::unicode::to_lower_case;

/// `CharArraySet`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TermSet {
    words: HashSet<Vec<u16>>,
    ignore_case: bool,
    match_version: MatchVersion,
}

impl TermSet {
    /// An empty set.
    #[must_use]
    pub fn new(match_version: MatchVersion, ignore_case: bool) -> Self {
        Self {
            words: HashSet::new(),
            ignore_case,
            match_version,
        }
    }

    /// A set of these words.
    #[must_use]
    pub fn of<'a>(
        match_version: MatchVersion,
        ignore_case: bool,
        words: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut set = Self::new(match_version, ignore_case);
        for word in words {
            set.add_str(word);
        }
        set
    }

    /// Whether the set folds case.
    #[must_use]
    pub fn ignores_case(&self) -> bool {
        self.ignore_case
    }

    /// `add(String)`.
    pub fn add_str(&mut self, word: &str) {
        let units: Vec<u16> = word.encode_utf16().collect();
        self.add(&units);
    }

    /// `add(char[])`: an ignore-case set stores the lower case.
    pub fn add(&mut self, word: &[u16]) {
        let key = self.key(word);
        self.words.insert(key);
    }

    /// `contains(char[], off, len)`.
    #[must_use]
    pub fn contains(&self, word: &[u16]) -> bool {
        if self.ignore_case {
            self.words.contains(&self.key(word))
        } else {
            self.words.contains(word)
        }
    }

    /// How many entries the set holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.words.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    fn key(&self, word: &[u16]) -> Vec<u16> {
        if !self.ignore_case {
            return word.to_vec();
        }
        if self.match_version.on_or_after(MatchVersion::Lucene31) {
            lower_case_code_points(word)
        } else {
            word.iter()
                .map(|&unit| to_lower_case(u32::from(unit)) as u16)
                .collect()
        }
    }
}

/// `CharacterUtils.toLowerCase` of the `Java5` utilities: each code point
/// through `Character.toLowerCase(int)`, written back in as many units.
#[must_use]
pub fn lower_case_code_points(word: &[u16]) -> Vec<u16> {
    let mut lowered = Vec::with_capacity(word.len());
    let mut at = 0;
    while at < word.len() {
        let (point, width) = crate::index::lucene::analysis::code_point_at(word, at);
        push_code_point(&mut lowered, to_lower_case(point));
        at += width;
    }
    lowered
}

/// Appends a code point as UTF-16 — `Character.toChars`.
pub fn push_code_point(units: &mut Vec<u16>, point: u32) {
    if point >= 0x1_0000 {
        let offset = point - 0x1_0000;
        units.push(0xd800 + (offset >> 10) as u16);
        units.push(0xdc00 + (offset & 0x3ff) as u16);
    } else {
        units.push(point as u16);
    }
}

/// Decodes a resource as `IOUtils.getDecodingReader(…, UTF_8)` does —
/// refusing malformed input rather than replacing it.
pub fn decode_strict(name: &str, bytes: &[u8]) -> Result<String, BuildError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| BuildError::Configuration {
        message: format!("Input length = 1 (malformed UTF-8 in {name})"),
    })
}

/// `BufferedReader.readLine` over a whole text: lines end at `\n`, `\r`
/// or `\r\n`, and a final line without a terminator still counts.
#[must_use]
pub fn read_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => {
                lines.push(&text[start..at]);
                at += 1;
                start = at;
            }
            b'\r' => {
                lines.push(&text[start..at]);
                at += 1;
                if at < bytes.len() && bytes[at] == b'\n' {
                    at += 1;
                }
                start = at;
            }
            _ => at += 1,
        }
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `String.trim`: strips every leading and trailing `char` at or below
/// U+0020.
#[must_use]
pub fn java_trim(text: &str) -> &str {
    text.trim_matches(|character: char| character <= ' ')
}

/// `WordlistLoader.getLines`: a leading byte-order mark dropped from the
/// first line kept, `#` comment lines and blank lines skipped, the rest
/// trimmed.
#[must_use]
pub fn get_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in read_lines(text) {
        let line = if lines.is_empty() {
            line.strip_prefix('\u{feff}').unwrap_or(line)
        } else {
            line
        };
        if line.starts_with('#') {
            continue;
        }
        let trimmed = java_trim(line);
        if !trimmed.is_empty() {
            lines.push(trimmed.to_owned());
        }
    }
    lines
}

/// `WordlistLoader.getWordSet(reader, comment, set)` — or, with no
/// comment, `getWordSet(reader, set)`: every line trimmed and added,
/// including the empty one a blank line trims to.
pub fn add_word_set(text: &str, comment: Option<&str>, set: &mut TermSet) {
    for line in read_lines(text) {
        if comment.is_some_and(|prefix| line.starts_with(prefix)) {
            continue;
        }
        set.add_str(java_trim(line));
    }
}

/// `WordlistLoader.getSnowballWordSet`: `|` starts a comment, and words
/// are what `\s+` separates.
pub fn add_snowball_word_set(text: &str, set: &mut TermSet) {
    for line in read_lines(text) {
        let line = line.find('|').map_or(line, |comment| &line[..comment]);
        for word in line.split([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']) {
            if !word.is_empty() {
                set.add_str(word);
            }
        }
    }
}

/// Which reader a factory's `getWordSet` uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordSetFormat {
    /// `getWordSet`: one word per line, `#` comments.
    Lines,
    /// `getSnowballWordSet`: the Snowball distribution's stop-file format.
    Snowball,
}

/// The factories' `getWordSet(loader, wordFiles, ignoreCase)` and
/// `getSnowballWordSet`: `None` when the comma-separated list names no
/// file at all.
pub fn load_word_set(
    loader: &dyn ResourceLoader,
    files: &str,
    format: WordSetFormat,
    match_version: MatchVersion,
    ignore_case: bool,
) -> Result<Option<TermSet>, BuildError> {
    let names = split_file_names(files);
    if names.is_empty() {
        return Ok(None);
    }
    let mut set = TermSet::new(match_version, ignore_case);
    for name in names {
        let name = java_trim(&name);
        let bytes = loader
            .open(name)
            .ok_or_else(|| BuildError::MissingResource {
                name: name.to_owned(),
            })?;
        let text = decode_strict(name, &bytes)?;
        match format {
            WordSetFormat::Lines => {
                for line in get_lines(&text) {
                    set.add_str(&line);
                }
            }
            WordSetFormat::Snowball => add_snowball_word_set(&text, &mut set),
        }
    }
    Ok(Some(set))
}

#[cfg(test)]
mod tests {
    use super::{MatchVersion, TermSet, get_lines, read_lines};

    #[test]
    fn read_lines_knows_all_three_terminators() {
        assert_eq!(read_lines("a\rb\r\nc\nd"), ["a", "b", "c", "d"]);
        assert_eq!(read_lines("a\n\n"), ["a", ""]);
    }

    #[test]
    fn get_lines_drops_bom_comments_and_blanks() {
        assert_eq!(
            get_lines("\u{feff}one\n# two\n  three \n\n"),
            ["one", "three"]
        );
    }

    #[test]
    fn ignore_case_sets_fold_queries() {
        let set = TermSet::of(MatchVersion::Lucene47, true, ["Der"]);
        assert!(set.contains(&"DER".encode_utf16().collect::<Vec<_>>()));
        let exact = TermSet::of(MatchVersion::Lucene47, false, ["Der"]);
        assert!(!exact.contains(&"der".encode_utf16().collect::<Vec<_>>()));
    }
}
