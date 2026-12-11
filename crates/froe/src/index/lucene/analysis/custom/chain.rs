//! A built custom analyzer, and the per-field reuse Oak's indexing gives it.
//!
//! Oak never runs the definition's analyzer bare: `IndexWriterUtils` puts
//! it under a `PerFieldAnalyzerWrapper`, whose `PER_FIELD_REUSE_STRATEGY`
//! keeps one set of components per field name for as long as that writer's
//! analyzer lives (per thread). The components — tokenizer and filters —
//! keep whatever state their `reset()` does not clear from one value to the
//! next; the char filters are new for every value, because
//! `Analyzer.tokenStream` calls `initReader` each time.
//! [`AnalyzerSession`] is that cache: one per writer.

use std::collections::HashMap;

use super::error::{AnalysisError, AnalysisResult};
use super::factory::{CharFilterFactory, TokenFilterFactory, TokenizerFactory};
use super::reader::{CharStream, StringReader};
use super::stream::{Attributes, TokenStream};

/// What an analyzer is made of.
pub(crate) trait AnalyzerComponents {
    /// `Analyzer.initReader`: the char filters over a value's reader.
    fn init_reader(&self, reader: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>>;

    /// `Analyzer.createComponents`: the tokenizer under its filters, without
    /// a reader yet.
    fn create_components(&self) -> AnalysisResult<Box<dyn TokenStream>>;
}

/// Oak's `TokenizerChain`.
pub(crate) struct TokenizerChain {
    /// The char filter factories, applied in order.
    pub(crate) char_filters: Vec<Box<dyn CharFilterFactory>>,
    /// The tokenizer factory.
    pub(crate) tokenizer: Box<dyn TokenizerFactory>,
    /// The token filter factories, applied in order.
    pub(crate) filters: Vec<Box<dyn TokenFilterFactory>>,
}

impl AnalyzerComponents for TokenizerChain {
    fn init_reader(&self, reader: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        let mut reader = reader;
        for factory in &self.char_filters {
            reader = factory.create(reader)?;
        }
        Ok(reader)
    }

    fn create_components(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let mut stream = self.tokenizer.create()?;
        for factory in &self.filters {
            stream = factory.create(stream)?;
        }
        Ok(stream)
    }
}

/// Which of `createInstance`'s two forms built the analyzer.
pub(crate) enum AnalyzerKind {
    /// Factories by name.
    Chain(TokenizerChain),
    /// An `Analyzer` class instantiated by name.
    Class(Box<dyn AnalyzerComponents>),
}

/// One analyzer of a definition's `analyzers` node, as
/// `NodeStateAnalyzerFactory.createInstance` built it.
pub struct CustomAnalyzer {
    pub(crate) kind: AnalyzerKind,
}

impl CustomAnalyzer {
    fn components(&self) -> &dyn AnalyzerComponents {
        match &self.kind {
            AnalyzerKind::Chain(chain) => chain,
            AnalyzerKind::Class(components) => components.as_ref(),
        }
    }

    /// A fresh reuse cache, which is what a new `IndexWriter` starts with.
    #[must_use]
    pub fn session(&self) -> AnalyzerSession<'_> {
        AnalyzerSession {
            analyzer: self,
            components: HashMap::new(),
        }
    }
}

impl std::fmt::Debug for CustomAnalyzer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CustomAnalyzer")
    }
}

/// One token, with every attribute Lucene's consumer can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalyzedToken {
    /// The term, in UTF-16 code units — possibly with an unpaired
    /// surrogate, which Lucene indexes as U+FFFD.
    pub term: Vec<u16>,
    /// The position increment.
    pub position_increment: i32,
    /// The position length.
    pub position_length: i32,
    /// The start offset, in UTF-16 units of the original value.
    pub start_offset: i32,
    /// The end offset.
    pub end_offset: i32,
    /// The type attribute.
    pub token_type: String,
    /// The flags attribute.
    pub flags: i32,
    /// The keyword attribute.
    pub keyword: bool,
    /// The payload, `None` for Java's `null`.
    pub payload: Option<Vec<u8>>,
}

