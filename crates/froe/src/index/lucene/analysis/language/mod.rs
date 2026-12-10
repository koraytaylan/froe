//! The language-specific token filters of Lucene 4.7.2, and the language
//! analyzers built from them.
//!
//! `docs/analysis/lucene-language-analysis.md` is the specification. An
//! index definition's `analyzers` node may name any token filter factory
//! the image's `lucene-analyzers-common` 4.7.2 registers through SPI
//! (Oak's `NodeStateAnalyzerFactory`), or an analyzer class by name. This
//! module carries every **stemming and language-specific** one of them:
//! the Snowball stemmers, Porter, `KStem`, Hunspell, the light, minimal and
//! algorithmic stemmers, the language normalizers and lower-casers,
//! elision, the CJK width and bigram filters, and the language analyzers
//! with their default stop sets. Tokenizers, char filters and the generic
//! filters belong to the analysis chain's other half.
//!
//! # The contract
//!
//! A filter takes a whole [`TermStream`] and returns one: Lucene's pull
//! model, evaluated eagerly. What laziness would have shown is kept in
//! [`Term::stop`] — the end state the stream would report if a consumer
//! stopped pulling just after that term — because the token-count cap
//! stops pulling early and `end()` then reports wherever the source
//! happened to be (`docs/analysis/lucene-oak-analysis.md` §7).
//!
//! Terms are **UTF-16**, as Lucene's `CharTermAttribute` is: a stemmer that
//! cuts a surrogate pair in half leaves a lone surrogate for the next
//! filter to see, and only the indexer's UTF-8 conversion replaces it.
//!
//! [`build`] constructs a filter from a factory name and its arguments
//! exactly as `TokenFilterFactory.forName(name, args)` followed by
//! `inform(loader)` would, and refuses with the message Lucene's
//! `IllegalArgumentException` carries.

pub mod analyzers;
pub mod args;
pub mod resources;
pub mod version;
pub mod words;

mod english;
mod hunspell;
mod normalizers;
mod snowball;
mod stemmers;
mod thai;

/// The fixture reader the integration tests use: plain files, or entries
/// of a directory's `data.z`.
#[cfg(test)]
#[path = "../../../../../tests/lucene_language/inflate.rs"]
pub(crate) mod fixtures;

pub use args::FactoryArguments;
pub use version::MatchVersion;
pub use words::TermSet;

use std::fmt;

/// A token with the attributes Lucene's language filters read and write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    /// `CharTermAttribute`, as UTF-16 code units.
    pub term: Vec<u16>,
    /// `PositionIncrementAttribute`.
    pub position_increment: u32,
    /// `PositionLengthAttribute`.
    pub position_length: u32,
    /// `OffsetAttribute.startOffset`, in UTF-16 units of the original text.
    pub start_offset: u32,
    /// `OffsetAttribute.endOffset`.
    pub end_offset: u32,
    /// `TypeAttribute`.
    pub token_type: String,
    /// `KeywordAttribute`: a keyword is left alone by every stemmer.
    pub keyword: bool,
    /// `FlagsAttribute`, carried through untouched.
    pub flags: u32,
    /// `PayloadAttribute`, carried through untouched.
    pub payload: Option<Vec<u8>>,
    /// What the stream would report from `end()` if its consumer stopped
    /// pulling just after this term.
    pub stop: StreamEnd,
}

impl Term {
    /// A term with Lucene's attribute defaults — increment and length 1,
    /// type `word`, not a keyword — over the given text and offsets, whose
    /// stop is its own end offset.
    #[must_use]
    pub fn new(text: &str, start_offset: u32, end_offset: u32) -> Self {
        Self {
            term: text.encode_utf16().collect(),
            position_increment: 1,
            position_length: 1,
            start_offset,
            end_offset,
            token_type: String::from("word"),
            keyword: false,
            flags: 0,
            payload: None,
            stop: StreamEnd {
                position_increment: 0,
                offset: end_offset,
            },
        }
    }

    /// The term's text, with any lone surrogate replaced as Lucene's
    /// UTF-8 conversion replaces it.
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.term)
    }
}

/// What a stream's `end()` reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamEnd {
    /// The final position increment.
    pub position_increment: u32,
    /// The final offset, start and end alike.
    pub offset: u32,
}

/// An exception a Lucene filter throws from `incrementToken`, as the
/// image's JVM reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaException {
    /// The exception's class, e.g. `java.lang.NullPointerException`.
    pub class: String,
    /// `getMessage()`.
    pub message: String,
}

impl JavaException {
    /// An exception of this class with this message.
    #[must_use]
    pub fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.to_owned(),
            message: message.into(),
        }
    }
}

