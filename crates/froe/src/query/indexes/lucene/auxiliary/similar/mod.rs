//! Lucene similarity: the `rep:similar` and `mlt?` more-like-this
//! queries the index builds, through `LuceneFeature::query`.
//!
//! QI §6.6, QI §6.6.1, QI §6.6.2 and QI §8.5 specify it. Task 1363
//! `find-similar-nodes` of plan 0013 fills this module and adds its
//! `vectors` child.
