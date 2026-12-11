//! The language analyzers an index definition can name by class.
//!
//! Oak's `NodeStateAnalyzerFactory.createAnalyzerViaReflection` loads the
//! class named by `analyzers/<name>/@class` and calls its `(Version)`
//! constructor — or `(Version, CharArraySet)` when the class extends
//! `StopwordAnalyzerBase` and the node has a `stopwords` child, whose
//! blob `WordlistLoader.getWordSet` reads, case-sensitively, as UTF-8 with
//! malformed input replaced. Nothing else reaches the constructor, so a
//! stem-exclusion set is always empty here and the `SetKeywordMarkerFilter`
//! the chains add only for a non-empty one never appears.
//!
//! [`analyzer`] answers for the 32 language classes of
//! `lucene-analyzers-common` 4.7.2 that have a `(Version)` constructor.
//! `ChineseAnalyzer` and `SnowballAnalyzer` have none, so Oak cannot build
//! them and neither does this; the generic classes (`StandardAnalyzer`,
//! `ClassicAnalyzer`, …) belong to the generic half of the port.
//!
//! Each chain is its class's `createComponents` for the version given,
//! branch for branch. The language steps are built through
//! [`super::build`] from the same SPI factories an `analyzers` node would
//! name, with the arguments that make each factory create exactly the
//! filter the analyzer constructs.

mod chains;
mod core_filters;
mod stop_sets;

use std::fmt;

use super::{BuildError, LanguageFilter, MatchVersion, StreamEnd, Term, TermSet, TermStream};

/// The tokenizer a chain starts with. Only [`Tokenizer::Standard`] at
/// `LUCENE_47` or later is the grammar this crate's standard tokenizer
/// implements; the rest are the generic half's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tokenizer {
    /// `StandardTokenizer(matchVersion)`, whose grammar depends on the
    /// version: 4.7's from `LUCENE_47`, 4.0's from `LUCENE_40`, and older
    /// ones before.
    Standard(MatchVersion),
    /// `ArabicLetterTokenizer(matchVersion)`, before `LUCENE_31`.
    ArabicLetter(MatchVersion),
    /// `RussianLetterTokenizer(matchVersion)`, before `LUCENE_31`.
    RussianLetter(MatchVersion),
    /// `IndicTokenizer(matchVersion)`, before `LUCENE_36`.
    Indic(MatchVersion),
    /// `CJKTokenizer`, before `LUCENE_36`.
    Cjk,
}

/// Why an analyzer could not be built or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnalyzerError {
    /// Not a language analyzer class of this module.
    UnknownClass {
        /// The class name as given.
        name: String,
    },
    /// The class exists but has no `(Version)` constructor, so Oak's
    /// reflection throws `NoSuchMethodException`.
    NoVersionConstructor {
        /// The class name.
        name: String,
    },
    /// A language step refused to build.
    Build(BuildError),
    /// The chain starts with a tokenizer this module does not carry; run
    /// it elsewhere and hand its stream to [`LanguageAnalyzer::filter`].
    TokenizerUnavailable(Tokenizer),
}

impl fmt::Display for AnalyzerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownClass { name } => write!(formatter, "no language analyzer class {name}"),
            Self::NoVersionConstructor { name } => {
                write!(formatter, "{name} has no (Version) constructor")
            }
            Self::Build(error) => write!(formatter, "{error}"),
            Self::TokenizerUnavailable(tokenizer) => {
                write!(
                    formatter,
                    "tokenizer {tokenizer:?} is not part of this module"
                )
            }
        }
    }
}

impl std::error::Error for AnalyzerError {}

/// One language analyzer, built once per definition.
#[derive(Debug)]
pub struct LanguageAnalyzer {
    class_name: &'static str,
    persian_char_filter: bool,
    tokenizer: Tokenizer,
    filters: Vec<Box<dyn LanguageFilter>>,
}

