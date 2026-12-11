//! The Lucene request of a plan (`getLuceneRequest`): the queries of the
//! property restrictions, the path and node-type clauses, the sort, and
//! the native queries reached through `LuceneFeature::query`.
//!
//! QI §3.5–§3.5.4, §3.6.1 and §6.7 specify it. Task 1355
//! `build-lucene-property-queries` of plan 0013 fills this module and
//! creates `native.rs` for task 1364 `answer-native-queries`.
