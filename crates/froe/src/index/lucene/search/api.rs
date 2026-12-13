//! The frozen search interface of plan 0013 (`ARCHITECTURE.md` § Interfaces,
//! search half): the Lucene 4.7.2 query tree Oak builds, the error a search
//! raises, and the reader, terms, postings, doc-values, weight, scorer and
//! collector abstractions the reader, scoring and text groups implement
//! against each other.
//!
//! Lucene classes are cited as QI does (`search/BooleanQuery.java` under
//! `oak-lucene`'s vendored `org/apache/lucene/`). Data only: behaviour —
//! `toString`, rewrite, weighting — lives with the tasks that own it.

use std::fmt;

use crate::index::lucene::codec::field_infos::FieldInfo;
use crate::index::lucene::segment_reader::StoredDocument;
use crate::java_text::JavaText;

/// `DocIdSetIterator.NO_MORE_DOCS`: the document id an exhausted iterator
/// is positioned on.
pub(crate) const NO_MORE_DOCS: i32 = i32::MAX;

/// `SortedSetDocValues.NO_MORE_ORDS`: what `next_ord` answers after a
/// document's last ordinal.
pub(crate) const NO_MORE_ORDS: i64 = -1;

/// `index/Term.java`: a field name and the term's bytes (`BytesRef`).
///
/// The bytes are UTF-8 for every term Oak and the parsers build except the
/// prefix-coded numeric terms (QI §5.6.2); `Term.text()` decodes them for
/// `toString`. The reference-constraint placeholder of an EXPLAIN uses the
/// field `*` (QI §3.5.4).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Term {
    /// The field name, exactly: the classic parser can build one holding
    /// an unpaired surrogate (`x\ud800:a`).
    pub(crate) field: JavaText,
    /// The term's bytes, compared unsigned (`BytesRef.compareTo`).
    pub(crate) bytes: Vec<u8>,
}

/// `BooleanClause.Occur`, in Lucene's declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Occur {
    /// `MUST`, printed `+`.
    Must,
    /// `SHOULD`, printed with no prefix.
    Should,
    /// `MUST_NOT`, printed `-`.
    MustNot,
}

/// The bounds of a `NumericRangeQuery`, typed as the factory that built it
/// (QI §3.5.2, §4.7): `toString` prints them with the Java type's
/// `toString`, and a `null` bound is `None`.
///
/// Oak builds `newLongRange` (LONG and DATE properties), `newDoubleRange`
/// (DOUBLE) and `newIntRange` (`:depth`); no Oak path builds a float range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NumericBounds {
    /// `NumericRangeQuery.newIntRange`.
    Int {
        /// `min`, or `None` for an open lower end.
        min: Option<i32>,
        /// `max`, or `None` for an open upper end.
        max: Option<i32>,
    },
    /// `NumericRangeQuery.newLongRange`.
    Long {
        /// `min`, or `None` for an open lower end.
        min: Option<i64>,
        /// `max`, or `None` for an open upper end.
        max: Option<i64>,
    },
    /// `NumericRangeQuery.newDoubleRange`.
    Double {
        /// `min`, or `None` for an open lower end.
        min: Option<f64>,
        /// `max`, or `None` for an open upper end.
        max: Option<f64>,
    },
}

/// What a `ConstantScoreQuery` wraps: Lucene's has either a query or a
/// filter (`search/ConstantScoreQuery.java`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ConstantScoreInner {
    /// `new ConstantScoreQuery(Query)` — Oak's LSH clauses (QI §6.6.2) and
    /// the auto-rewrite's term-list path (QI §5.6.1).
    Query(Box<Query>),
    /// `new ConstantScoreQuery(new MultiTermQueryWrapperFilter(q))` — the
    /// auto-rewrite's filter path (QI §5.6.1); the box holds `q`, a
    /// `Prefix`, `Wildcard`, `TermRange` or `NumericRange`.
    MultiTermFilter(Box<Query>),
}

