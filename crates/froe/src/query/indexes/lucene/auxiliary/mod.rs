//! The auxiliary result features of the Lucene index, each a
//! `LuceneFeature`: excerpts, facets, spellcheck, suggest and similar.
//!
//! QI §6.2–§6.6 specify them. Task 1311
//! `lay-out-the-lucene-auxiliary-modules` of plan 0013 declares the
//! children here; tasks 1359–1363 fill them.
//!
//! * `excerpt` — `rep:excerpt` highlighting (1359);
//! * `facets` — `rep:facet` counts (1360);
//! * `spellcheck` — `rep:spellcheck` virtual rows (1361);
//! * `suggest` — `rep:suggest` virtual rows (1362);
//! * `similar` — `rep:similar` and `mlt?` queries (1363).

pub(crate) mod excerpt;
pub(crate) mod facets;
pub(crate) mod similar;
pub(crate) mod spellcheck;
pub(crate) mod suggest;
