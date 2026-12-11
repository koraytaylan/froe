//! Oak's analysis chain: what a string becomes on its way to terms.
//!
//! `docs/analysis/lucene-oak-analysis.md`, from the `lucene-core` Oak
//! vendors, the published `lucene-analyzers-common` artifact pinned there,
//! and Oak's own `OakAnalyzer`, `LuceneIndexDefinition.createAnalyzer` and
//! `IndexWriterUtils.getIndexWriterConfig`.
//!
//! # What a caller gets
//!
//! [`Analyzer::tokens`] returns the tokens **and the end state** — the
//! position increment and offset Lucene reads from a stream once its
//! tokens are consumed. Plan 0009's writer needs both: a field of several
//! values composes them by adding each value's end state and then the
//! gaps.
//!
//! # The five chains
//!
//! One per [`Chain`], and [`Analyzer::chain_of`] routes a field to one
//! exactly as Oak's two wrappers do: the definition's own
//! `PerFieldAnalyzerWrapper` sends `:ancestors` to the path-hierarchy
//! chain, and the writer configuration's second wrapper replaces the
//! analyzer whole for `:spellcheck` and `:suggest` — which is why those
//! two are never reached by the definition's token-count cap.

pub(crate) mod unicode;

mod lower_case;
mod path_hierarchy;
mod shingle;
mod similarity;
mod standard_tokenizer;
mod suggest_tokenizer;
mod token_limit;
mod word_delimiter;

#[cfg(test)]
mod utf16_tests;

pub mod custom;
pub mod language;
pub mod numeric;

/// One token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// The term's text, as UTF-8: Java's string with every unpaired
    /// surrogate become U+FFFD — which is exactly what Lucene's
    /// `UnicodeUtil.UTF16toUTF8` writes for one, so its bytes are the
    /// term's bytes in the index.
    pub term: String,
    /// The term's exact UTF-16 code units, unpaired surrogates included:
    /// Java's `CharTermAttribute.toString()`, which is what a comparison
    /// of term *text* (rather than term bytes) compares.
    pub term_utf16: Vec<u16>,
    /// How far the position advances before this token: Java's `int`,
    /// which only a custom analyzer can make anything but zero or one.
    pub position_increment: i32,
    /// Where it starts, in **UTF-16 code units** — Lucene's offsets are
    /// char offsets, so an astral character counts two.
    pub start_offset: i32,
    /// Where it ends, in UTF-16 code units.
    pub end_offset: i32,
    /// The type attribute, such as `<ALPHANUM>` or `shingle`.
    pub token_type: String,
    /// The payload a custom analyzer's filter set, `None` for Java's
    /// `null`; Oak's own analyzers set none.
    pub payload: Option<Vec<u8>>,
}

/// A token of Oak's own analyzers, whose increments and offsets are never
/// negative: what their stages exchange before it becomes a [`Token`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BuiltToken {
    /// The term's exact UTF-16 code units, as Java's term buffer holds
    /// them.
    pub term: Vec<u16>,
    /// How far the position advances before this token.
    pub position_increment: u32,
    /// Where it starts, in UTF-16 code units.
    pub start_offset: u32,
    /// Where it ends, in UTF-16 code units.
    pub end_offset: u32,
    /// The type attribute.
    pub token_type: String,
}

impl From<BuiltToken> for Token {
    fn from(token: BuiltToken) -> Self {
        Self {
            term: String::from_utf16_lossy(&token.term),
            term_utf16: token.term,
            position_increment: token.position_increment as i32,
            start_offset: token.start_offset as i32,
            end_offset: token.end_offset as i32,
            token_type: token.token_type,
            payload: None,
        }
    }
}

/// What a stream reports once its tokens are consumed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EndState {
    /// The position increment `end()` reports.
    pub position_increment: u32,
    /// The offset it reports, both start and end.
    pub offset: u32,
}