/// The Lucene 4.7.2 query tree Oak builds (QI §3.5, §4.5, §4.7, §5, §6.6,
/// §6.7), every boost a Java `float`.
///
/// Each variant is the class's state, not its behaviour. The multi-term
/// variants carry no rewrite method: Oak and both parsers leave `Prefix`,
/// `Wildcard`, `TermRange`, `NumericRange` and `Regexp` on
/// `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT` and `Fuzzy` on its class default
/// (QI §4.5.6 step 20, §5.6.1), so the class decides it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Query {
    /// `TermQuery`.
    Term {
        /// The term.
        term: Term,
        /// `getBoost()`.
        boost: f32,
    },
    /// `BooleanQuery`: clauses in insertion order, which is the order every
    /// float sum over them runs in (QI §5.3.2, §5.5).
    Boolean {
        /// `(query, occur)` per `BooleanClause`, in order.
        clauses: Vec<(Query, Occur)>,
        /// `disableCoord`.
        disable_coord: bool,
        /// `minNrShouldMatch`.
        minimum_should_match: i32,
        /// `getBoost()`.
        boost: f32,
    },
    /// `PhraseQuery`: `terms[i]` at `positions[i]`, all of one field, in the
    /// order they were added (phrase idf sums in that order, QI §5.4.3).
    Phrase {
        /// The terms, in insertion order.
        terms: Vec<Term>,
        /// Each term's position, parallel to `terms`.
        positions: Vec<i32>,
        /// `slop`.
        slop: i32,
        /// `getBoost()`.
        boost: f32,
    },
    /// `MultiPhraseQuery`: `term_arrays[i]` at `positions[i]`.
    MultiPhrase {
        /// The field, `None` until the first array is added (Lucene's
        /// `null`).
        field: Option<JavaText>,
        /// One `Term[]` per position, in insertion order.
        term_arrays: Vec<Vec<Term>>,
        /// Each array's position, parallel to `term_arrays`.
        positions: Vec<i32>,
        /// `slop`.
        slop: i32,
        /// `getBoost()`.
        boost: f32,
    },
    /// `PrefixQuery`.
    Prefix {
        /// The field and the prefix bytes.
        prefix: Term,
        /// `getBoost()`.
        boost: f32,
    },
    /// `WildcardQuery`: the pattern is the term's text (`*`, `?`, `\`
    /// escapes; QI §5.6.2).
    Wildcard {
        /// The field and the pattern.
        term: Term,
        /// `getBoost()`.
        boost: f32,
    },
    /// `TermRangeQuery`: a `None` bound is Lucene's `null` (open).
    TermRange {
        /// The field.
        field: JavaText,
        /// `lowerTerm`.
        lower: Option<Vec<u8>>,
        /// `upperTerm`.
        upper: Option<Vec<u8>>,
        /// `includeLower`.
        include_lower: bool,
        /// `includeUpper`.
        include_upper: bool,
        /// `getBoost()`.
        boost: f32,
    },
    /// `NumericRangeQuery`.
    NumericRange {
        /// The field.
        field: String,
        /// `precisionStep`; Oak always uses `PRECISION_STEP_DEFAULT = 4`.
        precision_step: i32,
        /// The typed bounds.
        bounds: NumericBounds,
        /// `minInclusive`.
        min_inclusive: bool,
        /// `maxInclusive`.
        max_inclusive: bool,
        /// `getBoost()`.
        boost: f32,
    },
    /// `FuzzyQuery`.
    Fuzzy {
        /// The term.
        term: Term,
        /// `maxEdits`.
        max_edits: i32,
        /// `prefixLength`.
        prefix_length: i32,
        /// `maxExpansions` (`defaultMaxExpansions = 50` from the parsers).
        max_expansions: i32,
        /// `transpositions` (`defaultTranspositions = true` from the
        /// parsers).
        transpositions: bool,
        /// `getBoost()`.
        boost: f32,
    },
    /// `RegexpQuery` (`search/RegexpQuery.java`): the term's text is the
    /// regular expression in Lucene's own automaton syntax
    /// (`util/automaton/RegExp.java`, not `java.util.regex`), compiled with
    /// `RegExp.ALL` — the only flags either parser passes.
    ///
    /// Only a native `lucene` query reaches it, through the classic
    /// parser's `/…/` (QI §6.7). Oak's full-text path escapes every `/`
    /// before the standard parser sees it (QI §4.5.4), so that parser's
    /// `REGEXPTERM` is unreachable there (QI §4.5.5). Like the other
    /// multi-term classes it is rewritten through the multi-term hook
    /// (`CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`, over the terms the
    /// automaton accepts) and prints `field:/text/` and the boost.
    Regexp {
        /// The field and the expression.
        term: Term,
        /// `getBoost()`.
        boost: f32,
    },
    /// `MatchAllDocsQuery`.
    MatchAll {
        /// `getBoost()`.
        boost: f32,
    },
    /// `ConstantScoreQuery`.
    ConstantScore {
        /// The wrapped query or filter.
        inner: ConstantScoreInner,
        /// `getBoost()`.
        boost: f32,
    },
    /// A `mlt?` native query (QI §6.6): froe's placeholder for what
    /// `MoreLikeThisHelper.getMoreLikeThis` or
    /// `SimSearchUtils.getSimilarityQuery` builds against the reader. It is
    /// resolved into a `Boolean` before weighting and never reaches a
    /// `Weight`; with no reader (EXPLAIN) Oak builds nothing for it
    /// (QI §4.7).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "matched in production, constructed in tests")
    )]
    MoreLikeThis {
        /// The native string with `mlt?` removed (`mltQueryString`).
        query_string: String,
        /// `getBoost()`.
        boost: f32,
    },
    /// Java's `null` as a `BooleanClause`'s query, which `BooleanQuery.add`
    /// accepts and `toString` prints as `null`. Only the classic parser
    /// builds one: `QueryBuilder.createFieldQuery` over an unquoted text of
    /// several positions whose first token has position increment 0 adds
    /// its `currentQuery`, still `null`, to the first synonym group. Every
    /// search of it throws the `NullPointerException` of rewriting that
    /// clause ([`SearchError::NullPointer`]), which `loadDocs` swallows.
    Null,
}

