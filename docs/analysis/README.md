# Analysis documents

The byte-exact specifications this workspace was implemented from,
extracted from the Apache Jackrabbit Oak `oak-segment-tar` Java sources
and the official storage documentation, then adversarially cross-verified
against the Java code. They are kept as contributor reference material;
the distilled format description lives in
[`../storage-format.md`](../storage-format.md) and the feature analysis
in [`../oak-segment-tar-feature-map.md`](../oak-segment-tar-feature-map.md).

## The Java these documents were read from

These documents are *derived*. The prime directive in
[`../../CONTRIBUTING.md`](../../CONTRIBUTING.md) makes the Java implementation
the ground truth, and that includes being ground truth over this directory: a
claim about Oak behaviour is settled by reading the named Java method, not by
re-reading the summary of it here.

The specifications were extracted from and cross-verified against
`https://github.com/apache/jackrabbit-oak.git` at commit
`4984c4cf26a7ca58ae9ce12c63190b7f492bda78` (2026-08-07), where the
`oak-segment-tar` module declares version `2.5-SNAPSHOT`. That is a trunk
snapshot rather than a release tag, so pin the commit, not the version, when
recording evidence. A blob-filtered clone is enough to read the sources and is
a fraction of the size:

```console
$ git clone --filter=blob:none https://github.com/apache/jackrabbit-oak.git
$ git -C jackrabbit-oak checkout 4984c4cf26a7ca58ae9ce12c63190b7f492bda78
```

Not all relevant behaviour lives in `oak-segment-tar`. Property rendering and
value conversion — the semantics behind what a diagnostic prints and when it
fails — are in `oak-store-spi`
(`plugins/memory/AbstractPropertyState.java`, `plugins/value/Conversions.java`),
and node-state rendering is there too. Searching only the segment module will
miss them.

When extending a specification, cite the Java file and method, and record the
commit you read if it differs from the one above; a citation that names no
revision cannot be re-checked once trunk moves.

## When trunk and the consumer build disagree

The commit above is a trunk snapshot. The build these documents are *verified
against* is `oak-segment-tar` 1.90.0, inside the digest-pinned Apache Sling
image the interoperability suite runs
([`../interop.md`](../interop.md)). Where the two differ, **the consumer
build's behaviour wins**, and the specification says so at the point of
difference rather than describing trunk and leaving a reader to discover it.

The reason is that froe is published for the build it is verified against: a
trunk-only refinement froe reproduced would be a divergence from every
repository froe is actually pointed at. The rule is recorded here so that the
next such difference is resolved the same way rather than argued about; the
index specifications below apply it explicitly.

## Stating the scope of a documented behaviour

Where a behaviour is specific to one property type, format version, or code
path, say what it does **not** cover. A correct sentence about a narrow case
invites generalisation to the whole class, and that generalisation then gets
implemented or asserted in review.

The concrete example this convention comes from: Oak renders an unavailable or
corrupt `BINARY` as `{-1 bytes}` because `AbstractPropertyState.getBinarySize`
catches the exception. That is BINARY-only. Every other property type renders
through `property.getValue(type)` with no exception handling, so a malformed
`LONG` or `DOUBLE` propagates a `NumberFormatException` out of
`Conversions.toLong`/`toDouble` and aborts the command. A note that records only
the `{-1 bytes}` behaviour reads as though Oak tolerates every malformed scalar,
which it does not.

Read-path specifications:

| Document | Subsystem |
| --- | --- |
| [`tar-layer.md`](tar-layer.md) | Archive files: entries, index, graph, binary references, recovery |
| [`segment-layer.md`](segment-layer.md) | Segment headers, reference tables, record addressing |
| [`record-layer.md`](record-layer.md) | Value, list, and map record encodings |
| [`node-layer.md`](node-layer.md) | Node, template, and property records; super-root and checkpoints |
| [`filestore-layer.md`](filestore-layer.md) | Repository directory, journal, manifest, locking, opening |
| [`tooling-inventory.md`](tooling-inventory.md) | Complete feature inventory of `oak-segment-tar` |
| [`read-tooling.md`](read-tooling.md) | Check, diff, revisions, history, search, debug tools |
| [`official-documentation.md`](official-documentation.md) | Distillation of the official Oak format documentation, as an independent witness |