/// A token as the stages exchange it: the token, and the end state the
/// **source** would report if the pipeline stopped just after it.
///
/// The second half exists for the token-count cap alone. The cap is built
/// with `consumeAllTokens` false, so on reaching its limit it stops
/// pulling without draining what is below it, and `end()` then reports
/// where the tokenizer happened to be — the end of the last token it
/// scanned, not the end of the value. §7 of the specification.
pub(crate) struct StagedToken {
    /// The token itself.
    pub token: BuiltToken,
    /// Where the source would stop.
    pub stop: EndState,
}

/// A stream between two stages.
#[derive(Default)]
pub(crate) struct Staged {
    /// The tokens, in order.
    pub tokens: Vec<StagedToken>,
    /// What the source reports once they are all consumed.
    pub end: EndState,
}

impl From<Staged> for TokenStreamResult {
    fn from(staged: Staged) -> Self {
        Self {
            tokens: staged
                .tokens
                .into_iter()
                .map(|staged| staged.token.into())
                .collect(),
            final_position_increment: staged.end.position_increment as i32,
            final_offset: staged.end.offset as i32,
            failure: None,
            failure_stage: custom::StreamStage::default(),
        }
    }
}

/// A whole token stream, tokens and end state together.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TokenStreamResult {
    /// The tokens, in order.
    pub tokens: Vec<Token>,
    /// What the stream's `end()` reports as a position increment.
    pub final_position_increment: i32,
    /// What it reports as an offset.
    pub final_offset: i32,
    /// What a custom analyzer's stream threw after [`Self::tokens`], which
    /// stops the document's inversion there
    /// ([`crate::index::lucene::writer::Inversion::Deleted`]).
    pub failure: Option<custom::AnalysisError>,
    /// The call [`Self::failure`] came out of; meaningless without one.
    pub failure_stage: custom::StreamStage,
}

/// Why a query-side consumer of a stream — `QueryBuilder.createFieldQuery`
/// or the flexible parser's `AnalyzerQueryNodeProcessor` — does not get its
/// tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QueryAnalysisFailure {
    /// An `IOException` out of `analyzer.tokenStream` or `reset()`, which
    /// the consumer's outer `catch (IOException e)` rethrows wrapped in a
    /// `RuntimeException` of its own making.
    Checked(custom::JavaException),
    /// Any other exception or error, which propagates unchanged.
    Thrown(custom::JavaException),
    /// What froe refuses to decide ([`custom::AnalysisError::Unsupported`]).
    Refused(custom::AnalysisError),
}

impl QueryAnalysisFailure {
    /// What `QueryBuilder.createFieldQuery` throws: `new
    /// RuntimeException("Error analyzing query text", e)` for a checked
    /// one, anything else as it is; or the refusal.
    ///
    /// # Errors
    ///
    /// The refusal, which no exception stands for.
    pub(crate) fn query_builder_exception(
        self,
    ) -> Result<custom::JavaException, custom::AnalysisError> {
        match self {
            Self::Checked(cause) => {
                Ok(custom::JavaException::runtime("Error analyzing query text").caused_by(cause))
            }
            Self::Thrown(exception) => Ok(exception),
            Self::Refused(refusal) => Err(refusal),
        }
    }

    /// What `AnalyzerQueryNodeProcessor.postProcessNode` throws: `new
    /// RuntimeException(e)`, whose message is `e.toString()`, for a checked
    /// one, anything else as it is; or the refusal.
    ///
    /// # Errors
    ///
    /// The refusal, which no exception stands for.
    pub(crate) fn flexible_parser_exception(
        self,
    ) -> Result<custom::JavaException, custom::AnalysisError> {
        match self {
            Self::Checked(cause) => Ok(custom::JavaException::with_units(
                "java.lang.RuntimeException",
                &cause.link_units(),
            )
            .caused_by(cause)),
            Self::Thrown(exception) => Ok(exception),
            Self::Refused(refusal) => Err(refusal),
        }
    }
}

