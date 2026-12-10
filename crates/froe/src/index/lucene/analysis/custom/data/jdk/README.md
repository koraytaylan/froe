# JDK-derived data

Everything in this directory was taken from, or computed by, the OpenJDK
runtime in the pinned Sling image. The image is
`docker.io/apache/sling@sha256:8722cd66…`, with Eclipse Temurin 21.0.10
on linux/amd64. Nothing here comes from Lucene or Oak.

OpenJDK is licensed under **GPL version 2 with the Classpath Exception**
(GPLv2+CE). Its locale and Unicode data also carries the Unicode licence
notice found in the JDK's `legal/` directory. The project commits this data
as it is.

These files are embedded by:

- `filters/collation/locales.rs`
- the hyphenation XML reader (`xerces-encoding-map.txt`, `xml-chars.txt`)
- `osgi/`

| file | origin | extractor | sha256 |
| --- | --- | --- | --- |
| `collation-rules.tsv` | public API only: `((RuleBasedCollator) Collator.getInstance(locale)).getRules()` for `Locale.ROOT` (row `root`) and every `Collator.getAvailableLocales()` entry; each distinct text after the root rules is a row `tailoring/N` (30), and each available locale a row `locale/L\|S\|C\|V` naming its tailoring (-1: the root rules) | `CollatorProbe.java data` (`tests/fixtures/clean-room/wp9-collator/`, WP9) | `a58fb703706afbac2e2742f9eb0d67b876412cad36d4c3e17634565465463e99` |

`collation-rules.tsv` is a clean-room harness vector file (see
`docs/clean-room/harness.md` for the escaping): run the probe through
`tests/fixtures/clean-room/run-probe.sh` with this file as its output to
regenerate it.

The word `BreakIterator` data (the base and Thai rules and the Thai
dictionary) is no longer kept here either: `crates/froe/src/java/break_iterator/`
carries a black-box model of both iterators and the Thai word list, the
word set of the image's `thai_dict` (licence:
`LICENSES/thai-dictionary.txt`; see `docs/clean-room/provenance.md`, WP8).

`java.lang.Character` and `java.text.Normalizer` data is no longer kept
here: the shared Unicode foundation, `crates/froe/src/java/unicode/`,
regenerates it through the public API (see
`docs/clean-room/unicode-foundation.md`).

Two more files serve the class-path resolution of `osgi/`. They are
regenerated with `tests/fixtures/lucene-custom-analysis/gen-osgi/`; see
`../osgi/README.md`.

- `osgi-classes.txt` lists every class of the boot layer's modules. They
  are listed through the image's `jrt:/` file system and confirmed by the
  probe.
  - Classes are grouped by package directory, written `@<loader><o if
    open> <dir>/`. The loader is `b` (boot), `p` (platform) or `a`
    (application).
  - Each class carries what `Class.forName(name, true, loader)` did with it
    from `oak-lucene`'s bundle class loader: it loaded (`i` marks an
    interface), or its static initialiser failed (`u`, 52 classes).
  - These are names, not content.
- `osgi-files/com/sun/java/swing/plaf/gtk/resources/metacity/SwingFallbackTheme/metacity-1/metacity-theme-1.xml`
  is the only non-class JDK resource that loader returns. It comes from
  `java.desktop`, is served through boot delegation of `com.sun.*`, and is
  copied verbatim: 6,022 bytes, sha256
  `431f5dede5119d3b9f0a13b49e2f41a7e693c74733e7bdfb553809c80ef554bf`.

To regenerate an `osgi` file, run its extractor with the fixture
directory's `run.sh`.

`docs/analysis/lucene-thai-word-filter.md` describes its format;
`docs/clean-room/spec-java-collator.md` covers the collator. The test fixture
`tests/fixtures/lucene-custom-analysis/collation-locales.txt` (the image's
bundle resolution for 8680 locale triples) also records JDK behaviour. It
is used only by tests.