impl Query {
    /// `getBoost()`; [`Query::Null`], which no caller reads it of, answers
    /// the default `1.0f`.
    pub(crate) fn boost(&self) -> f32 {
        match self {
            Self::Null => 1.0,
            Self::Term { boost, .. }
            | Self::Boolean { boost, .. }
            | Self::Phrase { boost, .. }
            | Self::MultiPhrase { boost, .. }
            | Self::Prefix { boost, .. }
            | Self::Wildcard { boost, .. }
            | Self::TermRange { boost, .. }
            | Self::NumericRange { boost, .. }
            | Self::Fuzzy { boost, .. }
            | Self::Regexp { boost, .. }
            | Self::MatchAll { boost }
            | Self::ConstantScore { boost, .. }
            | Self::MoreLikeThis { boost, .. } => *boost,
        }
    }
}

/// Why a search failed. Oak's `loadDocs` swallows every one of these at
/// execution (QI §5.2); EXPLAIN propagates a parse failure (QI §6.7).
#[derive(Debug)]
pub(crate) enum SearchError {
    /// Index bytes that are not a valid Lucene 4.7.2 structure.
    Corrupt(String),
    /// `BooleanQuery.TooManyClauses`: more clauses than
    /// `maxClauseCount` (QI §5.6.1).
    TooManyClauses,
    /// The `FieldCache` "Type mismatch" `IllegalStateException`: a sort
    /// field whose doc values have another type (QI §5.7.3). The text is
    /// Lucene's message.
    TypeMismatch(String),
    /// The `IllegalStateException` of a phrase over a field indexed without
    /// positions (QI §5.5.7). The text is Lucene's message.
    NoPositions(String),
    /// A query parser's `ParseException` (QI §4.5.5, §6.7). The text is the
    /// parser's message.
    Parse(String),
    /// Behaviour whose task has not landed yet; names the task.
    NotBuilt(&'static str),
    /// Input past one of froe's own bounds, refused by name (`R-query-…`)
    /// where the image's JVM would run out of stack or heap at a point
    /// froe cannot know (`SCOPE.md`); displays as `<rule>: <message>`.
    Refused {
        /// The refusal rule, `R-query-stack-depth` or `R-query-heap`.
        rule: &'static str,
        /// What was refused.
        message: String,
    },
    /// A `NullPointerException` Lucene raises on a `null` it was handed;
    /// the text says where (no message is reproduced: the JVM's helpful one
    /// is never shown, `loadDocs` swallows it).
    NullPointer(&'static str),
    /// Reading the index failed.
    Io(std::io::Error),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(detail) => write!(f, "corrupt Lucene index: {detail}"),
            Self::TooManyClauses => f.write_str("too many boolean clauses"),
            Self::TypeMismatch(message) | Self::NoPositions(message) | Self::Parse(message) => {
                f.write_str(message)
            }
            Self::NotBuilt(task) => write!(f, "not built yet: {task}"),
            Self::Refused { rule, message } => write!(f, "{rule}: {message}"),
            Self::NullPointer(_) => f.write_str("java.lang.NullPointerException"),
            Self::Io(error) => write!(f, "reading the Lucene index failed: {error}"),
        }
    }
}

