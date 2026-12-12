# Architecture — Plan 0013

## Invariants

1. **Oak is the oracle.** For a store and a statement, `froe query` returns the rows, order, columns, values, plan text and exception text Oak 1.90.0 returns to an admin session in the pinned image restarted on that store (SCOPE § Decisions). Every behaviour is implemented from a specification section and cited at its site; a behaviour no specification covers is specified first (CONTRIBUTING), never guessed.
2. **Read-only.** No lock, no file created or modified, no store mutation; safe against a running Oak.
3. **Java order and arithmetic are replayed, not approximated.** Map-record child order, Java `HashMap`/`HashSet`/`LinkedHashSet` iteration order (through `java_hash`), Lucene document order, and Java `float`/`double` evaluation in source order (QI §1, §5 preamble). A unit test that compares floats compares bits against Java-generated vectors.
4. **Errors where Oak raises them.** An exception Oak raises while iterating is raised after the same rows (QL §1.3, §13.1); an exception Oak raises before is raised before any row.
5. **Corrupt input returns errors.** No statement and no store bytes may cause a panic, an unbounded allocation, unbounded recursion or an infinite loop; nesting is bounded below the image JVM's observed overflow (`R-query-stack-depth`).
6. **One owner per file at a time.** No two tasks that can run concurrently touch the same file, and no task touches more than six. Module trees are created by small layout tasks (empty, documented modules); a file is created empty by a prerequisite only where its owner is that prerequisite's dependant. A task calls only code that exists when it starts: every cross-task call is a dependency edge.

## State

- **Durable:** none. The command reads the head (or nothing else) and writes only to standard output and standard error.
- **Transient:** the parsed statement and its alternative, per-selector filters and plans, cursors, the distinct set and sort buffer (bounded by `limitInMemory`), Lucene readers over `:data` (and `:suggest-data`), the read counter.

## Untrusted inputs

The statement (length ≤ 100 MiB as Oak, nesting ≤ the frozen depth, bind values), the store's content and index data (definitions, `:index` trees, counters, node-type registry, Lucene files — every size and count from a file is validated before allocation, every walk bounded), query-validator patterns (compiled by `regex` under its step and depth budgets), and FileDataStore directories (no symlink followed outside the root).

## Data flow

```
statement ─► [xpath::convert] ─► sql2::parse ─► engine::normalise (alternative) ─► init
   ─► per candidate: selector filters (model::filter, indexes::type_registry) ─► engine::selection
        over indexes::offered_indexes + traversal ─► cost ─► cheapest candidate
   ─► source rows: Cursor (traversal | property | node type | reference | lucene)
        ─► selector checks ─► join ─► engine::evaluate (whole WHERE)
   ─► engine::results (distinct, sort, offset, limit) | engine::union
   ─► engine::columns ─► RowSink (CLI text / JSON)            [EXPLAIN/MEASURE: engine::explain]
lucene cursor: lucene::request | lucene::fulltext (◄ search::text::standard_parser) ─► search::scoring
   (similarity, multi_term, basic, boolean, searcher: batches, searchAfter) ─► stored :path
   ─► LuceneFeature hooks (excerpt, facets, spellcheck, suggest, similar, native, explanation)
```

## Interfaces

Four tasks write these and freeze them: `lay-out-the-query-module` (1301, the public API in `query/mod.rs`), `define-the-query-model` (1306, `query/model/`), `lay-out-the-search-module` (1305, `search/api.rs`) and `lay-out-the-lucene-query-modules` (1310, `LuceneFeature`). Later owners of `model/values.rs`, `model/ast.rs` and `model/filter.rs` add behaviour (`impl` blocks, child modules) but do not change the frozen types. A task that finds a frozen type insufficient adds what it needs in a file it owns and records the gap for the review of `run-the-chain-review-and-record`; it never edits another task's file. Paths are below `crates/froe/src/`.

