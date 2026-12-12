//! The fallback `Highlighter` of Oak's excerpts: `WeightedSpanTermExtractor`
//! with phrase positions, the one-document in-memory index for multi-term
//! rewrites, and the fragmenter and `<strong>` formatter over the index
//! analyzer's token streams.
//!
//! QI §6.2.2 specifies it (step 2 and the `Highlighter` algorithm there).
//! Ported from the Apache-licensed Lucene 4.7.2 sources `oak-lucene`
//! 1.90.0 inlines — `highlight/{Highlighter,QueryScorer,TokenGroup,
//! SimpleFragmenter,SimpleHTMLFormatter,SimpleHTMLEncoder,TextFragment}.java`
//! — configured as `LucenePropertyIndex` configures them:
//! `new Highlighter(new SimpleHTMLFormatter("<strong>", "</strong>"),
//! new SimpleHTMLEncoder(), null)` with
//! `new QueryScorer(query)`, `setExpandMultiTermQuery(true)`, and
//! `getBestTextFragments(tokenStream, text, true, 1)` per stored field.
//!
//! * `span_extractor` — `WeightedSpanTermExtractor` and the span classes;
//! * `memory_index` — the one-document `MemoryIndex` and the reader the
//!   multi-term rewrite runs against.
//!
//! [`best_fragment`] is the whole call for one stored value: the caller
//! analyzes the value with the index definition's analyzer
//! (`Analyzer::tokens(field, text)`, the chain Oak's
//! `indexNode.getDefinition().getAnalyzer()` is) and supplies the
//! multi-term rewrite.
#![allow(
    dead_code,
    reason = "return-lucene-excerpts (task 1359 of plan 0013) is its caller"
)]

mod memory_index;
mod span_extractor;

use std::cmp::Ordering;
use std::collections::HashSet;

use crate::index::lucene::analysis::custom::AnalysisError;
use crate::index::lucene::analysis::{Token, TokenStreamResult};
use crate::index::lucene::search::api::{LeafReaderView, Query, SearchError};
use span_extractor::{WeightedTerms, extract};

/// `Highlighter.DEFAULT_MAX_CHARS_TO_ANALYZE`, which the highlighter also
/// hands the scorer's extractor (`OffsetLimitTokenFilter`).
const MAX_DOC_CHARS_TO_ANALYZE: i32 = 50 * 1024;

/// `SimpleFragmenter.DEFAULT_FRAGMENT_SIZE`.
const FRAGMENT_SIZE: i32 = 100;

/// `TokenGroup.MAX_NUM_TOKENS_PER_GROUP`.
const MAX_TOKENS_PER_GROUP: usize = 50;

/// The formatter's tags.
const PRE_TAG: &str = "<strong>";
const POST_TAG: &str = "</strong>";

/// `multiTermQuery.clone()` with
/// `setRewriteMethod(MultiTermQuery.SCORING_BOOLEAN_QUERY_REWRITE)`, then
/// `rewrite(reader)` against the extractor's one-document reader.
///
/// The query is a `Prefix`, `Wildcard`, `TermRange`, `NumericRange`, `Regexp` or
/// `Fuzzy`; the answer is the `BooleanQuery(disableCoord = true)` of one
/// `SHOULD` `TermQuery` per accepted term, in term order, each boosted by
/// the query's boost times the term's `BoostAttribute` (a fuzzy query's
/// similarity) — every accepted term, as the scoring rewrite replaces a
/// fuzzy query's top-terms default. More than `maxClauseCount` terms is
/// [`SearchError::TooManyClauses`]. QI §5.6 specifies the accepted terms;
/// `scoring::multi_term` (task 1345) supplies the implementation.
pub(crate) type ScoringRewrite<'a> =
    dyn FnMut(&Query, &dyn LeafReaderView) -> Result<Query, SearchError> + 'a;

/// Why `getBestTextFragments` threw.
#[derive(Debug)]
pub(crate) enum HighlightError {
    /// `InvalidTokenOffsetsException`, with Lucene's message: Oak logs it
    /// and skips the field.
    InvalidTokenOffsets(String),
    /// What the analyzer's token stream threw, when the highlighter pulled
    /// far enough to reach it.
    Analysis(AnalysisError),
    /// A failure of the multi-term rewrite (`BooleanQuery.TooManyClauses`)
    /// or a query the highlighter cannot take.
    Search(SearchError),
    /// A Java runtime exception the highlighter throws: the extractor's on
    /// a malformed query, or `String.substring`'s on offsets out of order.
    Runtime {
        /// The exception's fully qualified class name.
        class: &'static str,
        /// Its message, as the image's JDK words it (`CompatVectors.java`).
        message: String,
    },
}

