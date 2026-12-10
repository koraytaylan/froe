# Lucene custom-analysis vectors

Vectors for `crates/froe/src/index/lucene/analysis/custom/`, the port of
the analyzers an Oak index definition's `analyzers` node configures
(specification: `docs/analysis/lucene-custom-analysis.md`). Every expected
token, end state and failure here was produced by Oak 1.90.0's own
`NodeStateAnalyzerFactory` and Lucene 4.7.2's classes, run inside the
digest-pinned Sling image (`docker.io/apache/sling@sha256:8722cd66…`, JDK
21.0.10), offline.

## Files

The tests read two compact files per family (written by `compact.py`):

* `<family>.inputs.txt` — the cases. Every distinct input value of the
  family is stored once, as a `text` line, and the lines are numbered from
  0. A case is a definition node, built from these lines:
  * `prop path name type value`;
  * `packed path text`, for a `jcr:content/jcr:data` blob:
    * printable ASCII is written as itself, and every other byte as `\\`
      or `\xHH`;
    * `\c<distance>,<length>;` copies `length` bytes from `distance` bytes
      back. The copy reaches into the family's earlier blobs (in file order)
      and may overlap;
    * the full files' `data path hex` form is still accepted;
  * `node path`.

  The node is followed by the field and an `inputs` line that lists the
  input numbers in ranges (`0-41,57`). A case may end with
  `expect unsupported` where froe refuses on purpose; the reason is next
  to the case in the family's generator.

  Values are escaped as in the full files, with two differences.
  Printable non-ASCII characters are written as themselves, in UTF-8.
  A unit repeated more than 8 times is written once, followed by
  `\{n}` for its `n` further copies.
* `<family>.expected.txt` — what the image produced, per case. It holds:
  * the lines before the first input, verbatim (an `error` line when
    building the analyzer failed). A line longer than 512 characters is
    stored as `digest <hex>` of that line alone;
  * one digest per input value;
  * `end`.

  A digest is the first 16 hex digits of the SHA-256 of that value's
  rendering. The rendering is the full vector lines below, each ending in a
  line feed. The JVM's helpful `NullPointerException` text is cut after the
  class name first. A mismatch prints froe's rendering of the value.

The full files are not stored. `vectors.sh` regenerates them and keeps
them in `FULL_VECTORS`:

* `<family>.cases.txt` — the same cases, with one `input` line per value.
* `<family>.vectors.txt` — one block per value. A value that analyzes has
  one `tok` line per token followed by an `endstate` line. A `tok` line
  holds the term, position increment, position length, start and end
  offset, type, flags, keyword, and the payload in hex or `-`. A value
  that fails ends in a `fail` line with the exception chain. Exception
  chains are written `class: message | cause class: message | …`.
* `make_cases.py` — the case writer and the shared corpus and fuzz
  generator; `families_*.py` add the families of each component group.
* `GenVectors.java`, `GenVectorsAll.java` — the generator: builds each case's
  `NodeState` with `:childOrder`, calls `NodeStateAnalyzerFactory`
  reflectively, wraps the analyzer as `IndexWriterUtils` does (a
  `PerFieldAnalyzerWrapper`, so components are reused per field), and
  consumes each value as Lucene's indexer does.
* `cp.sh`, `run.sh`, `vectors.sh`, `compact.py` — the class path inside the
  image, the offline `podman run`, the regenerate-a-family driver, and the
  compaction of the full files.
* `gen-osgi/` generates families inside the running Sling framework,
  through `oak-lucene`'s bundle class loader, rather than on a flat class
  path. Use it for every family that touches class-path resolution:
  `classpath-resolution`, `analyzers-core`, `core-filters`, `case-folding`,
  `mapping-filters`, `payload-filters` and `synonym-filters`. It also
  produces `custom/data/osgi/` and `custom/data/jdk/`. See its README.
* Data extractors, whose outputs are checked into `custom/data/` (the JDK-derived ones into
  `custom/data/jdk/`, see its README):
  `CollationData.java`, which wrote the JDK 21 collation rules of every
  locale bundle and `collation-locales.txt` (the image's bundle resolution
  for 8680 locale triples, kept as a vector file), was removed by the WP9
  clean-room rewrite; the rules are now dumped through the public API by
  `tests/fixtures/clean-room/wp9-collator/CollatorProbe.java data`;
  `jflex_tables.py` (the JFlex scanner tables from the 4.7.2 generated
  sources), `gen_ascii_folding.py` (`ASCIIFoldingFilter`'s mapping) and
  `gen_analyzer_words.py` (the stop-word arrays of the German, French and
  Russian analyzers). Run an extractor with `./run.sh ClassName`.

## Regenerating

```console
$ export SLING_ARTIFACTS=/path/to/sling/artifacts   # see docs/interop.md
$ export FULL_VECTORS=/some/scratch/directory        # optional
$ ./vectors.sh core-filters misc-filters            # any family names
```

The test `cargo test -p froe --lib custom` replays every family; a family
is listed in `custom/tests/mod.rs` (or next to its component).
`analyzers-language` runs the language analyzers, whose stemmers and
normalizers the registry builds through the `language` module.
`analyzers-legacy` covers `FrenchAnalyzer` and `DutchAnalyzer` at 3.0, whose
deprecated stemmers no factory exposes, over French and Dutch suffix
combinations and capital-sigma words.
`lower-case-sigma.vectors.txt` holds `String.toLowerCase` (nl_NL, fr_FR) and the
nl_NL word instance's boundaries over capital-sigma contexts: inputs from
`python3 gen_sigma_inputs.py lower-case-sigma.inputs.txt`, vectors from
`SigmaVectors.java` (public API only) run in the image:
`java SigmaVectors.java lower-case-sigma.inputs.txt lower-case-sigma.vectors.txt`.
It reproduces the committed file byte for byte (checked 2026-12-10). The
earlier `WordBreakData.java` and `ThaiBreakData.java`, which also copied
the JDK's break-iterator resources, were deleted after the WP8 review.

`gen-image-fs/` boots the pinned image (`start.sh`) and records the Sling process's
view of its mounts (`dump.sh`; the file system itself is `ImageFiles.java` → `custom/data/image/files/`) and
`File.exists` for the names of `names.py` (→ `image-file-exists.txt`); see
`custom/data/image/README.md`. `term-buffer` (`families_term_buffer.py`) covers
`ChineseFilter` over empty terms; `mapping-image-files` (`families_image_files.py`)
the `mapping` names that exist in the image.

The hyphenation grammar's XML (`custom/filters/compound/hyphenation/xml/`)
has its own vectors, replayed by `cargo test -p froe --lib hyphenation`:
`hyphenation-xml.inputs.txt` (written by `python3 hyphenation_xml_cases.py
hyphenation-xml.inputs.txt`) and `hyphenation-xml.expected.txt` (`./run.sh
HyphenationXmlCases <inputs> <expected>`), and
`hyphenation-xml-image-files.expected.txt` (`HyphenationXmlImageFiles <out>
/opt/java/openjdk /opt/sling/artifacts jrt:/`). `JrtFiles.java` writes
`custom/data/image/jrt/` and `JarFiles.java` `custom/data/image/jar/opens.txt`
(`JarFiles <out> /opt/java/openjdk /opt/sling/artifacts`); run them as the
Sling user, offline.
