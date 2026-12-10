//! `SynonymMap`, its `Builder`, and the analysis `SynonymMap.Parser` runs
//! every rule's words through.
//!
//! Lucene compiles the rules into an FST over the input's code points,
//! words joined by `WORD_SEPARATOR` (U+0000), whose output names the
//! outputs (by their ordinal in a `BytesRefHash` of UTF-8 strings) and
//! whether to keep the original. The filter only ever walks it arc by
//! arc, so a trie over the same labels with the same outputs behaves
//! identically.

use std::collections::{BTreeMap, HashMap};

use super::super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::super::factory::TokenizerFactory;
use super::super::super::jdk_character::{
    char_count, code_point_at, is_high_surrogate, is_low_surrogate,
};
use super::super::super::reader::StringReader;
use super::super::super::stream::{Attributes, TokenStream};
use super::super::super::tokenizers::{CharKind, CharTokenizer};
use super::super::super::version::Version;
use super::super::core::LowerCaseFilter;

/// `SynonymMap.WORD_SEPARATOR`.
pub(crate) const WORD_SEPARATOR: u16 = 0;

/// What one input sequence maps to.
#[derive(Clone, Debug, Default)]
pub(crate) struct MapOutput {
    /// Whether the original tokens stay (`includeOrig`).
    pub(crate) keep_orig: bool,
    /// The outputs' ordinals into [`SynonymMap::words`], in the order the
    /// rules added them.
    pub(crate) ordinals: Vec<usize>,
}

/// One trie state: the FST's arcs out of it, and its final output.
#[derive(Debug, Default)]
struct Node {
    children: BTreeMap<u32, usize>,
    output: Option<MapOutput>,
}

/// A built `SynonymMap` with a non-`null` FST.
#[derive(Debug)]
pub(crate) struct SynonymMap {
    nodes: Vec<Node>,
    /// The output strings by ordinal, words joined by U+0000.
    pub(crate) words: Vec<Vec<u16>>,
    /// `maxHorizontalContext`: the most words on either side of a rule.
    pub(crate) max_horizontal_context: usize,
}

impl SynonymMap {
    /// The start state, `getFirstArc`.
    pub(crate) const ROOT: usize = 0;

    /// `findTargetArc(label, …)`: the state after `label`, if there is one.
    pub(crate) fn step(&self, state: usize, label: u32) -> Option<usize> {
        self.nodes[state].children.get(&label).copied()
    }

    /// The output of a final state.
    pub(crate) fn output(&self, state: usize) -> Option<&MapOutput> {
        self.nodes[state].output.as_ref()
    }
}

/// `SynonymMap.Builder`.
pub(crate) struct SynonymMapBuilder {
    dedup: bool,
    working_set: HashMap<Vec<u16>, MapOutput>,
    words: Vec<Vec<u16>>,
    word_ordinals: HashMap<Vec<u16>, usize>,
    max_horizontal_context: usize,
}

impl SynonymMapBuilder {
    /// The Java constructor.
    pub(crate) fn new(dedup: bool) -> Self {
        Self {
            dedup,
            working_set: HashMap::new(),
            words: Vec::new(),
            word_ordinals: HashMap::new(),
            max_horizontal_context: 0,
        }
    }

    /// `add(input, output, includeOrig)`.
    pub(crate) fn add(
        &mut self,
        input: &[u16],
        output: &[u16],
        include_orig: bool,
    ) -> Result<(), JavaException> {
        if input.is_empty() {
            return Err(JavaException::illegal_argument(
                "input.length must be > 0 (got 0)",
            ));
        }
        if output.is_empty() {
            return Err(JavaException::illegal_argument(
                "output.length must be > 0 (got 0)",
            ));
        }
        // The output is stored as UTF-8, where an unpaired surrogate
        // becomes U+FFFD, and read back from there.
        let stored = through_utf8(output);
        let next = self.words.len();
        let ordinal = *self.word_ordinals.entry(stored.clone()).or_insert(next);
        if ordinal == next {
            self.words.push(stored);
        }
        let entry = self.working_set.entry(input.to_vec()).or_default();
        entry.ordinals.push(ordinal);
        entry.keep_orig |= include_orig;
        self.max_horizontal_context = self
            .max_horizontal_context
            .max(count_words(input))
            .max(count_words(output));
        Ok(())
    }

    /// `build()`: `None` for the `null` FST an empty builder finishes with.
    pub(crate) fn build(self) -> Option<SynonymMap> {
        if self.working_set.is_empty() {
            return None;
        }
        let mut nodes = vec![Node::default()];
        for (input, mut output) in self.working_set {
            if self.dedup {
                let mut seen = Vec::with_capacity(output.ordinals.len());
                output.ordinals.retain(|ordinal| {
                    let fresh = !seen.contains(ordinal);
                    seen.push(*ordinal);
                    fresh
                });
            }
            let mut state = SynonymMap::ROOT;
            let mut at = 0;
            while at < input.len() {
                let point = code_point_at(&input, at, input.len());
                at += char_count(point);
                let fresh = nodes.len();
                let next = *nodes[state].children.entry(point).or_insert(fresh);
                if next == fresh {
                    nodes.push(Node::default());
                }
                state = next;
            }
            nodes[state].output = Some(output);
        }
        Some(SynonymMap {
            nodes,
            words: self.words,
            max_horizontal_context: self.max_horizontal_context,
        })
    }
}