/// A whole token stream: its terms, and what `end()` reports once they
/// are all consumed — or, when `failure` is set, the exception the pull
/// after the last term throws instead of returning `false`.
///
/// A failing stream never reaches `end()`: `end` is then meaningless. A
/// consumer that stops before the failure (one term's `stop`) never sees
/// it. In Oak the exception aborts the document — see
/// `docs/analysis/lucene-language-analysis.md`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermStream {
    /// The terms, in order.
    pub terms: Vec<Term>,
    /// The end state after the last term.
    pub end: StreamEnd,
    /// What the pull after the last term throws, if it throws.
    pub failure: Option<JavaException>,
}

impl TermStream {
    /// Cuts the stream where a filter threw on term `at`: the terms
    /// before it stand, and the pull that reached it throws `exception`.
    pub fn fail_at(&mut self, at: usize, exception: JavaException) {
        self.terms.truncate(at);
        self.failure = Some(exception);
    }
}

/// One token filter, built once per definition and applied to every
/// stream that passes through it.
pub trait LanguageFilter: fmt::Debug + Send + Sync {
    /// Filters one stream.
    fn filter(&self, input: TermStream) -> TermStream;
}

/// Why a factory could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// No factory of this module answers to the name; the caller's other
    /// registries may.
    UnknownFactory {
        /// The name as given.
        name: String,
    },
    /// The factory refused its arguments or its resources, as Lucene does
    /// with an `IllegalArgumentException` (or, while reading a resource,
    /// an `IOException`); the message is Lucene's own where it has one.
    Configuration {
        /// Lucene's message.
        message: String,
    },
    /// A resource the factory names exists neither under the definition
    /// node nor on the class path.
    MissingResource {
        /// The resource name as the factory resolved it.
        name: String,
    },
    /// What the factory's Java code throws while it reads its resources,
    /// exactly: the Hunspell dictionary's `ParseException`s (wrapped as
    /// the factory wraps them) and the runtime exceptions it lets through.
    Java(crate::index::lucene::analysis::custom::JavaException),
    /// Java's outcome depends on the consumer JVM rather than on the
    /// arguments and resources: an affix condition past the
    /// regular-expression port's bounds, where it depends on the thread
    /// stack.
    Undecidable {
        /// What reaches the bound.
        reason: String,
    },
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFactory { name } => {
                write!(formatter, "no language token filter factory named {name:?}")
            }
            Self::Configuration { message } => formatter.write_str(message),
            Self::MissingResource { name } => write!(formatter, "resource not found: {name}"),
            Self::Java(exception) => write!(formatter, "{exception}"),
            Self::Undecidable { reason } => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for BuildError {}

/// Where a factory's named resources come from: Oak's
/// `NodeStateResourceLoader`, which looks for a child node of the factory's
/// definition node first and falls back to the class path.
///
/// The class-path half is [`resources::classpath`]; an implementation
/// usually tries the node and then that.
pub trait ResourceLoader {
    /// The bytes of a resource, or `None` when there is no such resource.
    fn open(&self, name: &str) -> Option<Vec<u8>>;
}

/// A group of factories: answers `None` for a name it does not carry.
type Group = fn(
    &str,
    FactoryArguments,
    &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>>;

/// Every group, with the names it answers to.
const GROUPS: [(Group, &[&str]); 6] = [
    (snowball::build, snowball::NAMES),
    (english::build, english::NAMES),
    (hunspell::build, hunspell::NAMES),
    (stemmers::build, stemmers::NAMES),
    (normalizers::build, normalizers::NAMES),
    (thai::build, thai::NAMES),
];

/// Builds the factory Lucene's SPI registers under `name`, from Oak's
/// arguments — which always include `luceneMatchVersion` — exactly as
/// `TokenFilterFactory.forName(name, args)` and then `inform(loader)` do.
///
/// The name is compared as `forName` compares it, lower-cased per code
/// point. Answers [`BuildError::UnknownFactory`] for any name this module
/// does not carry, so a caller can chain it with its other registries.
pub fn build(
    name: &str,
    arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let key = spi_key(name);
    for (group, names) in GROUPS {
        if names.contains(&key.as_str()) {
            if let Some(built) = group(&key, arguments, loader) {
                return built;
            }
            break;
        }
    }
    Err(BuildError::UnknownFactory {
        name: name.to_owned(),
    })
}

/// The lower-cased SPI names [`build`] answers to.
#[must_use]
pub fn factory_names() -> Vec<&'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect()
}

/// `name.toLowerCase(Locale.ROOT)` as far as it can matter: a name that
/// lower-cases to an SPI name. Per code point is enough, because the
/// special-cased mappings (`İ`, final sigma) never produce ASCII.
fn spi_key(name: &str) -> String {
    name.chars()
        .map(|character| {
            char::from_u32(super::unicode::to_lower_case(character as u32)).unwrap_or(character)
        })
        .collect()
}