impl AnalyzedToken {
    /// The term as Lucene indexes it: an unpaired surrogate becomes U+FFFD.
    #[must_use]
    pub fn term_text(&self) -> String {
        String::from_utf16_lossy(&self.term)
    }
}

/// A value's whole token stream: its tokens and what `end()` left.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AnalyzedValue {
    /// The tokens, in order.
    pub tokens: Vec<AnalyzedToken>,
    /// `startOffset()` after `end()`.
    pub final_start_offset: i32,
    /// `endOffset()` after `end()` — the final offset the indexer adds.
    pub final_offset: i32,
    /// `getPositionIncrement()` after `end()`.
    pub final_position_increment: i32,
}

/// The call of the consuming workflow a failure came out of. Lucene's
/// query-side consumers answer a failure by where it happened: an
/// `IOException` from `tokenStream` or `reset()` is rethrown wrapped, one
/// from `incrementToken()` or `end()` leaves `QueryBuilder` and
/// `AnalyzerQueryNodeProcessor` without a token, and `close()` goes through
/// `IOUtils.closeWhileHandlingException`, which swallows anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StreamStage {
    /// `Analyzer.tokenStream`: `initReader`, `createComponents` or
    /// `TokenStreamComponents.setReader`.
    Open,
    /// `TokenStream.reset()`.
    Reset,
    /// `TokenStream.incrementToken()`.
    #[default]
    IncrementToken,
    /// `TokenStream.end()`.
    End,
    /// `TokenStream.close()`, after the stream ended without a failure.
    Close,
}

/// The tokens produced before a failure, the failure, and where it came
/// from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisFailure {
    /// What the stream produced before it threw.
    pub tokens: Vec<AnalyzedToken>,
    /// What it threw.
    pub error: AnalysisError,
    /// The call that threw it. A failure of `close()` after an earlier one
    /// is not reported: the earlier one is what reaches the consumer.
    pub stage: StreamStage,
}

/// An analyzer with its per-field components, as one `IndexWriter` holds it.
pub struct AnalyzerSession<'analyzer> {
    analyzer: &'analyzer CustomAnalyzer,
    components: HashMap<String, (Box<dyn TokenStream>, Attributes)>,
}

impl AnalyzerSession<'_> {
    /// `analyzer.tokenStream(field, text)` consumed as the indexer consumes
    /// it: `reset()`, every `incrementToken()`, `end()`, and `close()`
    /// whatever happens.
    pub fn analyze(&mut self, field: &str, text: &str) -> Result<AnalyzedValue, AnalysisFailure> {
        self.analyze_units(field, text.encode_utf16().collect())
    }

    /// [`Self::analyze`] over a Java string's UTF-16 units, which may hold
    /// an unpaired surrogate (text an extractor produced, for one).
    ///
    /// # Panics
    ///
    /// Never: the field's components are inserted before they are taken.
    pub fn analyze_units(
        &mut self,
        field: &str,
        text: Vec<u16>,
    ) -> Result<AnalyzedValue, AnalysisFailure> {
        let reader: Box<dyn CharStream> = Box::new(StringReader::new(text));
        let components = self.analyzer.components();
        let reader = components.init_reader(reader).map_err(opened)?;
        if !self.components.contains_key(field) {
            let created = components.create_components().map_err(opened)?;
            self.components
                .insert(field.to_owned(), (created, Attributes::default()));
        }
        let (stream, attributes) = self
            .components
            .get_mut(field)
            .expect("the field's components were inserted above");
        stream.set_reader(reader).map_err(opened)?;
        let mut tokens = Vec::new();
        let outcome = consume(stream.as_mut(), attributes, &mut tokens);
        let closed = stream.close();
        finish(tokens, outcome, closed)
    }
}

/// A failure of `Analyzer.tokenStream`, before any token.
fn opened(error: AnalysisError) -> AnalysisFailure {
    AnalysisFailure {
        tokens: Vec::new(),
        error,
        stage: StreamStage::Open,
    }
}

