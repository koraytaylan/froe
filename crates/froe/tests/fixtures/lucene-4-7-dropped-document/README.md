# A segment with a dropped document

`_0.cfs`, `_0.cfe` and `_0_1.del` as Oak 1.90.0's `IndexWriter` (Lucene
4.7.2, `OakCodec`, compound files) wrote them for three documents, the
second of which gives `:dvx` a second doc-value type and is left in the
segment as a deleted document. `lucene_writer_tests.rs`'s
`a_second_doc_value_type_for_one_field_drops_the_document_as_lucene_does`
lists the documents.