impl std::error::Error for SearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for SearchError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// `TermsEnum.SeekStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeekStatus {
    /// `END`: no term at or after the target; the enum is unpositioned.
    End,
    /// `FOUND`: positioned on the target.
    Found,
    /// `NOT_FOUND`: positioned on the smallest term after the target.
    NotFound,
}

/// What a postings enum must decode: the `TermsEnum.docs` and
/// `docsAndPositions` requests the searcher and highlighters make.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PostingsFlags {
    /// `docs(liveDocs, null, FLAG_NONE)`: document ids only.
    Documents,
    /// `docs(liveDocs, null)` (`FLAG_FREQS`): ids and frequencies — what
    /// `TermWeight` asks for (QI §5.5.1). A `DOCS_ONLY` field answers
    /// frequency 1.
    Frequencies,
    /// `docsAndPositions(liveDocs, null, FLAG_NONE)`: positions too —
    /// phrases (QI §5.5.7).
    Positions,
    /// `docsAndPositions(…, FLAG_OFFSETS)`: positions and character
    /// offsets — the postings highlighter (QI §5.9).
    Offsets,
}

/// One segment as a search reads it: Lucene's `AtomicReader` with its
/// `AtomicReaderContext.docBase` (QI §5.1, §5.12).
///
/// Postings it hands out skip deleted documents, as `IndexSearcher` passes
/// the leaf's live docs as `acceptDocs`; term statistics count them
/// (QI §5.4.1).
pub(crate) trait LeafReaderView {
    /// `maxDoc()`: the segment's document count, deleted included.
    fn max_doc(&self) -> i32;
    /// `docBase`: the sum of the earlier leaves' `maxDoc`.
    fn doc_base(&self) -> i32;
    /// Whether `doc` is live (`getLiveDocs()` is `null` or has it set).
    fn is_live(&self, doc: i32) -> bool;
    /// The field's `.fnm` record, if the segment has the field.
    fn field(&self, name: &str) -> Option<&FieldInfo>;
    /// The field's terms, or `None` when it has none in this segment.
    fn terms(&self, field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError>;
    /// The field's norms, or `None` when it omits them or is absent.
    fn norms(&self, field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError>;
    /// `getNumericDocValues`.
    fn numeric_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError>;
    /// `getBinaryDocValues`.
    fn binary_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError>;
    /// `getSortedDocValues`.
    fn sorted_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError>;
    /// `getSortedSetDocValues`.
    fn sorted_set_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError>;
    /// `document(doc)`: every stored field of `doc`, in stored order.
    fn document(&self, doc: i32) -> Result<StoredDocument, SearchError>;

    /// `terms(field).iterator().seekExact(term)` then `docs` or
    /// `docsAndPositions` with `flags`: the term's postings and its
    /// `docFreq` in this leaf (deleted documents counted), or `None` when
    /// the leaf has no terms for the field or lacks the term — Lucene's
    /// `null` `TermState`.
    ///
    /// Unlike [`TermsEnum::postings`], the postings borrow the leaf rather
    /// than an enum, so a scorer can keep them (added by task 1346, whose
    /// term and phrase scorers do). The default drains them through
    /// [`Self::terms`] into memory; a reader overrides it to stream.
    fn term_postings(
        &self,
        field: &str,
        term: &[u8],
        flags: PostingsFlags,
    ) -> Result<Option<TermPostings<'_>>, SearchError> {
        let Some(mut terms) = self.terms(field)? else {
            return Ok(None);
        };
        if !terms.seek_exact(term)? {
            return Ok(None);
        }
        let doc_freq = terms.doc_freq();
        let buffered = BufferedPostings::drain(terms.postings(flags)?.as_mut(), flags)?;
        Ok(Some(TermPostings {
            doc_freq,
            postings: Box::new(buffered),
        }))
    }

    /// `getFieldInfos().fieldInfo(number)`: the field a
    /// [`StoredDocument`] entry's number names, as `StoredFieldVisitor`
    /// hands it on. Added by task 1363, whose `MoreLikeThis` reads a
    /// document's stored fields by name; the default knows no field, and a
    /// reader overrides it.
    fn field_by_number(&self, number: i32) -> Option<&FieldInfo> {
        let _ = number;
        None
    }

    /// `numDocs()`: the live documents. Added by task 1363, for
    /// `MoreLikeThis`'s `ir.numDocs()`. The default counts
    /// [`Self::is_live`]; a reader overrides it with Lucene's own
    /// `maxDoc - delCount`.
    fn num_docs(&self) -> i32 {
        let live = (0..self.max_doc()).filter(|&doc| self.is_live(doc)).count();
        i32::try_from(live).unwrap_or(i32::MAX)
    }
}

/// What [`LeafReaderView::term_postings`] answers.
pub(crate) struct TermPostings<'a> {
    /// The term's `docFreq` in the leaf, deleted documents included.
    pub(crate) doc_freq: i32,
    /// Its postings over the leaf's live documents.
    pub(crate) postings: Box<dyn Postings + 'a>,
}