impl TokenStreamResult {
    /// The tokens `QueryBuilder.createFieldQuery` and
    /// `AnalyzerQueryNodeProcessor.postProcessNode` count, from their shared
    /// shape (Lucene 4.7.2): `tokenStream` and `reset()` inside an outer
    /// `try` whose `catch (IOException e)` rethrows; the whole stream pulled
    /// into a `CachingTokenFilter` by the first `incrementToken()`, inside
    /// an inner `try` whose `catch (IOException e)` ignores it; and
    /// `IOUtils.closeWhileHandlingException(source)` in the `finally`.
    ///
    /// So an `IOException` from `incrementToken()` or `end()` (the filter's
    /// fill calls `end()`) leaves **no** token counted, whatever came before
    /// it — the filter's cache keeps them, but the count is zero; anything
    /// unchecked propagates; and whatever `close()` throws is swallowed,
    /// leaving the tokens as they were.
    ///
    /// # Errors
    ///
    /// [`QueryAnalysisFailure`]: what the consumer does instead.
    pub(crate) fn query_tokens(&self) -> Result<&[Token], QueryAnalysisFailure> {
        use custom::{AnalysisError, StreamStage};
        let Some(failure) = &self.failure else {
            return Ok(&self.tokens);
        };
        match (failure, self.failure_stage) {
            (_, StreamStage::Close) => Ok(&self.tokens),
            (AnalysisError::Java(exception), stage) if exception.is_io_exception() => match stage {
                StreamStage::Open | StreamStage::Reset => {
                    Err(QueryAnalysisFailure::Checked(exception.clone()))
                }
                _ => Ok(&[]),
            },
            (AnalysisError::Java(exception), _) => {
                Err(QueryAnalysisFailure::Thrown(exception.clone()))
            }
            (refusal, _) => Err(QueryAnalysisFailure::Refused(refusal.clone())),
        }
    }
}

/// The fields the writer configuration gives an analyzer of their own,
/// and the one the definition routes when path restrictions are on.
/// `plugins/index/lucene/FieldNames.java`.
pub mod field_names {
    /// `FieldNames.ANCESTORS`.
    pub const ANCESTORS: &str = ":ancestors";
    /// `FieldNames.SPELLCHECK`.
    pub const SPELLCHECK: &str = ":spellcheck";
    /// `FieldNames.SUGGEST`.
    pub const SUGGEST: &str = ":suggest";
}

/// Which chain a field goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chain {
    /// Oak's own analyzer: the standard tokenizer, the lower-case filter
    /// and the word delimiter filter.
    Default,
    /// The same with `analyzers/@indexOriginalTerm`, which adds the
    /// undelimited original beside the generated parts.
    OriginalTerm,
    /// The path-hierarchy chain `:ancestors` takes when
    /// `evaluatePathRestrictions` is on.
    Ancestors,
    /// What the writer configuration installs for `:spellcheck`: Oak's own
    /// analyzer under a shingle filter at a maximum size of 3.
    Spellcheck,
    /// What it installs for `:suggest`: a tokenizer that splits on
    /// newlines and nothing else.
    Suggest,
    /// The definition's own `analyzers/default`, built from its node
    /// (`NodeStateAnalyzerFactory`).
    Custom,
    /// What it installs for the `sim:<name>` field of every
    /// `useInSimilarity` property of the definition's rules: Oak's
    /// `LSHAnalyzer`.
    Similarity,
}

/// `ShingleAnalyzerWrapper(ANALYZER, 3)`, the size the writer configures.
const MAXIMUM_SHINGLE_SIZE: usize = 3;

/// `IndexDefinition.DEFAULT_MAX_FIELD_LENGTH`.
pub const DEFAULT_MAXIMUM_FIELD_LENGTH: usize = 10_000;