/// The value, or the first failure of the consuming loop and `close()`.
fn finish(
    tokens: Vec<AnalyzedToken>,
    outcome: Result<AnalyzedValue, (StreamStage, AnalysisError)>,
    closed: AnalysisResult<()>,
) -> Result<AnalyzedValue, AnalysisFailure> {
    match (outcome, closed) {
        (Ok(value), Ok(())) => Ok(AnalyzedValue { tokens, ..value }),
        (Err((stage, error)), _) => Err(AnalysisFailure {
            tokens,
            error,
            stage,
        }),
        (Ok(_), Err(error)) => Err(AnalysisFailure {
            tokens,
            error,
            stage: StreamStage::Close,
        }),
    }
}

/// The consuming loop, up to and including `end()`; a failure says which
/// call threw it.
fn consume(
    stream: &mut dyn TokenStream,
    attributes: &mut Attributes,
    tokens: &mut Vec<AnalyzedToken>,
) -> Result<AnalyzedValue, (StreamStage, AnalysisError)> {
    consume_at_most(stream, attributes, tokens, None)
}

/// [`consume`] under `LimitTokenCountFilter(input, limit, false)`: once
/// `limit` tokens came through it stops pulling, and `end()` reports where
/// the stream below happened to stop.
fn consume_at_most(
    stream: &mut dyn TokenStream,
    attributes: &mut Attributes,
    tokens: &mut Vec<AnalyzedToken>,
    limit: Option<usize>,
) -> Result<AnalyzedValue, (StreamStage, AnalysisError)> {
    let at = |stage| move |error| (stage, error);
    stream.reset().map_err(at(StreamStage::Reset))?;
    while limit.is_none_or(|limit| tokens.len() < limit)
        && stream
            .increment_token(attributes)
            .map_err(at(StreamStage::IncrementToken))?
    {
        tokens.push(AnalyzedToken {
            term: attributes.term.to_vec(),
            position_increment: attributes.position_increment,
            position_length: attributes.position_length,
            start_offset: attributes.start_offset,
            end_offset: attributes.end_offset,
            token_type: attributes.token_type.clone(),
            flags: attributes.flags,
            keyword: attributes.keyword,
            payload: attributes.payload.clone(),
        });
    }
    stream.end(attributes).map_err(at(StreamStage::End))?;
    Ok(AnalyzedValue {
        tokens: Vec::new(),
        final_start_offset: attributes.start_offset,
        final_offset: attributes.end_offset,
        final_position_increment: attributes.position_increment,
    })
}

/// The per-field components one `IndexWriter`'s analyzer keeps, owned
/// apart from the analyzer so a long-lived writer can hold both.
#[derive(Default)]
pub struct ComponentCache {
    components: HashMap<String, (Box<dyn TokenStream>, Attributes)>,
}

impl std::fmt::Debug for ComponentCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComponentCache")
            .field("fields", &self.components.len())
            .finish()
    }
}

impl CustomAnalyzer {
    /// One value of `field` through the analyzer under Oak's
    /// `LimitTokenCountAnalyzer` (`limit`, `None` for none), reusing the
    /// field's components from `cache` as `PER_FIELD_REUSE_STRATEGY` does.
    ///
    /// # Errors
    ///
    /// [`AnalysisFailure`]: what the stream threw, with the tokens before.
    ///
    /// # Panics
    ///
    /// Never: the field's components are inserted before they are taken.
    pub fn analyze_capped(
        &self,
        cache: &mut ComponentCache,
        field: &str,
        text: Vec<u16>,
        limit: Option<usize>,
    ) -> Result<AnalyzedValue, AnalysisFailure> {
        let reader: Box<dyn CharStream> = Box::new(StringReader::new(text));
        let components = self.components();
        let reader = components.init_reader(reader).map_err(opened)?;
        if !cache.components.contains_key(field) {
            let created = components.create_components().map_err(opened)?;
            cache
                .components
                .insert(field.to_owned(), (created, Attributes::default()));
        }
        let (stream, attributes) = cache
            .components
            .get_mut(field)
            .expect("the field's components were inserted above");
        stream.set_reader(reader).map_err(opened)?;
        let mut tokens = Vec::new();
        let outcome = consume_at_most(stream.as_mut(), attributes, &mut tokens, limit);
        let closed = stream.close();
        finish(tokens, outcome, closed)
    }
}
