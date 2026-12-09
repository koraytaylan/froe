# A segment written with `Lucene46Codec`

`_0.cfs`, `_0.cfe` and `segments_1` as Lucene 4.7.2's own `IndexWriter`
(from `oak-lucene` 1.90.0, run by the image's JVM, `KeywordAnalyzer`,
compound files, one flush) wrote them for the 300 documents
`lucene_writer_tests.rs`'s
`the_lucene46_codec_writes_lucene_s_compressed_stored_fields_and_per_field_files`
builds: LZ4 stored-field chunks (one of them past 32 KiB, so sliced), and
postings and doc values under `PerFieldPostingsFormat` and
`PerFieldDocValuesFormat`.