/// What a definition contributes to the analyzer it builds.
///
/// `LuceneIndexDefinition.createAnalyzer` and
/// `IndexWriterUtils.getIndexWriterConfig` between them read exactly these
/// four things off the definition; everything else about the chain is
/// fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnalyzerSettings {
    /// `maxFieldLength`. `None` is Oak's negative value, which means no
    /// cap at all rather than a cap of zero.
    pub maximum_field_length: Option<usize>,
    /// `analyzers/@indexOriginalTerm`.
    pub index_original_term: bool,
    /// `evaluatePathRestrictions`, without which `:ancestors` goes
    /// through the default analyzer like any other field.
    pub evaluate_path_restrictions: bool,
    /// `suggestAnalyzed`, which leaves `:suggest` to the definition's own
    /// analyzer instead of the suggest helper's.
    pub suggest_analyzed: bool,
}

impl Default for AnalyzerSettings {
    fn default() -> Self {
        Self {
            maximum_field_length: Some(DEFAULT_MAXIMUM_FIELD_LENGTH),
            index_original_term: false,
            evaluate_path_restrictions: false,
            suggest_analyzed: false,
        }
    }
}

/// The analyzer one definition builds, with the writer configuration's
/// per-field entries over it.
///
/// Two wrappers, in Oak's own order: the definition's
/// `PerFieldAnalyzerWrapper` routes `:ancestors`, and the whole of it goes
/// under the token-count cap; then the writer's second wrapper replaces
/// the analyzer *whole* for `:spellcheck` and `:suggest`, which is why
/// those two are never capped.
#[derive(Clone, Debug)]
pub struct Analyzer {
    settings: AnalyzerSettings,
    similarity_fields: Vec<String>,
    /// The definition's `analyzers/default`, with the per-field components
    /// the writer's analyzer keeps for it.
    custom: Option<std::rc::Rc<CustomDefault>>,
}

/// A custom default analyzer and its component cache.
#[derive(Debug)]
struct CustomDefault {
    analyzer: custom::CustomAnalyzer,
    cache: std::cell::RefCell<custom::ComponentCache>,
}

impl Analyzer {
    /// The analyzer of a definition with these settings.
    #[must_use]
    pub fn new(settings: AnalyzerSettings) -> Self {
        Self {
            settings,
            similarity_fields: Vec::new(),
            custom: None,
        }
    }

    /// The same analyzer with the definition's `analyzers/default` in place
    /// of Oak's own (`LuceneIndexDefinition.createAnalyzer`).
    #[must_use]
    pub fn with_custom_default(mut self, analyzer: custom::CustomAnalyzer) -> Self {
        self.custom = Some(std::rc::Rc::new(CustomDefault {
            analyzer,
            cache: std::cell::RefCell::new(custom::ComponentCache::default()),
        }));
        self
    }

    /// The same analyzer, with `LSHAnalyzer` installed for these fields —
    /// `IndexWriterUtils.getIndexWriterConfig` puts one under
    /// `FieldNames.createSimilarityFieldName(pd.name)` for every
    /// `useInSimilarity` property of every defined rule.
    #[must_use]
    pub fn with_similarity_fields(mut self, fields: Vec<String>) -> Self {
        self.similarity_fields = fields;
        self
    }

    /// Which chain a field takes.
    #[must_use]
    pub fn chain_of(&self, field_name: &str) -> Chain {
        if self.similarity_fields.iter().any(|name| name == field_name) {
            return Chain::Similarity;
        }
        if equal(field_name, field_names::SPELLCHECK) {
            return Chain::Spellcheck;
        }
        if equal(field_name, field_names::SUGGEST) && !self.settings.suggest_analyzed {
            return Chain::Suggest;
        }
        if equal(field_name, field_names::ANCESTORS) && self.settings.evaluate_path_restrictions {
            return Chain::Ancestors;
        }
        if self.custom.is_some() {
            Chain::Custom
        } else if self.settings.index_original_term {
            Chain::OriginalTerm
        } else {
            Chain::Default
        }
    }

    /// Whether the cap reaches a field. The writer's per-field entries
    /// bypass it; every other field keeps the definition's analyzer.
    const fn limit_of(&self, chain: Chain) -> Option<usize> {
        match chain {
            Chain::Spellcheck | Chain::Suggest | Chain::Similarity => None,
            _ => self.settings.maximum_field_length,
        }
    }