impl std::fmt::Display for HighlightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTokenOffsets(message) => f.write_str(message),
            Self::Analysis(error) => write!(f, "{error}"),
            Self::Search(error) => write!(f, "{error}"),
            Self::Runtime { class, message } => write!(f, "{class}: {message}"),
        }
    }
}

impl std::error::Error for HighlightError {}

/// The best fragment: the slice of the marked-up text it covers, as Java
/// UTF-16 units (a token offset may fall inside a surrogate pair), and its
/// score.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fragment {
    /// `TextFragment.toString()`.
    pub(crate) text: Vec<u16>,
    /// `getScore()`.
    pub(crate) score: f32,
}

impl Fragment {
    /// The text as a Rust string, an unpaired surrogate as U+FFFD.
    pub(crate) fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.text)
    }
}

/// `highlighter.getBestTextFragments(tokenStream, text, true, 1)`: the
/// best-scoring fragment of `text` when its score is positive, else
/// `None`.
///
/// `stream` is `analyzer.tokenStream(name, text)` consumed whole — its
/// tokens, and the failure it raised after them, if any. `multi_term`
/// rewrites the query's multi-term parts against the one-document index.
pub(crate) fn best_fragment(
    query: &Query,
    stream: &TokenStreamResult,
    text: &str,
    multi_term: &mut ScoringRewrite<'_>,
) -> Result<Option<Fragment>, HighlightError> {
    Ok(best_fragments(query, stream, text, 1, multi_term)?
        .into_iter()
        .next())
}

/// `highlighter.getBestTextFragments(tokenStream, text, true,
/// maxNumFragments)`: the best `max_fragments` fragments (`FragmentQueue`:
/// higher score, then the earlier fragment), best first, contiguous ones
/// merged (`mergeContiguousFragments`), those scoring above zero kept.
///
/// `LuceneIndex` (compatVersion 1) asks for two and joins them with
/// `...`; `LucenePropertyIndex` asks for one ([`best_fragment`]).
pub(crate) fn best_fragments(
    query: &Query,
    stream: &TokenStreamResult,
    text: &str,
    max_fragments: usize,
    multi_term: &mut ScoringRewrite<'_>,
) -> Result<Vec<Fragment>, HighlightError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let failure = stream.failure.as_ref();
    // `QueryScorer.init` runs the extractor, which may replace the stream
    // by its offset-limited cache.
    let extraction = extract(query, &stream.tokens, failure, multi_term)?;
    let (tokens, failure) = match extraction.cached {
        Some(count) => (&stream.tokens[..count], None),
        None => (stream.tokens.as_slice(), failure),
    };
    let mut highlighter = Pass {
        units: &units,
        terms: &extraction.terms,
        marked: Vec::new(),
        fragments: vec![TextFragment {
            start: 0,
            end: 0,
            score: 0.0,
            number: 0,
        }],
        position: -1,
        found: HashSet::new(),
        total: 0.0,
        fragment_count: 1,
        group: TokenGroup::default(),
        last_end: 0,
    };
    highlighter.run(tokens, failure)?;
    Ok(highlighter.best(max_fragments))
}

/// `TextFragment`: a stretch of the marked-up buffer.
#[derive(Clone, Copy, Debug)]
struct TextFragment {
    start: usize,
    end: usize,
    score: f32,
    number: usize,
}

/// `TokenGroup`, as far as the formatter reads it.
#[derive(Default)]
struct TokenGroup {
    tokens: usize,
    end_offset: i32,
    total: f32,
    match_start: i32,
    match_end: i32,
}