/// Postings read to the end into memory: the default
/// [`LeafReaderView::term_postings`].
struct BufferedPostings {
    /// `(doc, freq, first index into positions)`, ascending.
    documents: Vec<(i32, i32, usize)>,
    /// `(position, startOffset, endOffset)` of every document, in order.
    positions: Vec<(i32, i32, i32)>,
    cost: i64,
    /// Index into `documents`; `-1` before the first.
    at: isize,
    /// The next position's index into `positions`.
    next_position: usize,
    /// The current position's offsets.
    offsets: (i32, i32),
}

impl BufferedPostings {
    fn drain(postings: &mut dyn Postings, flags: PostingsFlags) -> Result<Self, SearchError> {
        let cost = postings.cost();
        let with_positions = flags >= PostingsFlags::Positions;
        let mut documents = Vec::new();
        let mut positions = Vec::new();
        loop {
            let doc = postings.next_doc()?;
            if doc == NO_MORE_DOCS {
                break;
            }
            let freq = postings.freq();
            documents.push((doc, freq, positions.len()));
            if with_positions {
                for _ in 0..freq {
                    let position = postings.next_position()?;
                    positions.push((position, postings.start_offset(), postings.end_offset()));
                }
            }
        }
        Ok(Self {
            documents,
            positions,
            cost,
            at: -1,
            next_position: 0,
            offsets: (-1, -1),
        })
    }