Index specifications:

| Document | Subsystem |
| --- | --- |
| [`index-definitions.md`](index-definitions.md) | `/oak:index` definitions, `/:async` lanes, the reindex and import protocols, the definition printer's JSON |
| [`index-property-storage.md`](index-property-storage.md) | `property`, unique, node-type, `reference` and `counter` index storage, and the computation that produces it |
| [`index-lucene-storage.md`](index-lucene-storage.md) | Lucene index data as repository content, and the filesystem layouts oak-run moves it through |
| [`lucene-4-7-codec.md`](lucene-4-7-codec.md) | The Lucene 4.7.2 `oakCodec` composition from the write side: every file a fresh single-segment index carries, byte for byte |
| [`lucene-oak-analysis.md`](lucene-oak-analysis.md) | Oak's analysis chain and numeric encodings: what a string becomes on its way to the terms Oak writes, and what a number becomes |
| [`lucene-oak-documents.md`](lucene-oak-documents.md) | Oak's Lucene document model: from a node state to the exact set of Lucene fields, in the order Oak adds them |
| [`zlib-deflate.md`](zlib-deflate.md) | The image JDK's bundled zlib 1.3.1 deflate as `java.util.zip.Deflater` drives it, Lucene 4.7.2's `CompressionMode.HIGH_COMPRESSION` on top, and zlib's inflate verdicts — byte for byte, verified in the pinned image |
| [`lucene-language-analysis.md`](lucene-language-analysis.md) | Lucene 4.7.2's language token filters and language analyzers as an `analyzers` node configures them: the factory contract, the analyzer chains and their stop sets, and the per-group specifications below |
| [`lucene-language-snowball.md`](lucene-language-snowball.md) | The 22 Snowball stemmers of 4.7.2 and `SnowballPorterFilterFactory`, interpreted from the generated Java |
| [`lucene-language-english.md`](lucene-language-english.md) | Porter, KStem, the English minimal stemmer and the possessive filter |
| [`lucene-language-hunspell.md`](lucene-language-hunspell.md) | The 4.7.2 Hunspell dictionary, affix parsing and stemmer |
| [`lucene-language-stemmers.md`](lucene-language-stemmers.md) | The light, minimal, RSLP and algorithmic stemmers of the other languages |
| [`lucene-language-normalizers.md`](lucene-language-normalizers.md) | Language normalizers and lower-casers, elision, CJK width and bigrams |
| [`lucene-language-thai.md`](lucene-language-thai.md) | `ThaiWordFilter` and the JDK break iterator it segments Thai with |
| [`lucene-custom-analysis.md`](lucene-custom-analysis.md) | Custom analyzers from a definition's `analyzers` node: `NodeStateAnalyzerFactory`'s construction and failures, per-field reuse, and every Lucene 4.7.2 tokenizer, char filter and non-stemming filter |
| [`lucene-thai-word-filter.md`](lucene-thai-word-filter.md) | `ThaiWordFilter` over the JDK 21 Thai `DictionaryBasedBreakIterator` and its data |
| [`lucene-collation.md`](lucene-collation.md) | `CollationKeyFilterFactory` and the JDK 21 `RuleBasedCollator` it calls: locale resolution, rule parsing, tables, keys |

Write-path specifications:

