//! Text in and out of a Lucene query: `Query.toString` and the rewrites
//! that change its form, the flexible standard query parser Oak's
//! full-text conditions go through, the classic parser of native `lucene`
//! queries, and the postings and weighted-span highlighters behind excerpts.
//!
//! QI §4.5–§4.7, §5.9, §6.2 and §6.7 specify it. The child modules are added
//! by the text tasks of plan 0013.