```rust
// query/mod.rs — the public library API (1301); `run` returns not_built until `wire-the-query-api`
pub enum Language { Sql2, Sql, XPath }
pub struct QueryRequest {
    pub statement: String, pub language: Language, pub no_literals: bool,
    pub limit: Option<i64>, pub offset: Option<i64>,
    pub bindings: Vec<(String, PropertyValue)>, pub data_store: Option<std::path::PathBuf>,
}
pub struct QueryColumns { pub column_names: Vec<String>, pub selector_names: Vec<String>,
                          pub column_selector_names: Vec<String> }
pub struct QueryRow { pub path: Option<String>, pub values: Vec<Option<PropertyValue>> }
pub trait RowSink { fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()>;
                    fn row(&mut self, row: &QueryRow) -> std::io::Result<()>; }
pub struct QueryOutcome { pub rows: u64 }
pub fn run(provider: &dyn SegmentProvider, super_root: &NodeState<'_>, request: &QueryRequest,
           sink: &mut dyn RowSink) -> Result<QueryOutcome, QueryError>;

// query/mod.rs (continued)
pub enum ErrorPhase { BeforeRows, WhileIterating }
pub struct QueryError { pub java_class: String, pub message: String,
                        pub phase: ErrorPhase, pub cause: Option<Box<QueryError>>,
                        pub refusal: Option<&'static str> /* "R-query-…" or "not-built:13NN" */ }
impl QueryError { pub(crate) fn not_built(task: &'static str) -> Self; /* … */ }
impl std::fmt::Display for QueryError // the JCR caller's text, QL §1.3

// query/model/settings.rs — QL §2.2, QE §1.2–§1.3: constants of the pinned image
pub(crate) struct Settings { limit_reads: u64, limit_in_memory: u64, fail_traversal: bool,
    full_text_comparison_without_index: bool, sql2_optimisation: bool, sql2_optimisation_2: bool,
    max_union: usize, boolean_clause_limit: usize, query_length_error_limit: usize,
    nesting_depth_limit: usize /* R-query-stack-depth */, /* every FT_OAK toggle false */ }

// query/model/values.rs
pub enum PropertyType { String, Binary, Long, Double, Date, Boolean, Name, Path,
                        Reference, WeakReference, Uri, Decimal }
pub enum Value { String(String), Long(i64), Double(f64), Decimal(JavaBigDecimal),
                 Boolean(bool), Date(String), Binary(BinaryReference), /* name/path/… as String */ }
pub struct PropertyValue { pub property_type: PropertyType, pub values: Vec<Value>, pub is_array: bool }

// query/model/ast.rs — QL §4, §8.2: plain data; Display added by render-the-ast-text
pub(crate) enum Statement { Query(Query), Union(Box<Union>) }  // + explain/measure flags
pub(crate) struct Query { columns, source: Source, constraint: Option<Constraint>,
                          orderings, distinct, options: QueryOptions, statement: String, … }
pub(crate) enum Source { Selector(Selector), Join(Box<Join>) }
pub(crate) enum Constraint { And(Vec<_>), Or(Vec<_>), Not(Box<_>), Comparison{…}, In{…},
    PropertyExistence{…}, PropertyInexistence{…}, FullTextSearch{…}, SameNode{…},
    ChildNode{…}, DescendantNode{…}, Spellcheck{…}, Suggest{…}, Similar{…}, Native{…} }
pub(crate) enum DynamicOperand { PropertyValue{…}, Length(..), NodeName(..), NodeLocalName(..),
    Path(..), Score(..), LowerCase(..), UpperCase(..), Coalesce(..), First(..) }
pub(crate) enum StaticOperand { Literal(PropertyValue), BindVariable(String), Cast{…} }
pub(crate) enum FullTextExpression { And(Vec<_>), Or(Vec<_>), Term{ property: Option<String>,
    text: String, not: bool, boost: Option<String> }, Contains{ property: Option<String>, base: Box<_> } }

// query/model/index_api.rs — NodeTypeInfo, implemented by read-node-type-sets
pub(crate) trait NodeTypeInfo { fn exists(&self, name: &str) -> bool; fn is_mixin(&self, name: &str) -> bool;
    fn supertypes(&self, name: &str) -> GenericJavaHashSet<String>;
    fn primary_subtypes(&self, name: &str) -> GenericJavaHashSet<String>;
    fn mixin_subtypes(&self, name: &str) -> GenericJavaHashSet<String>;
    fn named_single_valued_properties(&self, name: &str) -> Vec<String>; }

// query/model/filter.rs — QE §4.3 fields; behaviour added by build-selector-filters
pub(crate) enum PathRestriction { NoRestriction, Exact, Parent, DirectChildren, AllChildren }
pub(crate) struct PropertyRestriction { property_name: String, first: Option<PropertyValue>,
    first_including: bool, last: Option<PropertyValue>, last_including: bool, is_like: bool,
    list: Option<Vec<PropertyValue>>, property_type: Option<PropertyType> }
pub(crate) struct Filter { selector_name: String, node_type_name: String, matches_all_types: bool,
    primary_types: GenericJavaHashSet<String>, mixin_types: GenericJavaHashSet<String>,
    path: String, path_restriction: PathRestriction,
    property_restrictions: JavaListValuedHashMap<String, PropertyRestriction>,
    full_text_constraint: Option<FullTextExpression>, always_false: bool,
    query_statement: String, query_options: QueryOptions, preparing: bool, … }

// query/model/index_api.rs — what evaluate/columns/results see of a row
pub(crate) trait RowView { fn selector_path(&self, selector: usize) -> Option<&str>;
    fn property(&self, selector: usize, relative_path: &str) -> Result<Option<PropertyValue>, QueryError>;
    fn index_column(&self, selector: usize, column: &str) -> Option<&PropertyValue>;
    fn uses_full_text_index(&self, selector: usize) -> bool; fn node_types(&self) -> &dyn NodeTypeInfo; }

// query/model/index_api.rs — QE §5, QI §1
pub(crate) struct QueryContext<'a> { provider: &'a dyn SegmentProvider, root: NodeState<'a>,
    settings: &'a Settings, node_types: &'a dyn NodeTypeInfo, data_store: Option<&'a Path> }
pub(crate) struct OrderEntry { property_name: String, property_type: PropertyType, descending: bool }
pub(crate) struct IndexPlan { simple_cost: Option<f64> /* simple QueryIndex */,
    cost_per_execution: f64, cost_per_entry: f64, estimated_entry_count: i64,
    sort_order: Option<Vec<OrderEntry>>, plan_name: String, path_prefix: String,
    supports_path_restriction: bool, is_fulltext_index: bool, filter: Filter,
    private_data: Option<Box<dyn std::any::Any>> }
pub(crate) struct IndexRow { path: String, columns: Vec<(String, Option<PropertyValue>)> }
pub(crate) trait Cursor { fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError>;
                          fn read_count(&self) -> u64; }
pub(crate) trait QueryIndex {
    fn index_name(&self) -> &'static str; fn minimum_cost(&self) -> f64;
    fn plans(&self, filter: &Filter, sort: &[OrderEntry], cx: &QueryContext<'_>) -> Result<Vec<IndexPlan>, QueryError>;
    fn plan_description(&self, plan: &IndexPlan, cx: &QueryContext<'_>) -> Result<String, QueryError>;
    fn cost_info(&self, plan: &IndexPlan) -> String;
    fn query<'a>(&self, plan: &IndexPlan, cx: &QueryContext<'a>) -> Result<Box<dyn Cursor + 'a>, QueryError>; }

// index/lucene/search/api.rs — the Lucene 4.7.2 query tree Oak builds
pub(crate) enum Query { Term{ term: Term, boost: f32 }, Boolean{ clauses: Vec<(Query, Occur)>,
    disable_coord: bool, minimum_should_match: i32, boost: f32 }, Phrase{…}, MultiPhrase{…},
    Prefix{…}, Wildcard{…}, TermRange{…}, NumericRange{…}, Fuzzy{…}, MatchAll{ boost: f32 },
    ConstantScore{…}, MoreLikeThis{…} /* resolved before weighting */ }

// index/lucene/search/api.rs (continued)
pub(crate) enum SearchError { Corrupt(String), TooManyClauses, TypeMismatch(String),
    NoPositions(String), Parse(String), NotBuilt(&'static str), Io(std::io::Error) }
pub(crate) trait LeafReaderView { fn max_doc(&self) -> i32; fn doc_base(&self) -> i32;
    fn is_live(&self, doc: i32) -> bool; fn field(&self, name: &str) -> Option<&FieldInfo>;
    fn terms(&self, field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError>;
    fn norms(&self, field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError>;
    fn numeric_doc_values(…); fn binary_doc_values(…); fn sorted_doc_values(…);
    fn sorted_set_doc_values(…); fn document(&self, doc: i32) -> Result<StoredDocument, SearchError>; }
pub(crate) trait TermsEnum { fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError>;
    fn seek_ceil(&mut self, term: &[u8]) -> Result<SeekStatus, SearchError>;
    fn next(&mut self) -> Result<Option<&[u8]>, SearchError>; fn doc_freq(&self) -> i32;
    fn total_term_freq(&self) -> i64; fn postings(&self, flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError>; }
pub(crate) trait DocIdSetIterator { fn doc_id(&self) -> i32; fn next_doc(&mut self) -> Result<i32, SearchError>;
    fn advance(&mut self, target: i32) -> Result<i32, SearchError>; fn cost(&self) -> i64; }
pub(crate) trait Postings: DocIdSetIterator { fn freq(&self) -> i32; fn next_position(&mut self) -> Result<i32, SearchError>;
    fn start_offset(&self) -> i32; fn end_offset(&self) -> i32; }
pub(crate) trait Scorer: DocIdSetIterator { fn score(&mut self) -> Result<f32, SearchError>; fn freq(&self) -> i32; }
pub(crate) trait Weight { fn value_for_normalization(&self) -> f32; fn normalize(&mut self, norm: f32, top_level_boost: f32);
    fn scorer(&self, leaf: &dyn LeafReaderView, in_order: bool, top_scorer: bool) -> Result<Option<Box<dyn Scorer + '_>>, SearchError>;
    fn scores_out_of_order(&self) -> bool; fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError>; }
pub(crate) trait Collector { fn set_next_reader(&mut self, leaf: &dyn LeafReaderView) -> Result<(), SearchError>;
    fn set_scorer(&mut self, scorer: &mut dyn Scorer); fn collect(&mut self, doc: i32) -> Result<(), SearchError>;
    fn accepts_docs_out_of_order(&self) -> bool; }

// query/indexes/lucene/mod.rs (1310) — how the cursor reaches the auxiliary features
pub(crate) struct LuceneHit { leaf: usize, doc: i32, score: f32 }
pub(crate) trait LuceneFeature {
    fn wants(&self, filter: &Filter) -> bool;
    fn query(&self, filter: &Filter, plan: &IndexPlan, reader: &dyn LeafReaderView) -> Result<Option<Query>, QueryError>;      // similar, native
    fn virtual_rows(&self, filter: &Filter, plan: &IndexPlan, cx: &QueryContext<'_>) -> Result<Option<Vec<IndexRow>>, QueryError>; // spellcheck, suggest
    fn decorate(&self, hit: &LuceneHit, query: &Query, row: &mut IndexRow, cx: &QueryContext<'_>) -> Result<(), QueryError>;  // excerpts
    fn summarize(&self, hits: &[LuceneHit], row: &mut IndexRow) -> Result<(), QueryError>;  // facets over all matches
}
```

**Extensions recorded by task 1375.** The tasks that implemented the sketch above extended it where Oak's behaviour needed more than the frozen types held:

