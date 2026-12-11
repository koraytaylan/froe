---
id: highlight-with-postings
title: Highlight With Postings
workstream: "0013"
kind: task
depends_on: [lay-out-the-text-modules, assemble-the-leaf-reader]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/postings_highlight/mod.rs
  - crates/froe/src/index/lucene/search/text/postings_highlight/break_iterator.rs
  - crates/froe/src/index/lucene/search/text/postings_highlight/passage_scorer.rs
  - crates/froe-cli/tests/interop/judge/SentenceVectors.java
  - crates/froe/tests/fixtures/jdk-sentence-vectors.tsv
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::text'
status: done
merged_as: "0670e24e"
---
# Highlight With Postings

The postings-highlighter path of QI §6.2.2: a port of the JDK 21 sentence `BreakIterator` (`Locale.ROOT`), the BM25 passage scorer in float, passage formatting over offsets.

**Steps:**

1. Sentence break iterator from the JDK 21 rules, with `SentenceVectors.java` (hand-run) printing JDK boundaries for a corpus.
2. Highlighter over postings offsets.
3. Passage scorer and formatter.
4. Replay the sentence vectors; test the QI §8.5 #3 shape over a fixture index.

- **Done when:** Every boundary of `jdk-sentence-vectors.tsv` reproduces and the QI §8.5 #3 excerpt shape is produced from a fixture index.