/// `countWords`: one more than the separators.
fn count_words(units: &[u16]) -> usize {
    1 + units.iter().filter(|&&unit| unit == WORD_SEPARATOR).count()
}

/// `UnicodeUtil.UTF16toUTF8` then `UTF8toUTF16`: every unpaired surrogate
/// becomes U+FFFD.
fn through_utf8(units: &[u16]) -> Vec<u16> {
    let mut result = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        let unit = units[at];
        if is_high_surrogate(unit) && at + 1 < units.len() && is_low_surrogate(units[at + 1]) {
            result.extend_from_slice(&units[at..at + 2]);
            at += 2;
        } else if is_high_surrogate(unit) || is_low_surrogate(unit) {
            result.push(0xfffd);
            at += 1;
        } else {
            result.push(unit);
            at += 1;
        }
    }
    result
}

/// Whether `catch (IllegalArgumentException e)` catches the exception.
pub(crate) fn is_illegal_argument(error: &AnalysisError) -> bool {
    matches!(error, AnalysisError::Java(exception) if matches!(
        exception.class_name.as_str(),
        "java.lang.IllegalArgumentException" | "java.lang.NumberFormatException"
    ))
}

/// The anonymous `Analyzer` `FSTSynonymFilterFactory.inform` builds: the
/// configured tokenizer (or a `WhitespaceTokenizer`), lower-cased when
/// `ignoreCase`, all at `LUCENE_CURRENT` — one set of components, reused
/// for every rule as `Analyzer`'s global reuse strategy does.
pub(crate) struct RuleAnalyzer {
    tokenizer: Option<Box<dyn TokenizerFactory>>,
    ignore_case: bool,
    components: Option<Box<dyn TokenStream>>,
    attributes: Attributes,
}

impl RuleAnalyzer {
    /// The Java constructor.
    pub(crate) fn new(tokenizer: Option<Box<dyn TokenizerFactory>>, ignore_case: bool) -> Self {
        Self {
            tokenizer,
            ignore_case,
            components: None,
            attributes: Attributes::default(),
        }
    }

    /// `createComponents`.
    fn create_components(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let tokenizer: Box<dyn TokenStream> = match &self.tokenizer {
            Some(factory) => factory.create()?,
            None => Box::new(CharTokenizer::new(
                CharKind::Whitespace,
                Version::LuceneCurrent,
            )),
        };
        if self.ignore_case {
            Ok(Box::new(LowerCaseFilter::new(
                tokenizer,
                Version::LuceneCurrent,
            )))
        } else {
            Ok(tokenizer)
        }
    }

    /// `SynonymMap.Parser.analyze(text, reuse)`: the words of `text` joined
    /// by U+0000.
    ///
    /// # Panics
    ///
    /// Never: the components are created before they are taken.
    pub(crate) fn analyze(&mut self, text: &[u16]) -> AnalysisResult<Vec<u16>> {
        if self.components.is_none() {
            self.components = Some(self.create_components()?);
        }
        let stream = self
            .components
            .as_mut()
            .expect("the components were created above");
        let mut joined = Vec::new();
        let outcome = stream
            .set_reader(Box::new(StringReader::new(text.to_vec())))
            .and_then(|()| consume(stream.as_mut(), &mut self.attributes, text, &mut joined));
        // `closeWhileHandlingException`: a failure to close is swallowed.
        let _ = stream.close();
        outcome?;
        if joined.is_empty() {
            return Err(JavaException::illegal_argument(format!(
                "term: {} was completely eliminated by analyzer",
                String::from_utf16_lossy(text)
            ))
            .into());
        }
        Ok(joined)
    }
}

/// `analyze`'s loop, from `reset()` to `end()`.
fn consume(
    stream: &mut dyn TokenStream,
    attributes: &mut Attributes,
    text: &[u16],
    joined: &mut Vec<u16>,
) -> AnalysisResult<()> {
    stream.reset()?;
    while stream.increment_token(attributes)? {
        if attributes.term.is_empty() {
            return Err(JavaException::illegal_argument(format!(
                "term: {} analyzed to a zero-length token",
                String::from_utf16_lossy(text)
            ))
            .into());
        }
        if attributes.position_increment != 1 {
            return Err(JavaException::illegal_argument(format!(
                "term: {} analyzed to a token with posinc != 1",
                String::from_utf16_lossy(text)
            ))
            .into());
        }
        if !joined.is_empty() {
            joined.push(WORD_SEPARATOR);
        }
        joined.extend_from_slice(&attributes.term);
    }
    stream.end(attributes)
}
