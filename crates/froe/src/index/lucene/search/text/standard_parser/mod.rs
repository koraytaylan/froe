//! The slice of `lucene-queryparser` 4.7.2's flexible standard query parser
//! that Oak's full-text conditions go through: `StandardSyntaxParser`, the
//! processor pipeline in order, term analysis with the definition's
//! analyzer, and the builders.
//!
//! QI §4.5.2, §4.5.5–§4.5.9 and §5.10 specify it. Task 1350
//! (`port-the-standard-query-parser`) of plan 0013 fills it.