impl TokenGroup {
    /// `addToken(score)`.
    fn add(&mut self, token: &Token, score: f32) {
        if self.tokens >= MAX_TOKENS_PER_GROUP {
            return;
        }
        let (start, end) = (token.start_offset, token.end_offset);
        if self.tokens == 0 {
            self.end_offset = end;
            self.match_start = start;
            self.match_end = end;
            self.total += score;
        } else {
            self.end_offset = self.end_offset.max(end);
            if score > 0.0 {
                if self.total == 0.0 {
                    self.match_start = start;
                    self.match_end = end;
                } else {
                    self.match_start = self.match_start.min(start);
                    self.match_end = self.match_end.max(end);
                }
                self.total += score;
            }
        }
        self.tokens += 1;
    }

    /// `clear()`.
    const fn clear(&mut self) {
        self.tokens = 0;
        self.total = 0.0;
    }
}

/// One `getBestTextFragments` pass: the scorer's, fragmenter's and
/// highlighter's state together.
struct Pass<'a> {
    units: &'a [u16],
    terms: &'a WeightedTerms,
    /// `newText`.
    marked: Vec<u16>,
    /// `docFrags`; the last is `currentFrag`.
    fragments: Vec<TextFragment>,
    /// `QueryScorer.position`.
    position: i32,
    /// `QueryScorer.foundTerms`.
    found: HashSet<&'a [u16]>,
    /// `QueryScorer.totalScore`.
    total: f32,
    /// `SimpleFragmenter.currentNumFrags`.
    fragment_count: i32,
    group: TokenGroup,
    /// `lastEndOffset`.
    last_end: i32,
}

impl<'a> Pass<'a> {
    /// The token loop, the final flush and the tail.
    fn run(
        &mut self,
        tokens: &'a [Token],
        failure: Option<&AnalysisError>,
    ) -> Result<(), HighlightError> {
        let length = self.units.len() as i32;
        let mut stopped = false;
        for token in tokens {
            if token.start_offset >= MAX_DOC_CHARS_TO_ANALYZE {
                stopped = true;
                break;
            }
            if token.end_offset > length || token.start_offset > length {
                return Err(HighlightError::InvalidTokenOffsets(format!(
                    "Token {} exceeds length of provided text sized {length}",
                    token.term
                )));
            }
            if self.group.tokens > 0 && token.start_offset >= self.group.end_offset {
                self.flush()?;
                self.group.clear();
                // `textFragmenter.isNewFragment()`, at the current token.
                if token.end_offset >= FRAGMENT_SIZE.wrapping_mul(self.fragment_count) {
                    self.fragment_count = self.fragment_count.wrapping_add(1);
                    self.close_fragment();
                    let start = self.marked.len();
                    let number = self.fragments.len();
                    self.fragments.push(TextFragment {
                        start,
                        end: start,
                        score: 0.0,
                        number,
                    });
                    self.found.clear();
                    self.total = 0.0;
                }
            }
            let score = self.token_score(token);
            self.group.add(token, score);
        }
        // The pull after the last token reaches the stream's failure.
        if !stopped && let Some(failure) = failure {
            return Err(HighlightError::Analysis(failure.clone()));
        }
        self.close_fragment();
        if self.group.tokens > 0 {
            self.flush()?;
        }
        if self.last_end < length && length <= MAX_DOC_CHARS_TO_ANALYZE {
            let tail = slice(self.units, self.last_end, length)?;
            encode(tail, &mut self.marked);
        }
        let end = self.marked.len();
        if let Some(current) = self.fragments.last_mut() {
            current.end = end;
        }
        Ok(())
    }

    /// `currentFrag.setScore(fragmentScorer.getFragmentScore())` and its
    /// `textEndPos`.
    fn close_fragment(&mut self) {
        let (end, score) = (self.marked.len(), self.total);
        if let Some(current) = self.fragments.last_mut() {
            current.score = score;
            current.end = end;
        }
    }

    /// `QueryScorer.getTokenScore()`.
    fn token_score(&mut self, token: &'a Token) -> f32 {
        self.position = self.position.wrapping_add(token.position_increment);
        let Some(weighted) = self.terms.get(&token.term_utf16) else {
            return 0.0;
        };
        if weighted.position_sensitive && !weighted.check_position(self.position) {
            return 0.0;
        }
        let score = weighted.weight;
        if self.found.insert(token.term_utf16.as_slice()) {
            self.total += score;
        }
        score
    }

