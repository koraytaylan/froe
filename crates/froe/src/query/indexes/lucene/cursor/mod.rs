//! `LucenePropertyIndex` as a `QueryIndex`: the plan text with its
//! `luceneQuery:` line, the cursor paging hits in batches with
//! `searchAfter`, stored paths and their transformation, the hybrid
//! property-index rows, the `jcr:score` and `oak:scoreExplanation`
//! columns, and the `LuceneFeature` hooks; compatVersion 1's `LuceneIndex`.
//!
//! QI §3.6–§3.9, §6.8 and QE §6.5.5–§6.6 specify it. Task 1357
//! `page-lucene-results` of plan 0013 fills this module and creates
//! `compat.rs` for task 1358 `answer-compatibility-version-one`.