| Document | Subsystem |
| --- | --- |
| [`write-record-writers.md`](write-record-writers.md) | Record serialization for every record kind |
| [`write-segment-buffer.md`](write-segment-buffer.md) | Building segment buffers: header, tables, flush, segment info |
| [`write-tar-archives.md`](write-tar-archives.md) | Writing archives: headers, trailers, rotation, durability |
| [`write-filestore.md`](write-filestore.md) | The read-write store lifecycle, locking, and durability ordering |
| [`write-compaction.md`](write-compaction.md) | Full and tail compaction, generation arithmetic, offline tool |
| [`write-cleanup.md`](write-cleanup.md) | Mark-and-sweep cleanup and reclaim predicates |
| [`write-commit-path.md`](write-commit-path.md) | Node builder, merge, and checkpoint operations |
| [`write-backup-restore-recovery.md`](write-backup-restore-recovery.md) | Backup, restore, and journal recovery |
| [`write-content-edits.md`](write-content-edits.md) | The commit-hook chain a JCR save runs under the Sling launcher, each hook's disposition for content edits, incremental property-family index maintenance, and move, copy and child-order semantics |
| [`write-versioning.md`](write-versioning.md) | Version storage, check-in, check-out, the frozen node, the version hooks per edit shape, and the automatic new version a content edit creates |
| [`write-access-control.md`](write-access-control.md) | Access-control policies, `PermissionHook` and the permission store, principal-based policies, and the access-control operations |
| [`write-user-management.md`](write-user-management.md) | Users, groups and system users as the image's `UserManager` writes them, membership, passwords, and the user validators |
| [`write-index-lifecycle.md`](write-index-lifecycle.md) | Index definitions changed inside a synchronous commit: reindex, nested definitions, the disabler, hybrid `:property-index`, counters and mounts |
| [`write-session-semantics.md`](write-session-semantics.md) | The session layer: save boundaries, autocreated values, mixin removal, primary-type changes, child order, locks, atomic counters and value constraints |
| [`java-regex.md`](java-regex.md) | `java.util.regex` syntax and matching, exact, with a 524-case corpus verified in the pinned image's JVM |
| [`tika-parsers.md`](tika-parsers.md) | The text Oak indexes for a binary: Tika 1.28.5 under `OSGi` in the pinned image, every leaf parser it dispatches to, and what froe reproduces (RTF and PDF exactly) |
| [`tika-xml.md`](tika-xml.md) | The image's Xerces as Tika's `parseSAX` runs it, and the DcXML, FictionBook, DIF, WordML, SpreadsheetML and XLIFF 1.2 parsers |
| [`tika-zipdocs.md`](tika-zipdocs.md) | `java.util.zip.ZipInputStream` over zlib 1.3.1's inflate, and the ODF, flat ODF, IDML and XLZ parsers |
| [`tika-media.md`](tika-media.md) | Tika's AudioParser, MidiParser, Mp3Parser, FLVParser and ImageParser (JBIG2) as the image runs them |
| [`tika-misc.md`](tika-misc.md) | Tika's AFM, TrueType, class-file, MS owner-file, IPTC ANPA, DBF, AppleSingle and mbox parsers |
| [`tika-docs.md`](tika-docs.md) | Tika's WordPerfect, CHM, MIF and ISA-Tab parsers as the image runs them |
| [`tika-onenote.md`](tika-onenote.md) | Tika's OneNoteParser: the MS-ONESTORE tree, walker, metadata, FSSHTTPB linkage under `OSGi`, string dump |
| [`write-registration-and-blobs.md`](write-registration-and-blobs.md) | `/jcr:system` edits, namespace, node-type and privilege registration, and new binaries in a file data store |
| [`java-charsets.md`](java-charsets.md) | The decoders of all 173 charsets of the image's JVM, with their exact malformed and unmappable replacement, from tables dumped from the live decoders |
| [`tika-text.md`](tika-text.md) | The text Oak's Tika extraction indexes for `text/plain`, `text/csv` and `text/tsv` binaries: charset detection, sniffing, filtering, write limits, verified on 2574 cases |

Facts in these documents cite the Java file and constant they came from.
Where the official documentation and the code disagree, the code is
authoritative and the disagreement is called out.