    fn current(&self) -> Option<&(i32, i32, usize)> {
        usize::try_from(self.at)
            .ok()
            .and_then(|at| self.documents.get(at))
    }

    fn step(&mut self) -> i32 {
        self.at += 1;
        match self.current() {
            Some(&(doc, _, first)) => {
                self.next_position = first;
                doc
            }
            None => NO_MORE_DOCS,
        }
    }
}

impl DocIdSetIterator for BufferedPostings {
    fn doc_id(&self) -> i32 {
        if self.at < 0 {
            return -1;
        }
        self.current().map_or(NO_MORE_DOCS, |entry| entry.0)
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        Ok(self.step())
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        loop {
            let doc = self.step();
            if doc >= target {
                return Ok(doc);
            }
        }
    }

    fn cost(&self) -> i64 {
        self.cost
    }
}

impl Postings for BufferedPostings {
    fn freq(&self) -> i32 {
        self.current().map_or(0, |entry| entry.1)
    }

    fn next_position(&mut self) -> Result<i32, SearchError> {
        let Some(&(position, start, end)) = self.positions.get(self.next_position) else {
            return Err(SearchError::Corrupt(
                "more positions asked than the postings hold".to_owned(),
            ));
        };
        self.next_position += 1;
        self.offsets = (start, end);
        Ok(position)
    }

    fn start_offset(&self) -> i32 {
        self.offsets.0
    }

    fn end_offset(&self) -> i32 {
        self.offsets.1
    }
}

