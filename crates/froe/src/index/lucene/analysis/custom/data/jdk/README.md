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

- `filters/thai/tables.rs`
- `filters/collation/locales.rs`
- `filters/collation/normalizer.rs`
- `jdk_character.rs`
- `analyzers/legacy/lower_case.rs`, through `filters/thai/tables.rs`
- the hyphenation XML reader (`xerces-encoding-map.txt`, `xml-chars.txt`)
- `osgi/`

| file | origin | extractor (`tests/fixtures/lucene-custom-analysis/`) | sha256 |
| --- | --- | --- | --- |
| `thai/WordBreakIteratorData_th` | `jdk.localedata` resource `sun/text/resources/ext/WordBreakIteratorData_th`, copied verbatim | `ThaiBreakData.java` | `c295e2797a3cb07074c9f84a5b59fccf7328ca595659f8cfa5be46226b97b710` |
| `thai/thai_dict` | `jdk.localedata` resource `sun/text/resources/ext/thai_dict`, copied verbatim; it derives from the IBM/ICU Thai word list | `ThaiBreakData.java` | `c5129c3875aecbdf860005efb4a720d94eddbd19e5ea63bbc1f0d378a9482e7a` |
| `collation-rules.txt` | `CollationRules.DEFAULTRULES` plus the tailoring of each of the 39 `sun.text.resources.ext.CollationData_*` bundles | `CollationData.java` | `3bfe899a6cde9c914c1cb9d6b8db0271904d9b861d320dd3ddc1535622f3d20d` |
| `collation-normalization.bin` | the canonical combining classes and NFD/NFKD decompositions of JDK 21's internal ICU (Unicode 15.0), computed through its API | `CollationData.java` | `6ff55062d46fbd25956a3aef6da1fb4043a2f0938eaf2f64e93630fb99f76423` |
| `jdk21-character.bin` | `java.lang.Character`'s answers for every code point: type, whitespace, case and digit mappings; these are computed facts, not copied files | `CharacterTable.java` | `ac0b392be6cf0b7d1ff2d1923e062efdd5358fe1b89341bec44d50479c93e881` |
| `WordBreakIteratorData` | `java.base` resource `sun/text/resources/WordBreakIteratorData` (18884 bytes), copied verbatim: the rules of the base word `BreakIterator` that `String.toLowerCase` consults for a final sigma (`fr_FR`, `nl_NL` and the root locale) | `WordBreakData.java` | `5357c31b14c2c32cf958131c80991e8fd91b5dc1a36e6da365bc3e795bcc2c94` |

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

To regenerate a file, run its extractor with the fixture directory's
`run.sh`.

`docs/analysis/lucene-thai-word-filter.md` and
`docs/analysis/lucene-collation.md` describe the formats. The test fixture
`tests/fixtures/lucene-custom-analysis/collation-locales.txt` (the image's
bundle resolution for 8680 locale triples) also records JDK behaviour. It
is used only by tests.
