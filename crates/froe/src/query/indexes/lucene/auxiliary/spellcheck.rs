//! Lucene spellcheck: the `rep:spellcheck` suggestions the index
//! answers as virtual rows, through `LuceneFeature::virtual_rows`.
//!
//! QI §6.4, QI §8.5 and QE §14 specify it. Task 1361
//! `answer-spellcheck` of plan 0013 fills this module.
