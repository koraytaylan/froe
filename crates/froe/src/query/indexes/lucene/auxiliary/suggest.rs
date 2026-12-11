//! Lucene suggest: the `rep:suggest` suggestions the index answers as
//! virtual rows from `:suggest-data`, through
//! `LuceneFeature::virtual_rows`.
//!
//! QI §6.5 and QI §8.5 specify it. Task 1362 `answer-suggest` of plan
//! 0013 fills this module.