impl LanguageAnalyzer {
    /// The class this analyzer is.
    #[must_use]
    pub fn class_name(&self) -> &'static str {
        self.class_name
    }

    /// The tokenizer its chain starts with.
    #[must_use]
    pub fn tokenizer(&self) -> Tokenizer {
        self.tokenizer
    }

    /// Whether `initReader` wraps the text in `PersianCharFilter` — which
    /// turns every U+200C into a space and moves no offset.
    #[must_use]
    pub fn applies_persian_char_filter(&self) -> bool {
        self.persian_char_filter
    }

    /// Runs the chain's filters over a stream its tokenizer produced.
    #[must_use]
    pub fn filter(&self, tokens: TermStream) -> TermStream {
        self.filters
            .iter()
            .fold(tokens, |stream, filter| filter.filter(stream))
    }

    /// Runs the whole chain over one value — when its tokenizer is the
    /// standard grammar of `LUCENE_47`, the only one this crate carries.
    pub fn tokens(&self, text: &str) -> Result<TermStream, AnalyzerError> {
        match self.tokenizer {
            Tokenizer::Standard(version) if version.on_or_after(MatchVersion::Lucene47) => {}
            other => return Err(AnalyzerError::TokenizerUnavailable(other)),
        }
        let mut units: Vec<u16> = text.encode_utf16().collect();
        if self.persian_char_filter {
            units = super::normalizers::arabic::persian_char_filter(&units);
        }
        Ok(self.filter(standard_tokens(&units)))
    }
}

/// The crate's `StandardTokenizer` at `LUCENE_47`, in this module's terms.
fn standard_tokens(units: &[u16]) -> TermStream {
    let staged = crate::index::lucene::analysis::standard_tokenizer::tokenize(units);
    TermStream {
        terms: staged
            .tokens
            .into_iter()
            .map(|staged| {
                let mut term = Term::new("", staged.token.start_offset, staged.token.end_offset);
                // The tokenizer's exact units, unpaired surrogates included.
                term.term = staged.token.term;
                term.position_increment = staged.token.position_increment;
                term.token_type = staged.token.token_type;
                term.stop = StreamEnd {
                    position_increment: staged.stop.position_increment,
                    offset: staged.stop.offset,
                };
                term
            })
            .collect(),
        end: StreamEnd {
            position_increment: staged.end.position_increment,
            offset: staged.end.offset,
        },
        failure: None,
    }
}

/// Whether Oak would hand this class a `stopwords` set: it must extend
/// `StopwordAnalyzerBase`, which `DutchAnalyzer` does not.
#[must_use]
pub fn takes_stopwords(class_name: &str) -> bool {
    chains::find(class_name).is_some_and(|class| class.takes_stopwords)
}

/// Builds the analyzer Oak's reflection builds for `class_name` at
/// `match_version`, with the definition's `stopwords` blob when it has one
/// (ignored for a class that does not take one, as Oak ignores it).
pub fn analyzer(
    class_name: &str,
    match_version: MatchVersion,
    stopwords: Option<&[u8]>,
) -> Result<LanguageAnalyzer, AnalyzerError> {
    if chains::WITHOUT_VERSION_CONSTRUCTOR.contains(&class_name) {
        return Err(AnalyzerError::NoVersionConstructor {
            name: class_name.to_owned(),
        });
    }
    let class = chains::find(class_name).ok_or_else(|| AnalyzerError::UnknownClass {
        name: class_name.to_owned(),
    })?;
    let stopwords = stopwords
        .filter(|_| class.takes_stopwords)
        .map(|bytes| definition_stopwords(bytes, match_version));
    let chain = (class.chain)(match_version, stopwords);
    let filters = chain
        .steps
        .into_iter()
        .map(|step| step.instantiate(match_version))
        .collect::<Result<Vec<_>, _>>()
        .map_err(AnalyzerError::Build)?;
    Ok(LanguageAnalyzer {
        class_name: class.name,
        persian_char_filter: chain.persian_char_filter,
        tokenizer: chain.tokenizer,
        filters,
    })
}

/// `WordlistLoader.getWordSet(new InputStreamReader(blob, UTF_8),
/// matchVersion)`: malformed UTF-8 replaced, every line trimmed and kept —
/// a blank line contributes the empty word — and no comment syntax.
fn definition_stopwords(bytes: &[u8], match_version: MatchVersion) -> TermSet {
    let text = String::from_utf8_lossy(bytes);
    let mut set = TermSet::new(match_version, false);
    super::words::add_word_set(&text, None, &mut set);
    set
}

#[cfg(test)]
mod version_tests;
