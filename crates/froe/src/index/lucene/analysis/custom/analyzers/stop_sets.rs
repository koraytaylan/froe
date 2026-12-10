//! The default stop sets of Lucene 4.7.2's analyzers, loaded the way each
//! analyzer's `DefaultSetHolder` loads its file.
//!
//! Every default set is a case-sensitive `CharArraySet` of
//! `LUCENE_CURRENT`, read from the bundle's class path through
//! `IOUtils.getDecodingReader` (strict UTF-8; the files are well-formed)
//! with one of three readers:
//!
//! * `StopwordAnalyzerBase.loadStopwordSet(false, …, "#")` and
//!   `WordlistLoader.getWordSet(reader, "#", …)`: lines starting with `#`
//!   skipped, the rest trimmed and added — an empty line adds the empty
//!   word;
//! * `WordlistLoader.getWordSet(reader, …)`: every line trimmed and added;
//! * `WordlistLoader.getSnowballWordSet`: `|` comments, words split on
//!   `\s+`.

use super::super::char_array_set::CharArraySet;
use super::super::error::AnalysisResult;
use super::super::java::trim;
use super::super::resources::{MalformedInput, classpath_resource, decode_utf8, read_lines};
use super::super::version::Version;
use super::super::word_lists::{
    ENGLISH_STOP_WORDS, add_lines_without_comments, add_snowball_words, set_of,
};
use super::words::{FRENCH_STOP_WORDS, GERMAN_STOP_WORDS, RUSSIAN_STOP_WORDS_30};

/// Where an analyzer's default stop set comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopSource {
    /// `StopAnalyzer.ENGLISH_STOP_WORDS_SET`.
    English,
    /// A class-path file read with `#` comments skipped.
    Commented(&'static str),
    /// A class-path file read line by line, nothing skipped.
    Lines(&'static str),
    /// A class-path file in the Snowball format.
    Snowball(&'static str),
    /// `GermanAnalyzer`'s pre-3.1 array.
    German30,
    /// `FrenchAnalyzer`'s pre-3.1 array.
    French30,
    /// `RussianAnalyzer`'s pre-3.1 array.
    Russian30,
}

/// The text of a class-path file the bundle carries.
///
/// # Panics
///
/// Never for a path a [`Recipe`](super::recipes::Recipe) names: every
/// default stop set is carried, as `every_default_stop_set_is_carried`
/// checks.
fn file_units(path: &str) -> AnalysisResult<Vec<u16>> {
    let bytes = classpath_resource(path)
        .unwrap_or_else(|| panic!("the default stop set {path} is carried"));
    Ok(decode_utf8(bytes, MalformedInput::Report)?)
}

/// The lines of a class-path file the bundle carries.
fn file_lines(path: &str) -> AnalysisResult<Vec<Vec<u16>>> {
    Ok(read_lines(&file_units(path)?))
}

/// Loads a default stop set.
pub(crate) fn load(source: StopSource) -> AnalysisResult<CharArraySet> {
    let current = Version::LuceneCurrent;
    let mut words = CharArraySet::new(current, false);
    match source {
        StopSource::English => return Ok(set_of(current, &ENGLISH_STOP_WORDS, false)),
        StopSource::German30 => return Ok(set_of(current, &GERMAN_STOP_WORDS, false)),
        StopSource::French30 => return Ok(set_of(current, &FRENCH_STOP_WORDS, false)),
        StopSource::Russian30 => return Ok(set_of(current, &RUSSIAN_STOP_WORDS_30, false)),
        StopSource::Commented(path) => {
            add_lines_without_comments(&file_lines(path)?, "#", &mut words);
        }
        StopSource::Lines(path) => {
            for line in file_lines(path)? {
                words.add(trim(&line));
            }
        }
        StopSource::Snowball(path) => add_snowball_words(&file_units(path)?, &mut words),
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::super::super::version::Version;
    use super::super::CLASSES;
    use super::load;

    /// Every `(Version)` constructor's default stop set, on either side of
    /// the 3.1 and 3.6 changes, loads from what the port carries.
    #[test]
    fn every_default_stop_set_is_carried() {
        let versions = [
            Version::Lucene30,
            Version::Lucene31,
            Version::Lucene35,
            Version::Lucene36,
            Version::LuceneCurrent,
        ];
        let mut loaded = 0;
        for recipe in CLASSES.iter().filter_map(|class| class.recipe) {
            for version in versions {
                let source = recipe.default_stop_source(version);
                load(source).unwrap_or_else(|error| panic!("{recipe:?} {version:?}: {error}"));
                loaded += 1;
            }
        }
        assert!(loaded > 100, "{loaded}");
    }
}