/// `TermsEnum` over one field of one segment, in unsigned byte order.
pub(crate) trait TermsEnum {
    /// `seekExact`: positions on `term` when present.
    fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError>;
    /// `seekCeil`: positions on the smallest term `>= term`.
    fn seek_ceil(&mut self, term: &[u8]) -> Result<SeekStatus, SearchError>;
    /// `next`: the next term's bytes, or `None` at the end.
    fn next(&mut self) -> Result<Option<&[u8]>, SearchError>;
    /// `term()`: the bytes of the term the enum is positioned on.
    fn term(&self) -> &[u8];
    /// `docFreq()` of the current term, deleted documents included.
    fn doc_freq(&self) -> i32;
    /// `totalTermFreq()` of the current term, `-1` when the field omits
    /// frequencies.
    fn total_term_freq(&self) -> i64;
    /// The current term's postings, live documents only.
    fn postings(&self, flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError>;
}

/// `DocIdSetIterator`: ascending document ids, segment-local.
pub(crate) trait DocIdSetIterator {
    /// `docID()`: `-1` before the first `next_doc`, [`NO_MORE_DOCS`] after
    /// the last.
    fn doc_id(&self) -> i32;
    /// `nextDoc()`.
    fn next_doc(&mut self) -> Result<i32, SearchError>;
    /// `advance(target)`: the first document `>= target`.
    fn advance(&mut self, target: i32) -> Result<i32, SearchError>;
    /// `cost()`: the estimate conjunctions order their sub-scorers by
    /// (QI §5.5.3).
    fn cost(&self) -> i64;
}

/// `DocsEnum` / `DocsAndPositionsEnum`.
pub(crate) trait Postings: DocIdSetIterator {
    /// `freq()` in the current document.
    fn freq(&self) -> i32;
    /// `nextPosition()`; at most `freq()` calls per document.
    fn next_position(&mut self) -> Result<i32, SearchError>;
    /// `startOffset()` of the current position, `-1` without offsets.
    fn start_offset(&self) -> i32;
    /// `endOffset()` of the current position, `-1` without offsets.
    fn end_offset(&self) -> i32;
}

/// `NumericDocValues`: norms and numeric doc values.
pub(crate) trait NumericValues {
    /// `get(doc)`; a document without a value reads `0` (QI §5.7.2).
    fn get(&self, doc: i32) -> Result<i64, SearchError>;
}

/// `BinaryDocValues`.
pub(crate) trait BinaryValues {
    /// `get(doc, result)`: the document's bytes, empty when it has none.
    fn get(&self, doc: i32) -> Result<Vec<u8>, SearchError>;
}

/// `SortedDocValues`.
pub(crate) trait SortedValues {
    /// `getOrd(doc)`: `-1` for a document without a value.
    fn ord(&self, doc: i32) -> Result<i32, SearchError>;
    /// `lookupOrd(ord)`.
    fn lookup_ord(&self, ord: i32) -> Result<Vec<u8>, SearchError>;
    /// `getValueCount()`.
    #[cfg(test)]
    fn value_count(&self) -> i32;
    /// `lookupTerm(key)`: the ordinal, or `-(insertion point) - 1`.
    #[cfg(test)]
    fn lookup_term(&self, key: &[u8]) -> Result<i32, SearchError>;
}

/// `SortedSetDocValues`: facets (QI §5.9, §6.3).
pub(crate) trait SortedSetValues {
    /// `setDocument(doc)`.
    fn set_document(&mut self, doc: i32) -> Result<(), SearchError>;
    /// `nextOrd()`: the document's ordinals ascending, then
    /// [`NO_MORE_ORDS`].
    fn next_ord(&mut self) -> Result<i64, SearchError>;
    /// `lookupOrd(ord)`.
    fn lookup_ord(&self, ord: i64) -> Result<Vec<u8>, SearchError>;
    /// `getValueCount()`.
    fn value_count(&self) -> i64;
}

/// `Scorer`: a document iterator with a score.
pub(crate) trait Scorer: DocIdSetIterator {
    /// `score()` of the current document, in Java float order.
    fn score(&mut self) -> Result<f32, SearchError>;
    /// `freq()` of the current document.
    fn freq(&self) -> i32;
}

/// `Weight`: a query bound to the searcher's statistics (QI §5.3).
pub(crate) trait Weight {
    /// `getValueForNormalization()`.
    fn value_for_normalization(&self) -> f32;
    /// `normalize(norm, topLevelBoost)`.
    fn normalize(&mut self, norm: f32, top_level_boost: f32);
    /// `scorer(context, scoreDocsInOrder, topScorer, liveDocs)`; `None`
    /// when nothing in the leaf can match.
    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        in_order: bool,
        top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError>;
    /// `scoresDocsOutOfOrder()` (QI §5.5).
    fn scores_out_of_order(&self) -> bool;
    /// `explain(context, doc)` for a segment-local `doc`.
    fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError>;
}

/// `Collector` (QI §5.5, §5.7).
///
/// Lucene's `setScorer(scorer)` hands the collector the scorer, which it
/// keeps and asks for `score()` inside `collect`. A Rust collector cannot
/// keep the `&mut` scorer the search loop drives, so `collect` receives it
/// instead (task 1348 settled this): the searcher passes the scorer it has
/// just moved to `doc`, as Lucene's `Scorer.score(Collector)` does after
/// `setScorer(this)`.
pub(crate) trait Collector {
    /// `setNextReader(context)`.
    fn set_next_reader(&mut self, leaf: &dyn LeafReaderView) -> Result<(), SearchError>;
    /// `collect(doc)` for a segment-local `doc`; `scorer` is the scorer
    /// `setScorer` would have handed over, positioned on `doc`.
    fn collect(&mut self, doc: i32, scorer: &mut dyn Scorer) -> Result<(), SearchError>;
    /// `acceptsDocsOutOfOrder()`.
    fn accepts_docs_out_of_order(&self) -> bool;
}

/// `Explanation` and `ComplexExplanation` (QI §5.8, §6.8).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Explanation {
    /// `getValue()`, printed with `Float.toString`.
    pub(crate) value: f32,
    /// `getDescription()`.
    pub(crate) description: String,
    /// `ComplexExplanation`'s match flag: `None` for a plain `Explanation`
    /// or a `null` flag, whose `isMatch()` is `0.0f < value`.
    pub(crate) matched: Option<bool>,
    /// `getDetails()`, in order.
    pub(crate) details: Vec<Explanation>,
}
