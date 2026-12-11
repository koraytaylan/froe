---
id: implement-java-regex
title: Implement Java Regex
workstream: "0012"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/regex/mod.rs
  - crates/froe/src/regex/parser.rs
  - crates/froe/src/regex/matcher.rs
  - crates/froe/src/regex/unicode.rs
  - crates/froe/src/regex/tests.rs
  - crates/froe/src/lib.rs
status: done
merged_as: "ec3f578"
---
# Implement Java Regex

Implement `docs/analysis/java-regex.md` as a dependency-free backtracking engine over UTF-16 that follows the JDK matcher's node design and try order, with the Unicode 15.0 tables the spec lists generated from the pinned image's JVM and checked in with their generator.

**Steps:**

1. Parser: every construct of spec §2, producing Java's `PatternSyntaxException` cases as typed errors with Java's index.
2. Matcher: `matches` and `find` with Java's quirks (§3), bounded by a step budget and a recursion depth below the image JVM's observed overflow, refusing past it.
3. Port the 524-case corpus as a table-driven test.

- **Done when:** the 524-case corpus passes with no case skipped, and clippy and the line gate are clean.
