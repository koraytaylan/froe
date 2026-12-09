# A segment written with Oak's `compressingCodec`

`_0.cfs`, `_0.cfe` and `segments_1` as Lucene 4.7.2's own `IndexWriter`
(from `oak-lucene` 1.90.0, run by the image's JVM — Temurin 21.0.10 in
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`,
offline, classpath the image's `oak-lucene-1.90.0.jar` alone) wrote them with
`IndexWriterConfig.setCodec(Codec.forName("compressingCodec"))` —
`KeywordAnalyzer`, compound files, a 256 MB buffer and auto-flush by count
disabled, so one flush — for the 12000 documents `lucene_writer_tests.rs`'s
`compressing_probe_document` builds and
`the_compressing_codec_writes_lucene_s_deflate_chunks` compares against:
`CompressingStoredFieldsFormat("Lucene41", HIGH_COMPRESSION, 1024)` stored
fields over 1024 chunks and more (so `.fdx` writes a second block), one
chunk sliced past 2 KiB (document 150), one between 1 and 2 KiB unsliced
(document 400), chunks of 128 documents that store nothing (documents
1000–1299), and `oakCodec`'s flat `Lucene41` postings and `Lucene45` doc
values. `_0.si` is not kept: its diagnostics carry the host and time.

The generator is a single Java class: the probe of
`tests/fixtures/lucene-4-7-lucene46-codec`, with the codec name, the corpus
changes above (excerpt `words(i * 3, i % 61)`, `:path` and every stored
field left out of documents 1000–1299, `huge` = `words(11, 250)` on
document 400) and `documents = 12000`, compiled and run in the image with
`javac -cp oak-lucene-1.90.0.jar` and
`java -cp .:oak-lucene-1.90.0.jar CompressingProbe <dir> 12000`. The same
run printed `Codec.availableCodecs()` —
`[Lucene40, Lucene41, Lucene42, Lucene45, Lucene46, oakCodec, compressingCodec]` —
`Codec.forName`'s message for an unregistered name, and, for each of
`Lucene40`, `Lucene42` and `Lucene45`, an `UnsupportedOperationException:
this codec can only be used for reading` at `IndexWriter.close` once a
document was added (`Lucene41`: at `addDocument`), with an empty writer
closing cleanly under all four.
