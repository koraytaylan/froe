//! Custom analyzers: what a definition's `analyzers` node configures, built
//! and run exactly as Oak 1.90.0 and Lucene 4.7.2 build and run it.
//!
//! `docs/analysis/lucene-custom-analysis.md` is the specification. Oak's
//! `NodeStateAnalyzerFactory` turns each child of `analyzers` into an
//! `Analyzer`: either a Lucene `Analyzer` class named by `class`, or a
//! `TokenizerChain` of char filters, a tokenizer and token filters looked
//! up by their SPI names, each configured by its node's properties and
//! resource child nodes. This module ports that construction (with the
//! exceptions it raises) and the components themselves.
//!
//! # Using it
//!
//! * [`AnalyzerNode`] carries the node data: properties as Oak's
//!   `NodeState` types them, children in node-state order.
//! * [`build_default_analyzer`] does what `LuceneIndexDefinition` does with
//!   the `analyzers` node: it builds **every** child (one failure fails the
//!   definition) and returns the `default` one; [`create_instance`] builds
//!   one.
//! * [`CustomAnalyzer::session`] opens the per-field reuse cache an
//!   `IndexWriter`'s analyzer has, and [`AnalyzerSession::analyze`] runs one
//!   value through it to an [`AnalyzedValue`]: every token's term, position
//!   increment and length, offsets, type, flags, keyword flag and payload,
//!   and the end state.
//!
//! What Oak layers on top — the `LimitTokenCountAnalyzer` cap, the
//! `:ancestors` routing, the spellcheck and suggest analyzers, the
//! position-increment and offset gaps — stays with the caller.

mod arguments;
mod chain;
mod char_array_set;
mod charsets;
mod definition;
mod error;
mod factory;
mod image;
mod image_files;
mod java;
pub(crate) mod jdk_character;
mod jflex;
mod osgi;
mod reader;
mod registry;
mod resources;
mod stream;
mod version;
mod word_lists;

mod analyzers;
mod char_filters;
mod filters;
mod tokenizers;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use arguments::equals_ignore_case;
pub use chain::{
    AnalysisFailure, AnalyzedToken, AnalyzedValue, AnalyzerSession, ComponentCache, CustomAnalyzer,
    StreamStage,
};
pub use definition::{AnalyzerNode, PropertyValue, build_default_analyzer, create_instance};
pub use error::{AnalysisError, JavaException};
pub use version::Version;

/// The rule of an [`AnalysisError::Unsupported`]: an analyzer whose answer
/// in the image depends on the consumer JVM or deployment rather than on
/// the definition and the content — a buffer allocated by the JVM's heap,
/// a file looked up on the deployment's file system, a regular expression
/// or affix condition past the depth Java's thread stack reaches, a class
/// whose failing static initialiser answers by the JVM's history
/// (`docs/analysis/lucene-custom-analysis.md` §5). The refusal names which.
pub const ANALYSIS_UNDECIDABLE: &str = "R-analysis-undecidable";

/// The rule of a hyphenation grammar whose XML reaches what the deployment
/// decides (`docs/analysis/lucene-custom-analysis.md` §5): its file system
/// and network, the framework's state (the bundle URL's random UUID, a
/// recycled thread-local buffer), and the classes and files of the
/// archives it ships (JDK `jmods` and `lib`, Felix bundles). The refusal
/// names which.
pub const HYPHENATION_XML: &str = "R-hyphenation-xml";

/// How a hyphenation grammar's refusal begins
/// (`filters::compound::hyphenation`).
pub(crate) const HYPHENATION_GRAMMAR_PREFIX: &str = "hyphenation grammar ";

/// The rule an [`AnalysisError::Unsupported`] is refused under.
#[must_use]
pub fn unsupported_rule(reason: &str) -> &'static str {
    if reason.starts_with(HYPHENATION_GRAMMAR_PREFIX) {
        HYPHENATION_XML
    } else {
        ANALYSIS_UNDECIDABLE
    }
}

/// The crate's one Thai word iterator, shared with `language::thai`.
pub(crate) use filters::ThaiWordBreaker;
pub(crate) use filters::syntax_message as pattern_syntax_message;
pub(crate) use java::parse_int as java_parse_int;
/// The bundle's class-path files, shared with `language::resources`.
pub(crate) use resources::classpath_resource;

/// `AbstractAnalysisFactory`'s constructor taking `luceneMatchVersion` out of
/// the arguments; Oak always supplies it.
fn version_argument(
    arguments: &mut arguments::Arguments,
    class_name: &str,
) -> Result<Version, JavaException> {
    match arguments.get(definition::LUCENE_MATCH_VERSION) {
        Some(text) => Version::parse_leniently(&text),
        None => Err(JavaException::illegal_argument(format!(
            "Configuration Error: Factory '{class_name}' needs a 'luceneMatchVersion' parameter"
        ))),
    }
}
