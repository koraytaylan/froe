# A `TABLE_COMPRESSED` numeric doc-values field

`_0_Lucene45_0.dvd` and `_0_Lucene45_0.dvm` as Lucene 4.7.2's own
`IndexWriter` (from `oak-lucene` 1.90.0, run by the pinned image's JVM,
`Lucene46Codec`, no compound file, one flush) wrote them for 700 documents
carrying one numeric doc-value field `n` (field 0), whose value for
document `d` is `DvTable.value(d)` (`DvTable.java`, this directory; every
seventh document from the fourth lacks the field).

The field has 231 distinct values (a missing value counts as 0), so it is
`TABLE_COMPRESSED`, and Lucene writes the table in the iteration order of
the `HashSet<Long>` it filled in document order. Twenty of the values hash
to zero (`k << 32 | k`) and twenty-five more are multiples of 64, so bucket
0 becomes a tree bin and is split as the table grows to 512 buckets.

`lucene_doc_values_tests.rs`'s
`a_table_compressed_field_writes_lucene_s_hash_ordered_table` feeds the same
values to froe's consumer and compares both files byte for byte.

Regenerate with the image's JDK: `javac DvTable.java` against the
`oak-lucene` jar, then `java DvTable <empty directory> 700`.