    /// Marks up the closed group: the text since the last group, encoded,
    /// then the group's match span, encoded and tagged when it scored.
    fn flush(&mut self) -> Result<(), HighlightError> {
        let (start, end) = (self.group.match_start, self.group.match_end);
        if start > self.last_end {
            let gap = slice(self.units, self.last_end, start)?;
            encode(gap, &mut self.marked);
        }
        let matched = slice(self.units, start, end)?;
        // `SimpleHTMLFormatter`: untagged when `getTotalScore() <= 0`.
        let tagged = !matches!(
            self.group.total.partial_cmp(&0.0),
            Some(Ordering::Less | Ordering::Equal)
        );
        if tagged {
            self.marked.extend(PRE_TAG.encode_utf16());
        }
        encode(matched, &mut self.marked);
        if tagged {
            self.marked.extend(POST_TAG.encode_utf16());
        }
        self.last_end = self.last_end.max(end);
        Ok(())
    }

    /// `FragmentQueue(max)` popped best first, `mergeContiguousFragments`,
    /// then the positive-score filter.
    fn best(&self, max: usize) -> Vec<Fragment> {
        // The queue keeps the `max` greatest by `lessThan`, a total order
        // (fragment numbers differ); popping fills the array from the end.
        let mut kept: Vec<TextFragment> = self.fragments.clone();
        kept.sort_by(|a, b| {
            if fragment_less(a, b) {
                Ordering::Greater
            } else if fragment_less(b, a) {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        });
        kept.truncate(max);
        let mut slots: Vec<Option<TextFragment>> = kept.into_iter().map(Some).collect();
        merge_contiguous(&mut slots);
        slots
            .into_iter()
            .flatten()
            .filter(|fragment| fragment.score > 0.0)
            .map(|fragment| Fragment {
                text: self.marked[fragment.start..fragment.end].to_vec(),
                score: fragment.score,
            })
            .collect()
    }
}

/// `Highlighter.mergeContiguousFragments(frag)`: while some fragment
/// starts where another ends, the earlier one absorbs the later
/// (`merge`: its end, the higher score), takes the better one's slot, and
/// the worse one's slot empties.
fn merge_contiguous(frag: &mut [Option<TextFragment>]) {
    if frag.len() <= 1 {
        return;
    }
    loop {
        let mut merging = false;
        for i in 0..frag.len() {
            if frag[i].is_none() {
                continue;
            }
            for x in 0..frag.len() {
                let (Some(at_x), Some(at_i)) = (frag[x], frag[i]) else {
                    if frag[i].is_none() {
                        break;
                    }
                    continue;
                };
                // `frag[i].follows(frag[x])`, else the reverse.
                let (first, first_slot, second, second_slot) = if at_i.start == at_x.end {
                    (at_x, x, at_i, i)
                } else if at_x.start == at_i.end {
                    (at_i, i, at_x, x)
                } else {
                    continue;
                };
                let (best_slot, worst_slot) = if first.score > second.score {
                    (first_slot, second_slot)
                } else {
                    (second_slot, first_slot)
                };
                let merged = TextFragment {
                    end: second.end,
                    score: first.score.max(second.score),
                    ..first
                };
                frag[worst_slot] = None;
                merging = true;
                frag[best_slot] = Some(merged);
            }
        }
        if !merging {
            return;
        }
    }
}

/// `FragmentQueue.lessThan`: lower score, or on equal scores the later
/// fragment.
#[expect(clippy::float_cmp, reason = "Lucene compares the scores exactly")]
fn fragment_less(a: &TextFragment, b: &TextFragment) -> bool {
    if a.score == b.score {
        a.number > b.number
    } else {
        a.score < b.score
    }
}

/// `text.substring(start, end)` over UTF-16 units, and the JDK's
/// `StringIndexOutOfBoundsException` (`Range [5, 3) out of bounds for
/// length 10`) where the range does not fit.
fn slice(units: &[u16], start: i32, end: i32) -> Result<&[u16], HighlightError> {
    usize::try_from(start)
        .ok()
        .zip(usize::try_from(end).ok())
        .and_then(|(start, end)| units.get(start..end))
        .ok_or_else(|| HighlightError::Runtime {
            class: "java.lang.StringIndexOutOfBoundsException",
            message: format!(
                "Range [{start}, {end}) out of bounds for length {}",
                units.len()
            ),
        })
}

/// `SimpleHTMLEncoder.htmlEncode`, appended.
fn encode(units: &[u16], into: &mut Vec<u16>) {
    for &unit in units {
        let replacement = match unit {
            0x22 => "&quot;",
            0x26 => "&amp;",
            0x3C => "&lt;",
            0x3E => "&gt;",
            0x27 => "&#x27;",
            0x2F => "&#x2F;",
            _ => {
                into.push(unit);
                continue;
            }
        };
        into.extend(replacement.encode_utf16());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
    use crate::index::lucene::search::api::{ConstantScoreInner, Occur, Term};

    const FULLTEXT: &str = ":fulltext";

    // The expected fragments and scores are what the `oak-lucene` 1.90.0
    // bundle (Lucene 4.7.2's `Highlighter`, `QueryScorer`, `MemoryIndex`
    // and Oak's `OakAnalyzer` under `LimitTokenCountAnalyzer(10000)`)
    // returns, configured as `LucenePropertyIndex` configures it, for the
    // same queries, texts and tokens: the rows
    // `crates/froe-cli/tests/interop/judge/HighlightVectors.java` prints
    // inside the pinned image (its JVM 21.0.10, linux/amd64).
    const E1_TEXT: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. The quick brown fox jumps over the lazy dog. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Another fox appears here, and a fox again near the end of this rather long text.";
    const QUICK_TEXT: &str = "brown bears and the quick brown fox; quick thinking, brown paper, and quick brown again much later in the long text that goes on and on past one hundred characters";

    fn term(field: &str, text: &str) -> Term {
        Term {
            field: field.into(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn tq(field: &str, text: &str, boost: f32) -> Query {
        Query::Term {
            term: term(field, text),
            boost,
        }
    }

    fn boolean(clauses: Vec<(Query, Occur)>) -> Query {
        Query::Boolean {
            clauses,
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        }
    }

    fn phrase(words: &[&str], positions: &[i32], slop: i32, boost: f32) -> Query {
        Query::Phrase {
            terms: words.iter().map(|word| term(FULLTEXT, word)).collect(),
            positions: positions.to_vec(),
            slop,
            boost,
        }
    }

    fn multi_phrase(arrays: &[&[&str]], positions: &[i32]) -> Query {
        Query::MultiPhrase {
            field: Some(FULLTEXT.into()),
            term_arrays: arrays
                .iter()
                .map(|words| words.iter().map(|word| term(FULLTEXT, word)).collect())
                .collect(),
            positions: positions.to_vec(),
            slop: 0,
            boost: 1.0,
        }
    }

    /// A scoring rewrite for prefix queries only: every term of the reader
    /// starting with the prefix, in term order.
    fn prefix_rewrite(query: &Query, leaf: &dyn LeafReaderView) -> Result<Query, SearchError> {
        let Query::Prefix { prefix, boost } = query else {
            return Err(SearchError::NotBuilt("test hook: prefixes only"));
        };
        let mut clauses = Vec::new();
        if let Some(field) = prefix.field.as_str()
            && let Some(mut terms) = leaf.terms(field)?
        {
            while let Some(bytes) = terms.next()? {
                if bytes.starts_with(&prefix.bytes) {
                    let term = Term {
                        field: prefix.field.clone(),
                        bytes: bytes.to_vec(),
                    };
                    clauses.push((
                        Query::Term {
                            term,
                            boost: *boost,
                        },
                        Occur::Should,
                    ));
                }
            }
        }
        Ok(Query::Boolean {
            clauses,
            disable_coord: true,
            minimum_should_match: 0,
            boost: 1.0,
        })
    }

    fn highlight_stream(
        query: &Query,
        stream: &TokenStreamResult,
        text: &str,
    ) -> Option<(f32, String)> {
        best_fragment(query, stream, text, &mut prefix_rewrite)
            .expect("highlights")
            .map(|fragment| (fragment.score, fragment.to_string_lossy()))
    }

    fn highlight(query: &Query, field: &str, text: &str) -> Option<(f32, String)> {
        let stream = Analyzer::new(AnalyzerSettings::default()).tokens(field, text);
        highlight_stream(query, &stream, text)
    }

    fn fixed(tokens: &[(&str, i32, i32, i32)]) -> TokenStreamResult {
        TokenStreamResult {
            tokens: tokens
                .iter()
                .map(
                    |&(term, position_increment, start_offset, end_offset)| Token {
                        term: term.to_owned(),
                        term_utf16: term.encode_utf16().collect(),
                        position_increment,
                        start_offset,
                        end_offset,
                        token_type: "word".to_owned(),
                        payload: None,
                    },
                )
                .collect(),
            final_position_increment: 0,
            final_offset: 0,
            failure: None,
            failure_stage: crate::index::lucene::analysis::custom::StreamStage::default(),
        }
    }

    #[allow(clippy::needless_pass_by_value, reason = "takes each result inline")]
    fn expect(found: Option<(f32, String)>, score: f32, text: &str) {
        assert_eq!(found, Some((score, text.to_owned())));
    }

    #[test]
    fn e1_node_excerpt_from_the_fulltext_field() {
        // QI §8.5 #1: the earliest of the fragments tied at 1.0.
        expect(
            highlight(&tq(FULLTEXT, "fox", 1.0), FULLTEXT, E1_TEXT),
            1.0,
            " et dolore magna aliqua. The quick brown <strong>fox</strong> jumps over the lazy dog. Ut enim ad minim veniam, quis",
        );
        assert_eq!(
            highlight(&tq(FULLTEXT, "zebra", 1.0), FULLTEXT, E1_TEXT),
            None
        );
    }

    #[test]
    fn e2_property_excerpt_encodes_the_title() {
        // QI §8.5 #2: no brackets, `/` as `&#x2F;`.
        let title = "Foxes and/or the <quick> fox's \"den\" & 'more' fox/hound";
        expect(
            highlight(&tq("full:jcr:title", "fox", 1.0), "full:jcr:title", title),
            1.0,
            "Foxes and&#x2F;or the &lt;quick&gt; <strong>fox</strong>&#x27;s &quot;den&quot; &amp; &#x27;more&#x27; <strong>fox</strong>&#x2F;hound",
        );
        expect(
            highlight(
                &tq(FULLTEXT, "fox", 1.0),
                FULLTEXT,
                "caf\u{e9} \u{1F600} na\u{ef}ve <fox> & 'fox'/x",
            ),
            1.0,
            "caf\u{e9} \u{1F600} na\u{ef}ve &lt;<strong>fox</strong>&gt; &amp; &#x27;<strong>fox</strong>&#x27;&#x2F;x",
        );
    }

    #[test]
    fn phrases_mark_only_positions_inside_a_match() {
        expect(
            highlight(
                &phrase(&["quick", "brown"], &[0, 1], 0, 1.0),
                FULLTEXT,
                QUICK_TEXT,
            ),
            2.0,
            "brown bears and the <strong>quick</strong> <strong>brown</strong> fox; quick thinking, brown paper, and <strong>quick</strong> <strong>brown</strong> again much later",
        );
        expect(
            highlight(
                &phrase(&["brown", "quick"], &[0, 1], 2, 1.0),
                FULLTEXT,
                QUICK_TEXT,
            ),
            2.0,
            "brown bears and the <strong>quick</strong> <strong>brown</strong> fox; <strong>quick</strong> thinking, <strong>brown</strong> paper, and <strong>quick</strong> <strong>brown</strong> again much later",
        );
        // A gap of two adds two to the slop and leaves the order free.
        expect(
            highlight(
                &phrase(&["quick", "fox"], &[0, 2], 0, 3.0),
                FULLTEXT,
                "fox and quick, then quick brown fox, quick fox",
            ),
            6.0,
            "<strong>fox</strong> and <strong>quick</strong>, then <strong>quick</strong> brown <strong>fox</strong>, <strong>quick</strong> <strong>fox</strong>",
        );
    }

    #[test]
    fn multi_phrases_become_spans_of_alternatives() {
        expect(
            highlight(
                &multi_phrase(&[&["quick", "slow"], &["brown"]], &[0, 1]),
                FULLTEXT,
                "slow brown cow, quick red fox, quick brown fox, brown slow",
            ),
            3.0,
            "<strong>slow</strong> <strong>brown</strong> cow, quick red fox, <strong>quick</strong> <strong>brown</strong> fox, brown slow",
        );
        expect(
            highlight(
                &multi_phrase(&[&["quick"], &["fox", "dog"]], &[0, 2]),
                FULLTEXT,
                "quick brown dog, quick fox, quick red fox",
            ),
            3.0,
            "<strong>quick</strong> brown <strong>dog</strong>, <strong>quick</strong> <strong>fox</strong>, <strong>quick</strong> red <strong>fox</strong>",
        );
    }

    #[test]
    fn boolean_clauses_weigh_by_boost_across_fields() {
        let cat = Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(tq("other", "cat", 1.0))),
            boost: 1.0,
        };
        let query = boolean(vec![
            (tq(FULLTEXT, "fox", 2.0), Occur::Must),
            (tq(FULLTEXT, "dog", 0.5), Occur::Should),
            (tq(FULLTEXT, "lazy", 1.0), Occur::MustNot),
            (cat, Occur::Should),
        ]);
        let text = format!(
            "The lazy dog sleeps while the cat watches. {}Then the quick fox arrives, and the dog and the cat run.",
            "Nothing happens here at all. ".repeat(5)
        );
        // The later fragment outscores the first (1.5).
        expect(
            highlight(&query, FULLTEXT, &text),
            3.5,
            " quick <strong>fox</strong> arrives, and the <strong>dog</strong> and the <strong>cat</strong> run.",
        );
    }

    #[test]
    fn multi_term_queries_rewrite_against_the_memory_index() {
        let prefix = |text: &str, boost: f32| Query::Prefix {
            prefix: term(FULLTEXT, text),
            boost,
        };
        expect(
            highlight(&prefix("qu", 1.0), FULLTEXT, QUICK_TEXT),
            1.0,
            "brown bears and the <strong>quick</strong> brown fox; <strong>quick</strong> thinking, brown paper, and <strong>quick</strong> brown again much later",
        );
        // The later term query's weight replaces the rewritten term's.
        let query = boolean(vec![
            (prefix("br", 2.0), Occur::Should),
            (tq(FULLTEXT, "brown", 0.25), Occur::Should),
        ]);
        expect(
            highlight(&query, FULLTEXT, QUICK_TEXT),
            0.25,
            "<strong>brown</strong> bears and the quick <strong>brown</strong> fox; quick thinking, <strong>brown</strong> paper, and quick <strong>brown</strong> again much later",
        );
    }

    /// 8000 words, each a token plus an overlapping two-letter token, so the
    /// token lengths reach the offset limit near offset 25600; `target` is
    /// word 7000, past it.
    fn overlapping() -> (String, TokenStreamResult) {
        let mut text = String::new();
        let mut tokens = Vec::new();
        for i in 0..8000 {
            let word = if i == 7000 {
                "target"
            } else if i % 7 == 0 {
                "seven"
            } else {
                "word"
            };
            let start = text.len() as i32;
            let end = start + word.len() as i32;
            text.push_str(word);
            text.push(' ');
            tokens.push((word, 1, start, end));
            tokens.push((&word[..2], 0, start, end));
        }
        assert_eq!(text.len(), 41144);
        (text, fixed(&tokens))
    }

    #[test]
    fn the_memory_index_caches_an_offset_limited_stream() {
        let (text, stream) = overlapping();
        let target = tq(FULLTEXT, "target", 1.0);
        expect(
            highlight_stream(&target, &stream, &text),
            1.0,
            " <strong>target</strong> word word word word word word seven word word word word word word seven word word word word",
        );
        // A match-all clause builds the index, and the replayed cache stops
        // before `target`.
        let all = Query::MatchAll { boost: 1.0 };
        let cached = boolean(vec![(target, Occur::Should), (all.clone(), Occur::Should)]);
        assert_eq!(highlight_stream(&cached, &stream, &text), None);
        let seven = boolean(vec![
            (tq(FULLTEXT, "seven", 1.0), Occur::Should),
            (all, Occur::Should),
        ]);
        expect(
            highlight_stream(&seven, &stream, &text),
            1.0,
            "<strong>seven</strong> word word word word word word <strong>seven</strong> word word word word word word <strong>seven</strong> word word word word",
        );
    }

    #[test]
    fn groups_offsets_and_long_texts() {
        // The group's first token scores nothing; the match starts at "fi".
        let stream = fixed(&[
            ("wifi", 1, 0, 5),
            ("wi", 0, 0, 2),
            ("fi", 1, 3, 5),
            ("net", 1, 6, 9),
        ]);
        expect(
            highlight_stream(&tq(FULLTEXT, "fi", 1.0), &stream, "wi-fi net"),
            1.0,
            "wi-<strong>fi</strong> net",
        );
        let bad = fixed(&[("fi", 1, 0, 9)]);
        let error = best_fragment(&tq(FULLTEXT, "fi", 1.0), &bad, "fi", &mut prefix_rewrite)
            .expect_err("an offset past the text");
        assert_eq!(
            error.to_string(),
            "Token fi exceeds length of provided text sized 2"
        );
        // Tokens from offset 51200 on are not analyzed, and the tail of a
        // text longer than that is dropped.
        let long = format!("fox {}fox end", "filler ".repeat(7400));
        assert_eq!(long.len(), 51811);
        expect(
            highlight(&tq(FULLTEXT, "fox", 1.0), FULLTEXT, &long),
            1.0,
            "<strong>fox</strong> filler filler filler filler filler filler filler filler filler filler filler filler filler",
        );
    }

    #[test]
    fn an_analysis_failure_surfaces_when_the_pull_reaches_it() {
        let boom = || Some(AnalysisError::Unsupported("boom".to_owned()));
        let mut stream = fixed(&[("fox", 1, 0, 3)]);
        stream.failure = boom();
        let failed = best_fragment(
            &tq(FULLTEXT, "fox", 1.0),
            &stream,
            "fox",
            &mut prefix_rewrite,
        );
        assert!(matches!(failed, Err(HighlightError::Analysis(_))));
        // A token at offset 51200 stops the loop before the failing pull.
        let mut late = fixed(&[("fox", 1, 0, 3), ("late", 1, 51_200, 51_204)]);
        late.failure = boom();
        let text = "x".repeat(51_204);
        let fragment = best_fragment(&tq(FULLTEXT, "fox", 1.0), &late, &text, &mut prefix_rewrite)
            .expect("the failure is never reached");
        assert_eq!(fragment.map(|f| f.score), Some(1.0));
        // With the index built, the offset-limited pull reaches it too.
        let all = boolean(vec![
            (tq(FULLTEXT, "fox", 1.0), Occur::Should),
            (Query::MatchAll { boost: 1.0 }, Occur::Should),
        ]);
        let failed = best_fragment(&all, &stream, "fox", &mut prefix_rewrite);
        assert!(matches!(failed, Err(HighlightError::Analysis(_))));
    }

    #[test]
    fn the_encoder_maps_six_characters() {
        let mut out = Vec::new();
        encode(
            &"a\"&<>'/b\u{e9}".encode_utf16().collect::<Vec<_>>(),
            &mut out,
        );
        assert_eq!(
            String::from_utf16_lossy(&out),
            "a&quot;&amp;&lt;&gt;&#x27;&#x2F;b\u{e9}"
        );
    }

    /// `QueryScorer.getTokenScore` looks the token up by
    /// `termAtt.toString()`, an exact UTF-16 string, in a map keyed by
    /// `Term.text()`. A query term whose bytes hold U+FFFD decodes to
    /// `"�"`, which a token holding an unpaired surrogate is not —
    /// though both have the same UTF-8 bytes.
    #[test]
    fn an_unpaired_surrogate_does_not_match_a_replacement_character() {
        let text = "x a\u{fffd}b y";
        let query = tq(FULLTEXT, "a\u{fffd}b", 1.0);
        let stream = |middle: Vec<u16>| {
            let mut stream = fixed(&[("x", 1, 0, 1), ("", 1, 2, 5), ("y", 1, 6, 7)]);
            stream.tokens[1].term = String::from_utf16_lossy(&middle);
            stream.tokens[1].term_utf16 = middle;
            stream
        };
        let surrogate = stream(vec![0x61, 0xd800, 0x62]);
        assert_eq!(surrogate.tokens[1].term, "a\u{fffd}b");
        assert_eq!(highlight_stream(&query, &surrogate, text), None);
        // The same token holding the replacement character itself matches.
        expect(
            highlight_stream(&query, &stream("a\u{fffd}b".encode_utf16().collect()), text),
            1.0,
            "x <strong>a\u{fffd}b</strong> y",
        );
    }
}
