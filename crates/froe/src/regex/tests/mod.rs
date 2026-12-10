//! The engine against the pinned JDK: every vector the WP7 probes recorded
//! (`tests/fixtures/clean-room/wp7-regex/`), the black-box `corpus.tsv`, and
//! the `Matcher` API vectors of `tests/fixtures/java-regex-matcher/`.
//!
//! Spec: `docs/clean-room/spec-java-regex.md` §12 and §14. Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! froe's decided refusals (spec §9) are not divergences where Java ran out
//! of stack; elsewhere they are counted and must stay within the families
//! that probe the stack.

mod corpus;
mod data;
mod matcher_vectors;
mod probe;
mod unit;

// The shared test-binary harness, compiled once into the unit tests.
use crate::java::unicode::parity_tests::clean_room;
