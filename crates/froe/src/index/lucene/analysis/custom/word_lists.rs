//! Word lists from resource files: `AbstractAnalysisFactory.getWordSet`,
//! `getSnowballWordSet`, `getLines` and `splitFileNames`, and
//! `WordlistLoader`'s readers.

use super::char_array_set::CharArraySet;
use super::error::{AnalysisResult, JavaException};
use super::resources::{self, MalformedInput, ResourceLoader};
use super::version::Version;

/// `StopAnalyzer.ENGLISH_STOP_WORDS_SET`.
pub(crate) const ENGLISH_STOP_WORDS: [&str; 33] = [
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "for", "if", "in", "into", "is", "it",
    "no", "not", "of", "on", "or", "such", "that", "the", "their", "then", "there", "these",
    "they", "this", "to", "was", "will", "with",
];

/// A set of `words` under `version`, folded when `ignore_case`.
pub(crate) fn set_of(version: Version, words: &[&str], ignore_case: bool) -> CharArraySet {
    let mut set = CharArraySet::new(version, ignore_case);
    for word in words {
        set.add_str(word);
    }
    set
}

/// `splitFileNames`: split at every comma not preceded by a backslash
/// (`split("(?<!\\\\),")`, so trailing empty names vanish), then a
/// backslash before a comma removed.
pub(crate) fn split_file_names(file_names: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut previous = None;
    for character in file_names.chars() {
        if character == ',' && previous != Some('\\') {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(character);
        }
        previous = Some(character);
    }
    parts.push(current);
    // `String.split` drops trailing empty strings — all of them when the
    // whole input is empty is the one exception: `"".split(…)` is `[""]`.
    if !file_names.is_empty() {
        while parts.last().is_some_and(String::is_empty) {
            parts.pop();
        }
    }
    parts
        .into_iter()
        .map(|part| part.replace("\\,", ","))
        .collect()
}

/// `getLines(loader, resource)`.
pub(crate) fn get_lines(
    loader: &ResourceLoader<'_>,
    resource: &str,
) -> AnalysisResult<Vec<Vec<u16>>> {
    let bytes = loader.open_resource(resource)?;
    Ok(resources::get_lines(&bytes)?)
}

/// `getWordSet(loader, wordFiles, ignoreCase)`: every file's lines, `None`
/// when no file is named.
pub(crate) fn get_word_set(
    loader: &ResourceLoader<'_>,
    version: Version,
    word_files: &str,
    ignore_case: bool,
) -> AnalysisResult<Option<CharArraySet>> {
    let files = split_file_names(word_files);
    if files.is_empty() {
        return Ok(None);
    }
    let mut words = CharArraySet::new(version, ignore_case);
    for file in files {
        for line in get_lines(loader, super::java::trim_str(&file))? {
            words.add(&line);
        }
    }
    Ok(Some(words))
}

/// `getSnowballWordSet(loader, wordFiles, ignoreCase)`: strict UTF-8, `|`
/// comments, several words per line separated by `\s+`.
pub(crate) fn get_snowball_word_set(
    loader: &ResourceLoader<'_>,
    version: Version,
    word_files: &str,
    ignore_case: bool,
) -> AnalysisResult<Option<CharArraySet>> {
    let files = split_file_names(word_files);
    if files.is_empty() {
        return Ok(None);
    }
    let mut words = CharArraySet::new(version, ignore_case);
    for file in files {
        let bytes = loader.open_resource(super::java::trim_str(&file))?;
        let units = resources::decode_utf8(&bytes, MalformedInput::Report)?;
        add_snowball_words(&units, &mut words);
    }
    Ok(Some(words))
}

/// `WordlistLoader.getSnowballWordSet(reader, result)`.
pub(crate) fn add_snowball_words(units: &[u16], words: &mut CharArraySet) {
    for line in resources::read_lines(units) {
        let line = match line.iter().position(|&unit| unit == u16::from(b'|')) {
            Some(comment) => &line[..comment],
            None => &line[..],
        };
        for word in line.split(|&unit| is_java_space_unit(unit)) {
            if !word.is_empty() {
                words.add(word);
            }
        }
    }
}

/// `\s` of `java.util.regex` over a UTF-16 unit.
pub(crate) const fn is_java_space_unit(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d)
}

/// `WordlistLoader.getWordSet(reader, matchVersion)` over replacement-
/// decoded text, as Oak's `loadStopwordSet` reads a `stopwords` node:
/// every line trimmed, none skipped.
pub(crate) fn word_set_from_replacement_text(bytes: &[u8], version: Version) -> CharArraySet {
    let units = resources::decode_utf8(bytes, MalformedInput::Replace).unwrap_or_default();
    let mut words = CharArraySet::new(version, false);
    for line in resources::read_lines(&units) {
        words.add(super::java::trim(&line));
    }
    words
}

/// `WordlistLoader.getWordSet(reader, comment, result)` over lines already
/// read: lines starting with `comment` skipped, the rest trimmed.
pub(crate) fn add_lines_without_comments(
    lines: &[Vec<u16>],
    comment: &str,
    words: &mut CharArraySet,
) {
    let comment: Vec<u16> = comment.encode_utf16().collect();
    for line in lines {
        if !line.starts_with(&comment) {
            words.add(super::java::trim(line));
        }
    }
}

/// The error a factory raises for a `format` it does not know.
pub(crate) fn unknown_format(format: &str) -> JavaException {
    JavaException::illegal_argument(format!(
        "Unknown 'format' specified for 'words' file: {format}"
    ))
}