    /// Analyzes one value of one field.
    ///
    /// **One value**, not one field: Lucene's inverter opens one token
    /// stream per field instance and Oak adds one field per property
    /// value, so a cap of 10,000 over three values admits 30,000 tokens.
    #[must_use]
    pub fn tokens(&self, field_name: &str, text: &str) -> TokenStreamResult {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.tokens_units(field_name, &units)
    }

    /// [`Self::tokens`] over a Java string's UTF-16 units, which may hold a
    /// lone surrogate.
    ///
    /// A custom analyzer that throws yields the tokens before the failure,
    /// and the failure in [`TokenStreamResult::failure`].
    #[must_use]
    pub fn tokens_units(&self, field_name: &str, units: &[u16]) -> TokenStreamResult {
        let chain = self.chain_of(field_name);
        if chain == Chain::Custom {
            return self.custom_tokens(field_name, units);
        }
        let units = units.to_vec();
        let produced = match chain {
            Chain::Default | Chain::OriginalTerm => word_delimiter::filter(
                lower_case::filter(standard_tokenizer::tokenize(&units)),
                chain == Chain::OriginalTerm,
            ),
            Chain::Ancestors => path_hierarchy::tokenize(&units),
            Chain::Spellcheck => shingle::filter(
                word_delimiter::filter(
                    lower_case::filter(standard_tokenizer::tokenize(&units)),
                    false,
                ),
                MAXIMUM_SHINGLE_SIZE,
            ),
            Chain::Suggest => suggest_tokenizer::tokenize(&units),
            Chain::Similarity => similarity::analyze(&units),
            Chain::Custom => unreachable!("answered above"),
        };
        let capped = match self.limit_of(chain) {
            Some(limit) => token_limit::filter(produced, limit),
            None => produced,
        };
        capped.into()
    }
}

impl Analyzer {
    /// The custom default analyzer over one value, under the cap: Java's
    /// attribute values as they are — the inverter checks them — each
    /// token's payload, and what the stream threw after its tokens.
    fn custom_tokens(&self, field_name: &str, units: &[u16]) -> TokenStreamResult {
        let Some(custom) = &self.custom else {
            return TokenStreamResult::default();
        };
        let limit = self.limit_of(Chain::Custom);
        let outcome = custom.analyzer.analyze_capped(
            &mut custom.cache.borrow_mut(),
            field_name,
            units.to_vec(),
            limit,
        );
        let (tokens, end, failure, failure_stage) = match outcome {
            Ok(value) => {
                let end = (value.final_position_increment, value.final_offset);
                (value.tokens, end, None, custom::StreamStage::default())
            }
            Err(failure) => (failure.tokens, (0, 0), Some(failure.error), failure.stage),
        };
        TokenStreamResult {
            tokens: tokens
                .into_iter()
                .map(|token| Token {
                    term: String::from_utf16_lossy(&token.term),
                    term_utf16: token.term,
                    position_increment: token.position_increment,
                    start_offset: token.start_offset,
                    end_offset: token.end_offset,
                    token_type: token.token_type,
                    payload: token.payload,
                })
                .collect(),
            final_position_increment: end.0,
            final_offset: end.1,
            failure,
            failure_stage,
        }
    }
}

/// Two field names, compared in a `const` context.
const fn equal(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut at = 0;
    while at < left.len() {
        if left[at] != right[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// Decodes the code point at `at` in a UTF-16 sequence, with its length in
/// code units.
pub(crate) fn code_point_at(units: &[u16], at: usize) -> (u32, usize) {
    let first = units[at];
    if (0xd800..0xdc00).contains(&first) && at + 1 < units.len() {
        let second = units[at + 1];
        if (0xdc00..0xe000).contains(&second) {
            let point =
                0x1_0000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00);
            return (point, 2);
        }
    }
    (u32::from(first), 1)
}
