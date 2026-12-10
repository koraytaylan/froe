# Payloads and documents whose inversion throws

One directory per case, each with `_0.cfs`, `_0.cfe` and (where a
document was deleted) `_0_1.del` as Oak 1.90.0's `IndexWriter` (Lucene
4.7.2, `OakCodec`, compound files, `SerialMergeScheduler`) wrote them.
`GenAnalysisGap.java` builds the documents from canned token streams —
terms, raw position increments, offsets, payloads, and an exception
thrown after a given token or in `end()` — and adds them one by one,
printing each outcome. `lucene_writer_gap_tests.rs` builds the same
documents with froe's writer and compares every sub-file and the `.del`.

* `payloads` — payloads of several lengths, an empty one, an offsets field
  with payloads, a term with 300 positions in one document and one in 200
  documents (payload blocks in `.pay`, payload byte counts in the skip
  data).
* `negative-increment` — a negative increment in `b`: `:path` and `a`
  inverted, `b` partly, `z` not at all.
* `thrown` — a stream throwing in a field's second value.
* `failed-payload-finished`, `failed-payload` — a payload met only in the
  failed document, with and without a later document finishing the field.
* `checks` — `DocInverterPerField`'s checks and a `NumberFormatException`.
* `name-order` — fields numbered in an order unlike their name order
  (`zeta` before `beta`, `Alpha` and `alpha`, a non-ASCII name), whose
  postings Lucene writes by name.
* `only-failed` — a segment whose one document failed (`updateDocument`
  writes the same bytes).

`GenStale.java` (compiled with `GenAnalysisGap.java`) commits a document
for `/0`, then `updateDocument`s `/0` with a document whose stream throws.
The image prints:

```text
update	java.lang.IllegalArgumentException: canned after 1
maxDoc	2	numDocs	1
m:old	1
m:new	0
:path=/0	1
```

The failed update's delete term is never applied: the earlier document
stays live, as froe's incremental writer leaves it
(`sync_lucene_binary_tests.rs`).

Regenerate inside the pinned image
(`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`,
`--pull=never --network none`) with the class path of
`../lucene-custom-analysis/cp.sh`:

```sh
javac -cp "$CP" -d classes GenAnalysisGap.java
java -cp "classes:$CP" GenAnalysisGap out
```