- `query/model/values/conversion.rs`: `pub(crate) enum Origin { Memory, Segment }`, an argument of conversion and comparison, because Oak reads an in-memory state (a literal, a bind value, a conversion's result, `*`) differently from a `SegmentPropertyState` and `PropertyValue` cannot record which it is (1319); rows and join restrictions carry it (`ResultRow`, 1333/1338).
- `query/model/ast.rs`: `Display` of the AST is Oak's `toString` (QL §9), the text of `EXPLAIN`, of the recomposed union statements and of `hashCode`/`equals` (`JavaHashed` for `Constraint` and `DynamicOperand`, 1320).
- `query/engine/evaluate/operands.rs`: `pub(crate) trait RowNodes: RowView { is_virtual_row, node_exists, node_property, node_properties, … }`, the tree reads `evaluate` needs beyond a row (1329; the driver implements it).
- `query/model/index_api.rs`: `QueryIndex::is_full_text_query_index` and `is_native_query_index` (Oak's `instanceof FulltextQueryIndex` / `NativeQueryIndex`) and `RowView::uses_native_query_index`; the driver keeps the flags per selector (V1-aggregate follow-up).
- `query/mod.rs`: `QueryError.message` is `JavaText` (exact UTF-16), with `null_message` for Java's `null` message, which `Display` prints as the bare class name (1365, UTF-16 model follow-up).
- `index/lucene/search/api.rs`: `Collector::set_scorer` is replaced by `collect(doc, &mut dyn Scorer)`, which settles the scorer's lifetime (1310's freeze).
- `query/model/values.rs`: `BinaryReference::StoredExternal { record_identifier, blob_identifier }`, an external binary read from a node with the value record that names it (`content::NodeState::property_value_records`), because a native query's text over it is Oak's `SegmentBlob.toString()`, that record's id (review follow-up 3; `tests/fixtures/query-review-1375-3/out/values.tsv`). A native query's text over a multi-valued value is the `List`'s `[e1, e2]`, not a Java array's text, in `EXPLAIN` and in execution alike (`request::native::native_units`, shared by the compatVersion 1 request). No `QueryError::not_built` call remains reachable: the only callers left map `SearchError::NotBuilt`, which only test hooks and the highlighters' `Query::MoreLikeThis` arms raise — a variant only tests construct, as `mlt?` is built into its clauses directly. The compatVersion 1 `not-built` refusals that remain are bounds, not gaps: a definition whose constructor fails in a way froe does not word, a condition over several relative parents (`MultiLuceneIndex`, never planned), and a binary stored under a full-text field name, which Oak never stores.

## Modules

Each file under `crates/froe/src/query/` and `crates/froe/src/index/lucene/search/` and the task that owns it. A file appearing under two tasks is created empty by the first, which is a prerequisite of the second (`sql1.rs`, `optimise.rs`, `fulltext/excerpt.rs`, `property/plan.rs`, `selection/explain.rs`, `request/native.rs`, `cursor/compat.rs`, `searcher/explanation.rs`, the layout tasks' children, and the three model files that gain behaviour).

| Task | Files under `crates/froe/src/` it creates or owns |
| --- | --- |
| 1301 `lay-out-the-query-module` | `query/mod.rs`, `query/model/mod.rs`, `query/language/mod.rs`, `query/engine/mod.rs`, `query/indexes/mod.rs` |
| 1305 `lay-out-the-search-module` | `index/lucene/search/mod.rs`, `index/lucene/search/api.rs`, `index/lucene/search/reader/mod.rs`, `index/lucene/search/scoring/mod.rs`, `index/lucene/search/text/mod.rs` |
| 1306 `define-the-query-model` | `query/model/mod.rs`, `query/model/settings.rs`, `query/model/values.rs`, `query/model/ast.rs`, `query/model/filter.rs`, `query/model/index_api.rs` |
| 1307 `lay-out-the-language-modules` | `query/language/mod.rs`, `query/language/sql2/mod.rs`, `query/language/xpath/mod.rs`, `query/language/fulltext/mod.rs` |
| 1308 `lay-out-the-engine-modules` | `query/engine/mod.rs`, `query/engine/evaluate/mod.rs`, `query/engine/normalise/mod.rs`, `query/engine/selection/mod.rs`, `query/engine/results/mod.rs`, `query/engine/driver/mod.rs` |
| 1309 `lay-out-the-index-modules` | `query/indexes/mod.rs`, `query/indexes/type_registry/mod.rs`, `query/indexes/traversal/mod.rs`, `query/indexes/property/mod.rs`, `query/indexes/node_type/mod.rs`, `query/indexes/lucene/mod.rs` |
| 1310 `lay-out-the-lucene-query-modules` | `query/indexes/lucene/mod.rs`, `query/indexes/lucene/planner/mod.rs`, `query/indexes/lucene/request/mod.rs`, `query/indexes/lucene/fulltext/mod.rs`, `query/indexes/lucene/cursor/mod.rs`, `query/indexes/lucene/auxiliary/mod.rs` |
| 1311 `lay-out-the-lucene-auxiliary-modules` | `query/indexes/lucene/auxiliary/mod.rs`, `query/indexes/lucene/auxiliary/excerpt.rs`, `query/indexes/lucene/auxiliary/facets.rs`, `query/indexes/lucene/auxiliary/spellcheck.rs`, `query/indexes/lucene/auxiliary/suggest.rs`, `query/indexes/lucene/auxiliary/similar/mod.rs` |
| 1312 `lay-out-the-reader-modules` | `index/lucene/search/reader/mod.rs`, `index/lucene/search/reader/segment/mod.rs`, `index/lucene/search/reader/terms/mod.rs`, `index/lucene/search/reader/doc_values/mod.rs`, `index/lucene/search/reader/view.rs` |
| 1313 `lay-out-the-scoring-modules` | `index/lucene/search/scoring/mod.rs`, `index/lucene/search/scoring/similarity/mod.rs`, `index/lucene/search/scoring/multi_term/mod.rs`, `index/lucene/search/scoring/basic/mod.rs`, `index/lucene/search/scoring/boolean/mod.rs`, `index/lucene/search/scoring/searcher/mod.rs` |
| 1314 `lay-out-the-text-modules` | `index/lucene/search/text/mod.rs`, `index/lucene/search/text/query_text/mod.rs`, `index/lucene/search/text/standard_parser/mod.rs`, `index/lucene/search/text/classic_parser/mod.rs`, `index/lucene/search/text/postings_highlight/mod.rs`, `index/lucene/search/text/fallback_highlight/mod.rs` |
| 1319 `convert-and-compare-values` | `query/model/values.rs`, `query/model/values/conversion.rs`, `query/model/values/compare.rs`, `query/model/values/decimal.rs` |
| 1320 `render-the-ast-text` | `query/model/ast.rs`, `query/model/ast/text.rs` |
| 1321 `build-selector-filters` | `query/model/filter.rs`, `query/model/filter/restrict.rs`, `query/model/filter/text.rs` |
| 1322 `parse-sql2` | `query/language/sql2/mod.rs`, `query/language/sql2/lexer.rs`, `query/language/sql2/parser.rs`, `query/language/sql2/operands.rs`, `query/language/sql2/sql1.rs` |
| 1323 `parse-sql1` | `query/language/sql2/sql1.rs` |
| 1324 `convert-xpath-to-sql2` | `query/language/xpath/mod.rs`, `query/language/xpath/tokenizer.rs`, `query/language/xpath/parser.rs`, `query/language/xpath/render.rs`, `query/language/xpath/iso9075.rs`, `query/language/xpath/optimise.rs` |
| 1325 `optimise-xpath-statements` | `query/language/xpath/optimise.rs` |
| 1326 `parse-full-text-and-like` | `query/language/fulltext/mod.rs`, `query/language/fulltext/parser.rs`, `query/language/fulltext/like.rs`, `query/language/fulltext/excerpt.rs` |
| 1327 `provide-simple-excerpts` | `query/language/fulltext/excerpt.rs` |
| 1328 `read-node-type-sets` | `query/indexes/type_registry/mod.rs` |
| 1329 `evaluate-constraints-per-row` | `query/engine/evaluate/mod.rs`, `query/engine/evaluate/operands.rs`, `query/engine/evaluate/joins.rs` |
| 1330 `normalise-and-build-alternatives` | `query/engine/normalise/mod.rs`, `query/engine/normalise/union_conversion.rs` |
| 1331 `traverse-the-tree` | `query/indexes/traversal/mod.rs`, `query/indexes/traversal/cursor.rs` |
| 1332 `select-plans-and-order-joins` | `query/engine/selection/mod.rs`, `query/engine/selection/join.rs`, `query/engine/selection/explain.rs` |
| 1333 `sort-distinct-page-and-merge-unions` | `query/engine/results/mod.rs`, `query/engine/results/sort.rs`, `query/engine/results/distinct.rs`, `query/engine/results/union.rs`, `query/engine/results/facet_merge.rs` |
| 1334 `explain-and-measure` | `query/engine/selection/explain.rs` |
| 1335 `walk-property-index-entries` | `query/indexes/property/mod.rs`, `query/indexes/property/mirror.rs`, `query/indexes/property/unique.rs`, `query/indexes/property/counting.rs`, `query/indexes/property/plan.rs` |
| 1336 `plan-the-property-index` | `query/indexes/property/plan.rs`, `query/indexes/property/plan/text.rs` |
| 1337 `answer-node-type-and-reference-indexes` | `query/indexes/node_type/mod.rs`, `query/indexes/node_type/reference.rs` |
| 1338 `run-the-engine` | `query/engine/driver/mod.rs`, `query/engine/driver/selector.rs`, `query/engine/driver/columns.rs`, `query/engine/driver/validator.rs`, `query/engine/driver/tests.rs` |
| 1339 `open-lucene-segments-for-search` | `index/lucene/search/reader/segment/mod.rs`, `index/lucene/search/reader/segment/field_infos.rs`, `index/lucene/search/reader/segment/live_documents.rs`, `index/lucene/search/reader/segment/stored_fields.rs` |
| 1340 `read-terms-and-postings` | `index/lucene/search/reader/terms/mod.rs`, `index/lucene/search/reader/terms/block_tree.rs`, `index/lucene/search/reader/terms/postings.rs`, `index/lucene/search/reader/terms/tests.rs` |
| 1341 `read-norms-and-doc-values` | `index/lucene/search/reader/doc_values/mod.rs`, `index/lucene/search/reader/doc_values/norms.rs`, `index/lucene/search/reader/doc_values/numeric.rs`, `index/lucene/search/reader/doc_values/sorted.rs`, `index/lucene/search/reader/doc_values/tests.rs` |
| 1342 `assemble-the-leaf-reader` | `index/lucene/search/reader/view.rs`, `index/lucene/search/reader/view/tests.rs` |
| 1343 `render-and-rewrite-lucene-queries` | `index/lucene/search/text/query_text/mod.rs`, `index/lucene/search/text/query_text/to_string.rs`, `index/lucene/search/text/query_text/rewrite.rs` |
| 1344 `compute-default-similarity` | `index/lucene/search/scoring/similarity/mod.rs`, `index/lucene/search/scoring/similarity/normalization.rs` |
| 1345 `rewrite-multi-term-queries` | `index/lucene/search/scoring/multi_term/mod.rs`, `index/lucene/search/scoring/multi_term/automaton.rs`, `index/lucene/search/scoring/multi_term/levenshtein.rs`, `index/lucene/search/scoring/multi_term/numeric_range.rs`, `index/lucene/search/scoring/multi_term/rewrite.rs` |
| 1346 `score-terms-phrases-and-conjunctions` | `index/lucene/search/scoring/basic/mod.rs`, `index/lucene/search/scoring/basic/term.rs`, `index/lucene/search/scoring/basic/phrase.rs`, `index/lucene/search/scoring/basic/conjunction.rs`, `index/lucene/search/scoring/basic/constant.rs` |
| 1347 `score-boolean-queries` | `index/lucene/search/scoring/boolean/mod.rs`, `index/lucene/search/scoring/boolean/bs1.rs`, `index/lucene/search/scoring/boolean/bs2.rs`, `index/lucene/search/scoring/boolean/disjunction.rs`, `index/lucene/search/scoring/boolean/required.rs` |
| 1348 `collect-sort-and-page-hits` | `index/lucene/search/scoring/searcher/mod.rs`, `index/lucene/search/scoring/searcher/collector.rs`, `index/lucene/search/scoring/searcher/comparator.rs`, `index/lucene/search/scoring/searcher/explanation.rs` |
| 1349 `explain-lucene-scores` | `index/lucene/search/scoring/searcher/explanation.rs` |
| 1350 `port-the-standard-query-parser` | `index/lucene/search/text/standard_parser/mod.rs`, `index/lucene/search/text/standard_parser/syntax.rs`, `index/lucene/search/text/standard_parser/processors.rs`, `index/lucene/search/text/standard_parser/builders.rs` |
| 1351 `port-the-classic-query-parser` | `index/lucene/search/text/classic_parser/mod.rs`, `index/lucene/search/text/classic_parser/grammar.rs`, `index/lucene/search/text/classic_parser/build.rs` |
| 1352 `highlight-with-postings` | `index/lucene/search/text/postings_highlight/mod.rs`, `index/lucene/search/text/postings_highlight/break_iterator.rs`, `index/lucene/search/text/postings_highlight/passage_scorer.rs` |
| 1353 `highlight-with-weighted-spans` | `index/lucene/search/text/fallback_highlight/mod.rs`, `index/lucene/search/text/fallback_highlight/span_extractor.rs`, `index/lucene/search/text/fallback_highlight/memory_index.rs` |
| 1354 `plan-lucene-indexes` | `query/indexes/lucene/planner/mod.rs`, `query/indexes/lucene/planner/statistics.rs`, `query/indexes/lucene/planner/cost.rs`, `query/indexes/lucene/planner/text.rs` |
| 1355 `build-lucene-property-queries` | `query/indexes/lucene/request/mod.rs`, `query/indexes/lucene/request/clauses.rs`, `query/indexes/lucene/request/sort.rs`, `query/indexes/lucene/request/native.rs` |
| 1356 `build-full-text-lucene-queries` | `query/indexes/lucene/fulltext/mod.rs`, `query/indexes/lucene/fulltext/field_names.rs`, `query/indexes/lucene/fulltext/token_to_query.rs` |
| 1357 `page-lucene-results` | `query/indexes/lucene/cursor/mod.rs`, `query/indexes/lucene/cursor/batches.rs`, `query/indexes/lucene/cursor/hybrid.rs`, `query/indexes/lucene/cursor/compat.rs` |
| 1358 `answer-compatibility-version-one` | `query/indexes/lucene/cursor/compat.rs` |
| 1359 `return-lucene-excerpts` | `query/indexes/lucene/auxiliary/excerpt.rs` |
| 1360 `count-facets` | `query/indexes/lucene/auxiliary/facets.rs` |
| 1361 `answer-spellcheck` | `query/indexes/lucene/auxiliary/spellcheck.rs` |
| 1362 `answer-suggest` | `query/indexes/lucene/auxiliary/suggest.rs` |
| 1363 `find-similar-nodes` | `query/indexes/lucene/auxiliary/similar/mod.rs`, `query/indexes/lucene/auxiliary/similar/vectors.rs` |
| 1364 `answer-native-queries` | `query/indexes/lucene/request/native.rs` |
| 1365 `wire-the-query-api` | `query/mod.rs`, `query/indexes/mod.rs` |

Outside the tree: `java_hash` (1302); `index/{path_filter, value_pattern, definition}.rs` and `index/counter/mod.rs` (1303); `index/lucene/directory.rs` (`read-index-files-from-a-data-store`); `index/lucene/term_lookup*` (1339); the CLI (1366) and its docs (1367); Java vector generators under `crates/froe-cli/tests/interop/judge/` and their fixtures (1344, 1348, 1349, 1352); the interop `query/` module (1315 probe, 1316 fixtures, 1317 phase layout, 1318 open questions, 1368–1372 phases); the chain, script and `docs/interop.md` (1373).

## Task graph

Waves are the longest-path depth from a task with no prerequisites; a wave is a lower bound on when a task can start, not a barrier — a task starts when its own prerequisites land. `◄` lists a task's direct prerequisites.

| Wave | Width | Tasks (number: prerequisites) |
| --- | --- | --- |
| 0 | 6 | 1301; 1302; 1303; 1304; 1305; 1315 |
| 1 | 10 | 1306 ◄ 1301,1302; 1307 ◄ 1301; 1308 ◄ 1301; 1309 ◄ 1301; 1312 ◄ 1305; 1313 ◄ 1305; 1314 ◄ 1305; 1316 ◄ 1315; 1317 ◄ 1315; 1366 ◄ 1301 |
| 2 | 10 | 1310 ◄ 1309,1306,1305; 1318 ◄ 1316; 1324 ◄ 1307,1306; 1326 ◄ 1307,1306; 1328 ◄ 1309,1306; 1335 ◄ 1309,1306,1303; 1339 ◄ 1312; 1343 ◄ 1314; 1344 ◄ 1313; 1367 ◄ 1366 |
| 3 | 10 | 1311 ◄ 1310; 1319 ◄ 1306,1318; 1325 ◄ 1324; 1327 ◄ 1326,1318; 1340 ◄ 1339; 1341 ◄ 1339; 1347 ◄ 1344; 1350 ◄ 1343; 1351 ◄ 1343,1318; 1353 ◄ 1343 |
| 4 | 6 | 1320 ◄ 1319; 1321 ◄ 1319; 1329 ◄ 1308,1319,1326; 1333 ◄ 1308,1319; 1342 ◄ 1340,1341; 1345 ◄ 1313,1340 |
| 5 | 9 | 1322 ◄ 1307,1320; 1331 ◄ 1309,1303,1321; 1336 ◄ 1335,1321; 1337 ◄ 1335,1321,1328; 1346 ◄ 1344,1342; 1352 ◄ 1314,1342; 1354 ◄ 1310,1303,1321,1342; 1355 ◄ 1310,1321,1343; 1362 ◄ 1311,1342 |
| 6 | 7 | 1323 ◄ 1322; 1330 ◄ 1308,1322; 1332 ◄ 1329,1331; 1348 ◄ 1345,1346,1347; 1356 ◄ 1326,1350,1355; 1359 ◄ 1311,1352,1353; 1364 ◄ 1351,1355 |
| 7 | 5 | 1334 ◄ 1332,1320; 1349 ◄ 1348; 1360 ◄ 1311,1348; 1361 ◄ 1311,1348; 1363 ◄ 1311,1348 |
| 8 | 2 | 1338 ◄ 1325,1323,1330,1334,1333,1336,1337,1327; 1357 ◄ 1335,1349,1354,1356 |
| 9 | 1 | 1358 ◄ 1357 |
| 10 | 1 | 1365 ◄ 1338,1358,1359,1360,1361,1362,1363,1364,1304 |
| 11 | 5 | 1368 ◄ 1365,1366,1317; 1369 ◄ 1365,1366,1317; 1370 ◄ 1365,1366,1317; 1371 ◄ 1365,1366,1317; 1372 ◄ 1365,1366,1317 |
| 12 | 1 | 1373 ◄ 1368,1369,1370,1371,1372 |
| 13 | 1 | 1374 ◄ 1373 |
| 14 | 1 | 1375 ◄ 1374 |

The critical path runs through the Lucene search stack: 1305 → 1312 → 1339 → 1340 → 1342 → 1346 → 1348 → 1349 → 1357 → 1358 → 1365 → phases → 1373 → 1374 → 1375. The language, engine and property-index tracks finish by wave 8 (`run-the-engine`), and the interop probe, fixtures and open questions (1315–1318) run beside the foundation so every implementing task that needs an observed answer has it by wave 2.

## Feasibility

Every task's preflight check is the plan's `baseline-build` (`cargo +stable build --workspace --all-features` at the base revision); the witnesses are the existing sources a task extends and the prerequisites it builds on. Tasks marked "hand-run generator" in their steps (1344, 1348, 1349, 1352) and every interop task (1315–1318, 1368–1373) need podman and the pinned image, as plans 0009 and 0010's generators did.

| task | constraints and sources | compatibility witness | preflight check |
| --- | --- | --- | --- |
| lay-out-the-query-module | QL §1.3, QL §1.3.; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/lib.rs` | baseline-build |
| hash-any-key-in-java-order | QL §15, QE §2.2; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/java_hash.rs` | baseline-build |
| expose-index-planning-helpers | QI §9.1, QI §2.2, QE §5.6, QI §2.7, QI §2; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/index/path_filter.rs`, `crates/froe/src/index/value_pattern.rs`, `crates/froe/src/index/counter/mod.rs`, `crates/froe/src/index/definition.rs` | baseline-build |
| read-index-files-from-a-data-store | ARCHITECTURE.md § Interfaces and § Modules; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/index/lucene/directory.rs` | baseline-build |
| lay-out-the-search-module | QI §4.7; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/index/lucene/mod.rs` | baseline-build |
| define-the-query-model | QL §2.2, QE §1.2–§1.3, QL §4, QL §8.2, QE §4.3; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-query-module`, `hash-any-key-in-java-order` | baseline-build |
| lay-out-the-language-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-query-module` | baseline-build |
| lay-out-the-engine-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-query-module` | baseline-build |
| lay-out-the-index-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-query-module` | baseline-build |
| lay-out-the-lucene-query-modules | QI §6.1; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-index-modules`, `define-the-query-model`, `lay-out-the-search-module` | baseline-build |
| lay-out-the-lucene-auxiliary-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-query-modules` | baseline-build |
| lay-out-the-reader-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-search-module` | baseline-build |
| lay-out-the-scoring-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-search-module` | baseline-build |
| lay-out-the-text-modules | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-search-module` | baseline-build |
| extend-the-query-probe | QL §14; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe-cli/tests/interop/main.rs` | baseline-build |
| build-the-query-fixtures | QL §14, QE §14, QI §8.1–§8.5, QI §8.4; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `extend-the-query-probe` | baseline-build |
| lay-out-the-query-phases | ARCHITECTURE.md § Interfaces and § Modules; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `extend-the-query-probe` | baseline-build |
| settle-the-open-questions-against-oak | QI §7; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `docs/analysis/query-languages.md`, `docs/analysis/query-engine.md`, `docs/analysis/query-indexes.md`; builds on `build-the-query-fixtures` | baseline-build |
| convert-and-compare-values | QL §11.2–§11.3, QL §4.9, QL §11.2, QE §7.2, QL §14; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `define-the-query-model`, `settle-the-open-questions-against-oak` | baseline-build |
| render-the-ast-text | QL §9, QE §2.2; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `convert-and-compare-values` | baseline-build |
| build-selector-filters | QE §4.3, QI §6.1, QE §4.3.; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `convert-and-compare-values` | baseline-build |
| parse-sql2 | QL §3–§5, QL §3, QL §4, QL §1.2, QL §5; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-language-modules`, `render-the-ast-text` | baseline-build |
| parse-sql1 | QL §6; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `parse-sql2` | baseline-build |
| convert-xpath-to-sql2 | QL §7.1–§7.7, QL §15, QL §7.1–§7.2, QL §7.3–§7.7, QL §7.9; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-language-modules`, `define-the-query-model` | baseline-build |
| optimise-xpath-statements | QL §7.8, QL §7.8.1–§7.8.4.; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `convert-xpath-to-sql2` | baseline-build |
| parse-full-text-and-like | QL §8, QI §4.2, QL §8.2, QL §8.5, QL §8.3; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-language-modules`, `define-the-query-model` | baseline-build |
| provide-simple-excerpts | QL §12.8; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `parse-full-text-and-like`, `settle-the-open-questions-against-oak` | baseline-build |
| read-node-type-sets | QE §4.1, QI §2.5, QL §4.3; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-index-modules`, `define-the-query-model` | baseline-build |
| evaluate-constraints-per-row | QL §11.4, QE §3.3, QE §8.2, QL §14; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-engine-modules`, `convert-and-compare-values`, `parse-full-text-and-like` | baseline-build |
| normalise-and-build-alternatives | QL §10, QE §2.2, QL §10.2; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-engine-modules`, `parse-sql2` | baseline-build |
| traverse-the-tree | QE §6.1, QL §13.2, QE §5.6, QE §14; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-index-modules`, `expose-index-planning-helpers`, `build-selector-filters` | baseline-build |
| select-plans-and-order-joins | QE §5, QE §3.2, QE §5.1–§5.5, QE §8.1, QE §14; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `evaluate-constraints-per-row`, `traverse-the-tree` | baseline-build |
| sort-distinct-page-and-merge-unions | QE §7, QL §12.1–§12.4, QE §7.5–§7.6, QL §12.4, QI §8.5; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-engine-modules`, `convert-and-compare-values` | baseline-build |
| explain-and-measure | QE §10, QL §12.5, QE §10.1–§10.2, QE §10.1; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `select-plans-and-order-joins`, `render-the-ast-text` | baseline-build |
| walk-property-index-entries | QI §2.3–§2.4, QI §2.3.1–§2.3.2, QI §2.3.3, QI §2.4, QI §8.1; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-index-modules`, `define-the-query-model`, `expose-index-planning-helpers` | baseline-build |
| plan-the-property-index | QI §2.2, QE §6.2, QI §2.2.1–§2.2.2, QI §2.2.3, QI §2.2.5; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `walk-property-index-entries`, `build-selector-filters` | baseline-build |
| answer-node-type-and-reference-indexes | QI §2.5, QE §6.3, QI §2.6, QE §6.4, QI §8.1; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `walk-property-index-entries`, `build-selector-filters`, `read-node-type-sets` | baseline-build |
| run-the-engine | QL §1–§2, QE §0–§4.5, QE §2, QE §4.1–§4.5, QL §12.2; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `optimise-xpath-statements`, `parse-sql1`, `normalise-and-build-alternatives`, `explain-and-measure`, `sort-distinct-page-and-merge-unions`, `plan-the-property-index`, `answer-node-type-and-reference-indexes`, `provide-simple-excerpts` | baseline-build |
| open-lucene-segments-for-search | QI §5.13, QI §5.1; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe/src/index/lucene/term_lookup.rs`, `crates/froe/src/index/lucene/term_lookup/compressed.rs`; builds on `lay-out-the-reader-modules` | baseline-build |
| read-terms-and-postings | QI §5.13; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `open-lucene-segments-for-search` | baseline-build |
| read-norms-and-doc-values | QI §5.13; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `open-lucene-segments-for-search` | baseline-build |
| assemble-the-leaf-reader | ARCHITECTURE.md § Interfaces and § Modules; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `read-terms-and-postings`, `read-norms-and-doc-values` | baseline-build |
| render-and-rewrite-lucene-queries | QI §4.7, QI §5.3.1, QI §4.7–§4.8.; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-text-modules` | baseline-build |
| compute-default-similarity | QI §5.3–§5.4, QI §5.3.2; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-scoring-modules` | baseline-build |
| rewrite-multi-term-queries | QI §5.6, QI §8.4; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-scoring-modules`, `read-terms-and-postings` | baseline-build |
| score-terms-phrases-and-conjunctions | QI §5.5.1; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `compute-default-similarity`, `assemble-the-leaf-reader` | baseline-build |
| score-boolean-queries | QI §5.5.2; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `compute-default-similarity` | baseline-build |
| collect-sort-and-page-hits | QI §5.1–§5.3, QI §5.7.3; ≤ 6 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `rewrite-multi-term-queries`, `score-terms-phrases-and-conjunctions`, `score-boolean-queries` | baseline-build |
| explain-lucene-scores | QI §5.8; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `collect-sort-and-page-hits` | baseline-build |
| port-the-standard-query-parser | QI §4.5.2, QI §4.8, QI §8.3; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `render-and-rewrite-lucene-queries` | baseline-build |
| port-the-classic-query-parser | QI §6.7; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `render-and-rewrite-lucene-queries`, `settle-the-open-questions-against-oak` | baseline-build |
| highlight-with-postings | QI §6.2.2, QI §8.5; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-text-modules`, `assemble-the-leaf-reader` | baseline-build |
| highlight-with-weighted-spans | QI §6.2.2, QI §8.5; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `render-and-rewrite-lucene-queries` | baseline-build |
| plan-lucene-indexes | QI §3.1–§3.4, QE §6.5.1–§6.5.3, QI §8.2; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-query-modules`, `expose-index-planning-helpers`, `build-selector-filters`, `assemble-the-leaf-reader` | baseline-build |
| build-lucene-property-queries | QI §3.5, QI §3.5.1, QI §3.5.2–§3.5.4, QI §3.6.1, QI §8.2; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-query-modules`, `build-selector-filters`, `render-and-rewrite-lucene-queries` | baseline-build |
| build-full-text-lucene-queries | QI §4.3–§4.5.4, QI §4.3, QI §4.4, QI §4.5.1–§4.5.4, QI §8.3; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `parse-full-text-and-like`, `port-the-standard-query-parser`, `build-lucene-property-queries` | baseline-build |
| page-lucene-results | QI §3.6–§3.7, QE §6.5.5, QI §3.7, QI §3.6.2–§3.6.3, QI §8.2; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `walk-property-index-entries`, `explain-lucene-scores`, `plan-lucene-indexes`, `build-full-text-lucene-queries` | baseline-build |
| answer-compatibility-version-one | QI §3.9, QE §6.6, QI §8.2; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `page-lucene-results` | baseline-build |
| return-lucene-excerpts | QI §6.2, QI §6.2.2, QI §8.5; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-auxiliary-modules`, `highlight-with-postings`, `highlight-with-weighted-spans` | baseline-build |
| count-facets | QI §6.3, QI §6.3.1, QI §6.3.2–§6.3.3, QI §8.5; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-auxiliary-modules`, `collect-sort-and-page-hits` | baseline-build |
| answer-spellcheck | QI §6.4, QI §8.5, QE §14; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-auxiliary-modules`, `collect-sort-and-page-hits` | baseline-build |
| answer-suggest | QI §6.5, QI §8.5; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-auxiliary-modules`, `assemble-the-leaf-reader` | baseline-build |
| find-similar-nodes | QI §6.6, QI §6.6.1, QI §6.6.2, QI §8.5; ≤ 2 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `lay-out-the-lucene-auxiliary-modules`, `collect-sort-and-page-hits` | baseline-build |
| answer-native-queries | QI §6.7, QI §8.5; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `port-the-classic-query-parser`, `build-lucene-property-queries` | baseline-build |
| wire-the-query-api | QE §1.1, QL §14, QE §14; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `run-the-engine`, `answer-compatibility-version-one`, `return-lucene-excerpts`, `count-facets`, `answer-spellcheck`, `answer-suggest`, `find-similar-nodes`, `answer-native-queries`, `read-index-files-from-a-data-store` | baseline-build |
| expose-the-query-command | ARCHITECTURE.md § Interfaces and § Modules; ≤ 5 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe-cli/src/command_line.rs`, `crates/froe-cli/src/main.rs`; builds on `lay-out-the-query-module` | baseline-build |
| document-the-query-command | ARCHITECTURE.md § Interfaces and § Modules; ≤ 4 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `docs/cli-output.md`, `docs/oak-segment-tar-feature-map.md`, `README.md`; builds on `expose-the-query-command` | baseline-build |
| prove-the-languages-against-oak | QL §14; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `wire-the-query-api`, `expose-the-query-command`, `lay-out-the-query-phases` | baseline-build |
| prove-the-engine-and-property-indexes | QE §14, QI §8.1; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `wire-the-query-api`, `expose-the-query-command`, `lay-out-the-query-phases` | baseline-build |
| prove-lucene-planning-and-full-text | QI §8.2; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `wire-the-query-api`, `expose-the-query-command`, `lay-out-the-query-phases` | baseline-build |
| prove-lucene-scoring | QI §8.4; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `wire-the-query-api`, `expose-the-query-command`, `lay-out-the-query-phases` | baseline-build |
| prove-the-auxiliary-features | QI §8.5; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | builds on `wire-the-query-api`, `expose-the-query-command`, `lay-out-the-query-phases` | baseline-build |
| chain-the-query-phases | ARCHITECTURE.md § Interfaces and § Modules; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `crates/froe-cli/tests/interop/phase_recovery.rs`, `scripts/interop-fixture.sh`, `docs/interop.md`; builds on `prove-the-languages-against-oak`, `prove-the-engine-and-property-indexes`, `prove-lucene-planning-and-full-text`, `prove-lucene-scoring`, `prove-the-auxiliary-features` | baseline-build |
| neutralize-every-query-guard | ARCHITECTURE.md § Interfaces and § Modules; ≤ 1 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `docs/plans/0013-oak-exact-query/ARCHITECTURE.md`; builds on `chain-the-query-phases` | baseline-build |
| run-the-chain-review-and-record | ARCHITECTURE.md § Interfaces and § Modules; ≤ 3 owned files; Rust 2024, workspace lints, 1000-line file gate | extends existing `docs/plans/STATUS.md`, `docs/plans/0013-oak-exact-query/STATUS.md`, `docs/plans/0013-oak-exact-query/ARCHITECTURE.md`; builds on `neutralize-every-query-guard` | baseline-build |

## Safety case

The command is read-only: it opens the store as `froe summary` does (no lock, no manifest, no file created) and its only outputs are standard output and standard error, so no mutation table, cutpoint or recovery argument applies (CONTRIBUTING's "read-only format interpretation" path: Oak evidence, independent fixtures, portability). What remains is bounded behaviour on hostile input and fidelity, held by these guards; task 1374 neutralizes each once and records the observed failure.

### Guards

Task 1374 neutralized each guard once in a separate clone of the worktree, with its own target directory. For each guard it changed only that guard's code, ran only that guard's regression, and copied the changed file back so the clone matched the worktree again. Where the first regression stayed green, the regression was strengthened in the guard's module and the guard was neutralized again. The table records both outcomes. The `file:line` positions are those of the run.

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |
| `froe query` opens read-only and takes no lock (`froe-cli` `query.rs` `answer`) | `query_cli_tests::a_query_creates_no_file_and_takes_no_lock` (`expose-the-query-command`) | Inserted `let _writer = froe::writer::store_writer::WritableRepository::open(&command_line.repository)?;` before `Repository::open` | `query_cli_tests.rs:456:5` `assertion left == right failed`: the store's `DirectorySnapshot` changed |
| The CLI answers on the sized query thread (`froe-cli` `query.rs` `run_query`) | `query_image_probe_tests::the_deepest_or_chain_answers_on_the_query_thread`, a 3999-operator `OR` chain (added by 1374) | `if true { return answer(command_line); }` at the start of `run_query`, so the query runs on the calling thread | `query_image_probe_tests.rs:302:30` `an exit code`: the CLI was killed by a signal (stack overflow). The baseline passes in about 6 s |
| Query thread stack `froe::query::STACK_SIZE` = 128 MiB (`froe-cli` `query.rs`, the engine tests' query thread) | `query_image_probe_tests::the_deepest_or_chain_answers_on_the_query_thread`; `query::engine::driver::tests::deep::a_3999_operator_or_chain_answers` (ignored, 86 s) | `STACK_SIZE = 8 * 1024 * 1024` | CLI test: `query_image_probe_tests.rs:302:30` `an exit code`. Ignored test (`--ignored`): `thread 'froe-query-test' has overflowed its stack`. The non-ignored `deep::` tests pass on 8 MiB |
| Normalising thread stack `normalise::STACK_SIZE` (`engine::normalise` `on_sized_thread`) | `query::engine::normalise::tests::every_vector_normalises_as_oak` | `STACK_SIZE = 2 * 1024 * 1024` | `thread 'froe-normalise' has overflowed its stack` during `every_vector_normalises_as_oak` (serial run) |
| Statement length limit, QL §1.2 (`language::sql2::check_query_length`, reached from `engine::driver`) | `query::engine::driver::tests::an_overlong_statement_is_refused_as_oak_refuses_it` (`run-the-engine`) | `if length > …` → `if false && length > …` | `driver/tests.rs:107:31` `Oak throws: QueryOutcome { rows: 0 }` |
| SQL-2 nesting bound `R-query-stack-depth` (`language::sql2` parser `enter`) | `query::language::sql2::tests::deep_nesting_is_refused_by_name` (`parse-sql2`) | `if self.depth > self.nesting_limit` → `if false && …` | `sql2/tests.rs:355:33` `refused: Query(…)`: the 501-deep statement parsed |
| SQL-2 chain bound `CHAIN_DEPTH_LIMIT` = 3999 (`language::sql2` parser `combine`, `not`, `joins`) | `query::language::sql2::tests::long_and_or_chains_are_answered_to_the_measured_length` (join chain added by 1374) | All three checks → `false && …` | `sql2/tests.rs:443:73` `called Result::unwrap_err() on an Ok value`. `deep_nesting_is_refused_by_name` also overflowed its stack |
| SQL-2 join chain, the `joins` site alone | same | `joins` check only → `false && …` | Before strengthening: the sql2 tests passed. After the 3999/4000-join case: `sql2/tests.rs:458:59` `unwrap_err() on an Ok value` |
| SQL-2 union bound `UNION_LIMIT` = 499 (`language::sql2` parser) | `query::language::sql2::tests::union_chains_are_bounded` | `unions > UNION_LIMIT` → `false && …` | `sql2/tests.rs:413:49` `unwrap_err() on an Ok value` |
| XPath parse depth (`language::xpath` parser `enter`) | `query::language::xpath::limits::tests::deep_nesting_is_refused_by_name` (`convert-xpath-to-sql2`) | `self.depth > self.limits.parse_depth` → `false && …` | `limits.rs:79:42` `refused: [115, 101, …]` |
| XPath tree depth 250, conditions (`language::xpath` `checked`) | same | `expr.depth > tree_depth` → `false && …` | `limits.rs:106:82` `unwrap_err() on an Ok value` |
| XPath tree depth, path unions (`language::xpath` `checked_statement`) | `query::language::xpath::limits::tests::path_unions_are_capped_by_count` | `union_depth.max(unions) >= tree_depth` → `false && …` | `limits.rs:79:42` `refused: […]` |
| XPath optimiser `and` depth (`language::xpath::optimise`) | `query::language::xpath::optimise::tests::trees_the_split_builds_are_depth_bounded` | `and.depth > self.limits.tree_depth` → `false && …` | `optimise.rs:806:55` `refused: […]` |
| XPath optimiser union depth (`language::xpath::optimise`) | `query::language::xpath::optimise::tests::past_max_union_members_the_statement_stays_whole` (the `pairs(7)`/`pairs(8)` case was added by 1374) | `result.union_depth >= limits.tree_depth` → `false && …` | Before strengthening: passed. After: `optimise.rs:813:60` `refused: […]` (`pairs(8)` converted) |
| XPath converted size `CONVERTED_UNITS_LIMIT` (`language::xpath` parser `checked_statement`; `xpath::mod` `optimised.units`, `out.len()`) | `query::language::xpath::limits::tests::the_converted_text_is_bounded_by_size`; `query::language::xpath::optimise::tests::the_split_text_is_size_bounded` | Each of the three checks alone; then all three | Each alone: passed, because the three are layered and any one refuses. All three: `limits.rs:165:80` and `optimise.rs:806:55` `refused: […]` |
| Full-text JSON nesting (`language::fulltext` `validate_container`) | `query::language::fulltext::tests::deep_nesting_is_refused_by_name` (`parse-full-text-and-like`) | `depth > depth_limit` → `false && …` | `fulltext/mod.rs:464:66` `refused: "q"` |
| Standard parser nesting (`text::standard_parser::syntax`) | `index::lucene::search::text::standard_parser::tests::deep_nesting_is_refused_by_name` (`port-the-standard-query-parser`) | `self.depth > self.nesting_limit` → `false && …` | `standard_parser/tests.rs:363:67` `past the bound: Term {…}` |
| Full-text query nesting refused by name (`query::indexes::lucene::fulltext::token_to_query` `parse_error`) | `query::indexes::lucene::fulltext::tests::nesting_past_the_bound_is_refused_by_name` | `TooDeep` mapped to `QueryError::new("java.lang.StackOverflowError", …)` instead of the refusal | `lucene/fulltext/mod.rs:821:9` `assertion left == right failed`: left `None`, right `Some("R-query-stack-depth")` |
| Classic parser nesting (`text::classic_parser::grammar`) | `index::lucene::search::text::classic_parser::tests::deep_nesting_is_refused_by_name` (`port-the-classic-query-parser`) | `self.depth > self.nesting_limit` → `false && …` | `classic_parser/tests.rs:354:54` `past the bound: Boolean {…}` |
| Lucene `RegExp` nesting `MAX_NESTING` = 200 (`scoring::multi_term::regexp`) | `index::lucene::search::scoring::multi_term::regexp::tests::nesting_past_the_bound_is_refused` | Both `MAX_NESTING` checks → `false && …` | `regexp.rs:790:9` left `Ok(Char(97))`, right `Err(TooDeep)` |
| Automaton state budget `MAX_STATES` = 100000 (`scoring::multi_term::automaton`) | `index::lucene::search::scoring::multi_term::automaton::tests::construction_past_the_state_budget_is_refused` | All six `MAX_STATES` checks → `false && …` | `automaton.rs:920:9` left `Ok(Dfa {…})`, right `Err(TooComplex)` |
| Java-regex nesting `NESTING_LIMIT` = 100 (`regex::syntax::parser`, used by the validator, `valuePattern` and the Lucene definitions) | `regex::tests::unit::nesting_past_the_bound_is_refused`; `query::engine::driver::validator::tests::a_runaway_pattern_is_bounded` (the 101-deep case was added by 1374) | `self.nesting > super::NESTING_LIMIT` → `false && …` | Unit test: `regex/tests/unit.rs:12:5` left `None`, right `Some(TooComplex(Nesting))`. Validator, before strengthening: passed. After: `validator.rs:378:18` `refused, not loaded` |
| Validator match depth, the pattern budget (`regex::engine` `run`, through `engine::driver::validator`) | `query::engine::driver::validator::tests::a_runaway_pattern_is_bounded` (`run-the-engine`) | `self.depth > self.depth_limit` → `false && …` | `has overflowed its stack` (the test process aborted) |
| `valuePattern` past the regex bounds (`property::plan::value_pattern` `regex_failure`) | `query::indexes::property::plan::tests::a_value_pattern_past_froes_bounds_is_refused` (added by 1374) | The `R-query-stack-depth` refusal → `QueryError::new("java.lang.StackOverflowError", …)` | Before: all 45 `query::indexes::property::` tests passed. After: `plan/tests.rs:496:9` `assertion left == right failed: java.lang.StackOverflowError: …nests groups or classes deeper than froe's bound of 100` |
| Lucene value pattern past the bounds (`lucene::planner::restrictions` `beyond_bounds`) | `query::indexes::lucene::planner::tests::a_value_pattern_past_froes_bounds_is_refused_not_dropped` | `if bounded` → `if false && bounded` | `planner/tests.rs:816:5` `assertion failed: matches!(&refused, Planning::Refused(error) if error.refusal == …` |
| Lucene definition regex past the bounds (`lucene::planner::discovery` `regex_failure`) | `query::indexes::lucene::planner::tests::exactness::a_definition_regex_past_froes_bound_is_refused` (added by 1374) | `if matches!(error, RegexError::TooComplex(_))` → `if false && …` | `exactness.rs:231:66` `refused: None` |
| compatVersion 1 definition regex past the bounds (`lucene::cursor::compat::constructor` `pattern_syntax`, behind the discovery check) | `query::indexes::lucene::cursor::compat::feature_tests::constructor_failures_are_worded_as_java_words_them` (the 101-deep case was added by 1374) | An arm mapping `TooComplex` to a worded `PatternSyntaxException` | Before: 28 compat tests passed. Discovery check alone after strengthening: passed (compat's own mapping still refuses). Compat mapping alone, and both together: `feature_tests.rs:534:5` `QueryError { java_class: "java.util.regex.PatternSyntaxException", message: "Nesting", …, refusal: None }` |
| `isIndexed` recursion `IS_INDEXED_DEPTH_LIMIT` (`indexes::node_type`) | `query::indexes::node_type::tests::the_is_indexed_recursion_is_bounded` | `start > IS_INDEXED_DEPTH_LIMIT` → `false && …` | `node_type/tests.rs:416:61` `refused: false` |
| Node-record cycle `R-query-store-unreadable` (`property::counting` `push`) | `query::indexes::property::counting::tests::a_node_record_cycle_is_refused` (added by 1374) | `if !on_path.insert(record)` → `if !on_path.insert(record) && false` | Before: the 7 counting tests passed. After: `counting.rs:813:53` `refused: ()`: the walk ended at `maxCount` |
| Node-record cycle, `R-query-heap` (`property::mirror` path iterator `enter`, `retain`) | `query::indexes::property::mirror::tests::a_cycle_without_match_is_refused_unless_pruned`, `…::a_matching_cycle_returns_each_lap_until_the_heap_bound_or_pruning`, `…::a_wide_cycle_reaches_the_read_limit_after_the_same_rows` (review follow-up 3, replacing 1374's `a_node_record_cycle_is_refused`) | `if previous.settled && …` → `if false && previous.settled && …` | Before: the 14 mirror tests passed. After: the no-match test never ends (`has been running for over 60 seconds`, killed by `timeout 400` with no result) |
| Read limit at Oak's row, QL §13.1, traversal (`indexes::traversal::cursor`, `engine::driver`) | `query::indexes::traversal::cursor::tests::the_read_limit_fires_after_the_same_rows`; `query::engine::driver::tests::the_read_limit_fires_after_the_same_rows`; `…::qe_joins::the_read_limit_stops_a_large_traversal` (`traverse-the-tree`, `run-the-engine`) | `if self.read_count % 1000 == 0 && self.read_count != 20000` → `if false && …` | `traversal/cursor.rs:584:19` `the read limit fires`; `driver/tests.rs:107:31` `Oak throws: QueryOutcome { rows: 2500 }`; `qe_joins`: `rows: 102313` |
| Read limit, property mirror (`indexes::property::mirror`) | `query::indexes::property::mirror::tests::the_read_limit_fires_after_the_same_rows` (`walk-property-index-entries`) | `read_count % TRAVERSING_WARN == 0` → `false && …` | `mirror.rs:734:21` `the limit is reached first` |
| Read limit, Lucene cursor (`indexes::lucene::cursor`) | `query::indexes::lucene::cursor::oak_tests::the_read_limit_stops_the_lucene_cursor_as_oak_does` (`page-lucene-results`) | `self.read.is_multiple_of(TRAVERSING_WARNING)` → `false && …` | `oak_tests.rs:351:9` `readlimit a None`: left `Rows(110000)`, right `Error(109999, …)` |
| Read limit, compatVersion 1 cursor (`lucene::cursor::compat` `rows`) | `query::indexes::lucene::cursor::compat::tests::the_cursor_stops_at_the_memory_and_read_limits` (added by 1374) | `if self.read.is_multiple_of(TRAVERSING_WARNING)` → `if false && …` | Before: 26 compat tests passed. After: `compat/tests.rs:741:25` `no error after 10000 rows` |
| Memory limit, QL §13.1 (`engine::results` `check_memory_limit`) | `query::engine::results::tests::the_memory_limit_fires_at_oaks_count` (`sort-distinct-page-and-merge-unions`) | `count > limit_in_memory` → `false && …` | `results/mod.rs:752:29` `no error after 500001 rows` |
| Memory limit, property path cursor (`indexes::property` `PathCursor`) | `query::indexes::property::tests::the_path_cursor_checks_the_memory_limit_before_each_path` | The `check_memory_limit` call wrapped in `if false {}` | `property/mod.rs:731:29` `the limit is past` |
| Memory limit, Lucene cursor (`indexes::lucene::cursor`) | `query::indexes::lucene::cursor::tests::a_relative_property_plan_reports_each_parent_once` (the `limit_in_memory: 1` case was added by 1374) | `check_memory_limit` wrapped in `if false {}` | Before: all 165 `query::indexes::lucene::` tests passed. After: `cursor/tests.rs:528:43` `past the memory limit` |
| Memory limit, compatVersion 1 cursor (`lucene::cursor::compat` `rows`) | `query::indexes::lucene::cursor::compat::tests::the_cursor_stops_at_the_memory_and_read_limits` (added by 1374) | `check_memory_limit` wrapped in `if false {}` | `compat/tests.rs:741:25` `no error after 6 rows` (no regression existed before) |
| `R-query-heap`: facet `topChildren` past the heap bound (`lucene::auxiliary::facets`) | `query::indexes::lucene::auxiliary::facets::tests::a_huge_top_children_is_refused`; `…::a_top_children_past_the_array_limit_is_null` | `top_n > TOP_N_HEAP_LIMIT` → `false && …` | `facets/tests.rs:641:77` `refused: [("rep:facet(tags)", Some(…))]`; `facets/tests.rs:676:77` |
| Lucene reader bounds, segment document range (`search::reader::segment` `document`) | `index::lucene::search::reader::segment::tests::corrupt_input_is_an_error_not_a_panic` (`open-lucene-segments-for-search`) | `!(0..self.max_doc()).contains(&doc)` → `false && …` | `segment/mod.rs:890:9` `assertion failed: matches!(leaf.document(-1), Err(SearchError::Corrupt(_)))` |
| Lucene reader bounds, a postings length past the file (`search::reader::terms::postings` `read_length`) | `index::lucene::search::reader::terms::tests::corrupt_input_is_an_error_not_a_panic` (`read-terms-and-postings`); `index::lucene::search::reader::terms::postings::tests::a_length_past_the_file_is_refused` (added by 1374) | The `*length <= remaining` filter made always true | Before: the corruption sweep passed; the directory refuses a seek past the end as a second layer. After: `postings.rs:476:9` `assertion failed: matches!(read_length(&mut over(&[3, 0, 0])), …` |
| Lucene reader bounds, negative doc-values field number (`search::reader::doc_values`) | `index::lucene::search::reader::doc_values::tests::corrupt_input_is_an_error_not_a_panic` (`read-norms-and-doc-values`) | `if number < 0` → `if false && number < 0` | `doc_values/tests.rs:774:5` `assertion failed: matches!(Lucene45Producer::read("m", &negative, …` |
| Lucene reader bounds, a doc-values type that changes across segments (`search::reader::view` `merge_field_infos`) | `index::lucene::search::reader::view::tests::corrupt_input_is_an_error_not_a_panic`; `…::view::tests::merged_field_infos_renumber_as_the_builder_does` | `Some(current) if current != kind` → `if false && …` | The corruption sweep passed. Dedicated test: `view/tests.rs:819:18` `Ok([MergedField { name: "a", … doc_values: Some(Numeric) }, …])` |
| `R-query-external-blob`, Lucene index files (`index::lucene::directory`) | `index::lucene::directory::tests::an_s3_or_azure_index_file_is_refused_by_name` (`read-index-files-from-a-data-store`) | All three `Err(refused(` → `Err(malformed(` | `directory_tests.rs:203:22` `expected the named refusal, got Err(Record(InvalidFormat { details: "the Lucene index file /lucene/:data/_0.cfs is malformed: and no --data-store is named" }))` |
| `R-query-external-blob`, binary values (`query::blob_store`) | `query::blob_store::tests::content_and_length_are_read_from_the_named_data_store` | `fn refused` builds `QueryError::new("java.io.IOException", …)` | `blob_store.rs:296:13` left `Err(None)`, right `Err(Some("R-query-external-blob"))` |
| Data-store records confined to the store root, index files (`index::lucene::directory`) | `index::lucene::directory::tests::a_record_linked_outside_the_data_store_is_refused` | `!resolved.starts_with(&named.root)` → `false && …` | `directory_tests.rs:228:18` `expected a malformed record, got Ok([…])` |
| Data-store records confined to the store root, binary values (`query::blob_store`) | `query::blob_store::tests::a_record_linked_outside_the_data_store_is_refused` (added by 1374, Unix) | `!resolved.starts_with(&root) \|\| !resolved.is_file()` → `!resolved.is_file()` | Before: the blob_store tests passed. After: `blob_store.rs:324:9` left `Ok([111, …])`, right `Err(Some("R-query-external-blob"))` |
| `R-query-file-persistence` (`lucene::planner::discovery` `file_persistence`) | `query::indexes::lucene::planner::tests::exactness::a_file_persisted_definition_without_data_reads_the_oak_jvms_file_system` | `None \| Some("") => Ok(())` → `None \| Some(_) => Ok(())` | `exactness.rs:222:75` `refused: None` |
| `booleanClauseLimit` 1024 / `TooManyClauses`, property requests (`lucene::request` `add_clause`) | `query::indexes::lucene::request::tests::an_in_list_throws_too_many_clauses_at_the_add_past_the_limit`; `query::indexes::lucene::cursor::tests::an_in_list_past_the_clause_limit_returns_no_rows` | `clauses.len() >= limit` → `false && …` | `request/tests.rs:498:5` left `("java.lang.NumberFormatException", "For input string: \"x\"")`, right `TooManyClauses`; `cursor/tests.rs:662:10` `too many clauses: "lucene:qtest…"` |
| `TooManyClauses`, full-text queries (`lucene::fulltext::token_to_query` `add_clause`) | `query::indexes::lucene::fulltext::tests::a_boolean_past_the_clause_limit_throws_too_many_clauses` | `clauses.len() >= settings.boolean_clause_limit` → `false && …` | `lucene/fulltext/mod.rs:749:10` `1025 clauses: Boolean {…}` |
| `TooManyClauses`, compatVersion 1 requests (`lucene::cursor::compat::request` `add_clause`) | `query::indexes::lucene::cursor::compat::tests::an_or_past_the_clause_limit_throws_too_many_clauses` (added by 1374) | `clauses.len() >= settings.boolean_clause_limit` → `false && …` | Before: the compat tests passed. After: `compat/tests.rs:612:31` `too many clauses: ()` |
| `TooManyClauses`, multi-term rewrite (`scoring::multi_term::rewrite`) | `index::lucene::search::scoring::multi_term::rewrite::tests::the_scoring_rewrite_refuses_a_clause_past_the_limit` (`rewrite-multi-term-queries`) | `terms.len() > self.max_clause_count` → `false && …` | `rewrite.rs:674:9` `assertion failed: matches!(past_limit, Err(SearchError::TooManyClauses))` |
| `TooManyClauses`, classic parser (`text::classic_parser::build`) | `index::lucene::search::text::classic_parser::tests::the_too_many_clauses_limit_is_the_one_given` | Both checks → `false && …` | `classic_parser/tests.rs:392:51` `three clauses: Boolean {…}` |
| `TooManyClauses`, standard parser (`text::standard_parser::builders`) | `index::lucene::search::text::standard_parser::tests::the_too_many_clauses_limit_is_the_one_given` | The limit check → `false && …` | `standard_parser/tests.rs:392:64` `three clauses` |

### Verification report

### Review
