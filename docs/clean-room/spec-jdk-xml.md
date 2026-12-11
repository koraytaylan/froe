# Clean-room spec: the GPL+CE-origin parts of the JDK's XML stack (`jdk.xml` limits, the SJSXP StAX reader, the thread-local buffer pool)

Behavioural specification for the parts of the pinned image's JAXP
implementation whose OpenJDK source carries the **Oracle GPLv2 + Classpath
Exception** header, and which froe's otherwise Apache-2.0-origin Xerces
ports mix in. The image is
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10, linux/amd64).

## 0. What is and is not covered — licence map

Headers checked on `openjdk/jdk21u` tag `jdk-21.0.10-ga`:

| JDK file(s) | Header | froe treatment |
|---|---|---|
| `com/sun/org/apache/xerces/internal/impl/` `XMLEntityManager`, `XMLEntityScanner`, `XML11EntityScanner`, `XMLScanner`, `XMLDocumentScannerImpl`, `XMLDocumentFragmentScannerImpl`, `XMLNSDocumentScannerImpl`, `XML11DocumentScannerImpl`, `XML11NSDocumentScannerImpl`, `XMLDTDScannerImpl`, `XML11DTDScannerImpl`, `XMLVersionDetector`, `XMLErrorReporter`; `impl/dtd/` `XMLDTDValidator`, `XMLNSDTDValidator`, `XML11NSDTDValidator`, `XMLDTDProcessor`, `DTDGrammar`; `impl/io/` `UTF8Reader`, `UTF16Reader`, `UCSReader`, `ASCIIReader`; `impl/msg/XMLMessages.properties`, `SAXMessages.properties`, `XMLMessageFormatter`; `parsers/AbstractSAXParser`, `AbstractDOMParser`; `jaxp/SAXParserImpl`, `DocumentBuilderImpl`; `dom/DeferredDocumentImpl`, `AttributeMap`; `util/URI`, `XMLChar`, `XML11Char`, `EncodingMap`, `XMLAttributesImpl`, `NamespaceSupport`; `com/sun/xml/internal/stream/Entity` | Oracle copyright line followed by the **Apache License 2.0** text (Oracle's modifications are contributed under Apache-2.0) | Permissive-origin: froe's ports stay. Not specified here. |
| `com/sun/org/apache/xerces/internal/utils/XMLSecurityManager`, `utils/XMLLimitAnalyzer`; `jdk/xml/internal/XMLSecurityManager`, `XMLLimitAnalyzer`, `JdkConstants`, `JdkXmlUtils` | **GPLv2+CE (Oracle)** | §2 (limits) |
| `com/sun/org/apache/xerces/internal/impl/XMLStreamReaderImpl`, `impl/PropertyManager`; `com/sun/xml/internal/stream/XMLInputFactoryImpl` | **GPLv2+CE (Oracle)** | §3 (StAX) |
| `com/sun/xml/internal/stream/util/BufferAllocator`, `ThreadLocalBufferAllocator` | **GPLv2+CE (Oracle)** | §4 (buffer pool) |
| `sun/nio/cs/StreamDecoder` (`InputStreamReader`'s engine) | GPLv2+CE | **Not here**: the Java charsets spec covers it (froe `crate::java_charset`, which the XML readers use; the grammar reader's side is `hyphenation/xml/jdk_reader.rs`). |
| `java.net.URI`, `URL`, URL handlers, `java.io.File` | GPLv2+CE | **Not here**: `spec-java-net-uri-url.md`. |

**Message texts.** Every XML error message froe reproduces verbatim
(about 90 texts in the hyphenation reader, e.g. `Content is not allowed in
prolog.`, `The markup in the document following the root element must be
well-formed.`, and the limit message `JAXP00010005: …`) comes from
`impl/msg/XMLMessages.properties`, whose header is the **Apache License
2.0** (no Oracle GPL header). Using them verbatim is permitted; keep an
Apache-2.0 attribution (NOTICE) for the JDK-internal Xerces copy. The Tika
XML path (`tika/xml/`) uses only the message *keys*. The only text pieces
of GPL origin that appear inside those messages are the limit's *state
literal* and the limit value (§2.4) — facts, specified below.

## 1. Scope

| Configuration | froe module | Consumer | What it needs from this spec |
|---|---|---|---|
| C1. Tika SAX: `XMLReaderUtils.parseSAX` (pooled `SAXParser`, namespace-aware, non-validating, `FEATURE_SECURE_PROCESSING` on, external general/parameter entities off, `load-external-dtd` off, entity expansion limit set to 20 by Tika) | `crates/froe/src/tika/xml/` (`entity.rs`, `state.rs`, `element.rs`, `document11.rs`, `scanner*.rs`, `dtd.rs`, `markup.rs`) | Tika XML-family parsers (`DcXMLParser`, SVG, FictionBook, WordML, SpreadsheetML, XLIFF, DIF …), MIME root detection | §2 limits (C1 column), §4 |
| C2. Tika DOM: `XMLReaderUtils.buildDOM` (same factory settings, DOM with entity-reference nodes) | `tika/xml/sax.rs::parse_dom`, `tika/pdf/extract/xmp/dom.rs` | jempbox XMP in PDFs | as C1 |
| C3. Tika StAX: `ParseContext.getXMLInputFactory()` → the JDK's SJSXP `XMLStreamReader` | `tika/xml/sax.rs::parse_stax` (flag `stax` in `state.rs`, branches in `entity.rs`, `document.rs`, `element.rs`, `document11.rs`, `input.rs`) | `tika/pdf/extract/xfa.rs` (Tika `XFAExtractor`) | §2 (C3 column), §3, §4 |
| C4. Lucene `PatternParser` SAX: plain `SAXParserFactory.newInstance()`, namespace-aware, **no** secure processing, external DTD/entities read | `index/lucene/analysis/custom/filters/compound/hyphenation/xml/` (`loads.rs` name limit; `reads.rs` buffer recycling) | `hyphenationcompoundword` token filter grammar loading | §2 (C4 column), §4 |

## 2. Processing limits (`jdk.xml.*`)

### 2.1 Limit values in force

Public reference: the `java.xml` module summary Javadoc ("Implementation
Note: JAXP properties", table of `jdk.xml.*` limits, their defaults and
the "Processing Limits" section), and the JAXP security guide. The pinned
image's `/opt/java/openjdk/conf/jaxp.properties` sets (non-comment lines):
`jdk.xml.overrideDefaultParser=false`, `jdk.xml.maxXMLNameLimit=1000`,
`jdk.xml.xpathExprGrpLimit=10`, `jdk.xml.xpathExprOpLimit=100`,
`jdk.xml.xpathTotalOpLimit=10000` (probed).

| Limit (property) | C1/C2 (Tika SAX/DOM) | C3 (StAX) | C4 (hyphenation) | Error key |
|---|---|---|---|---|
| entity expansions `jdk.xml.entityExpansionLimit` | **20** (set by Tika) | 64,000 (default; fails at the 64,000th, §3.1) | 64,000 (default; modelled, §6) | `EntityExpansionLimit` |
| attributes per element `jdk.xml.elementAttributeLimit` | 10,000 | 10,000 | 10,000 (modelled, §6) | `ElementAttributeLimit` |
| total entity size `jdk.xml.totalEntitySizeLimit` | 50,000,000 | 50,000,000 | 50,000,000 (modelled, §2.2) | `TotalEntitySizeLimit` |
| single parameter entity `jdk.xml.maxParameterEntitySizeLimit` | 1,000,000 | 1,000,000 | 1,000,000 (modelled, §2.2) | `MaxEntitySizeLimit` |
| general entity replacement `jdk.xml.entityReplacementLimit` | 3,000,000 | 3,000,000 | 3,000,000 (modelled, §2.2) | `EntityReplacementLimit` |
| name length `jdk.xml.maxXMLNameLimit` | 1,000 | 1,000 | **1,000, set by `jaxp.properties`** | `MaxXMLNameLimit` |
| single general entity size `jdk.xml.maxGeneralEntitySizeLimit` | 0 = unlimited (still adds to the total) | same | same | — |
| element depth `jdk.xml.maxElementDepth` | 0 = unlimited | same | same | — |

Probed (`values.tsv`): every value as the table states. A
`jdk.xml.entityExpansionLimit` system property overrides Tika's own 20
in C1 (`values-reduced.tsv`).

### 2.2 What each limit counts (observable semantics)

The *call sites* — which characters of which scan count — belong to the
Apache-licensed scanners and stay as ported. What must be re-specified is
the counting and comparison:

- **Comparison** is strictly "greater than the limit": reaching the limit
  is allowed; the first count that exceeds it fails. Limits of 0 never fail.
- **Entity expansions**: one count per start of a *declared internal*
  entity (general — in content, in attribute values, nested — or
  parameter); not for the document entity, the five predefined entities,
  character references, undeclared/skipped entities, or external entities
  that are not read. The check happens as the entity starts, after
  counting.
- **Attributes per element**: checked after each attribute is added; the
  10,001st attribute fails.
- **Name length**: a single name's length in UTF-16 units (element,
  attribute, entity, PI target … as the scanners check them). Independent
  per name, not accumulated. A namespace declaration's URI longer than
  1,000 also fails, naming the URI as the "entity", right after the
  value: in C1, C2 and C4 only when the document has no DOCTYPE; the
  StAX reader (C3) checks it with a DOCTYPE too (probe `cases`,
  `*/name/namespace-uri*/*`).
- **Total entity size**: one running total per parse, accumulating (a) the
  sizes of entity values as declared (general and parameter, in the DTD)
  and (b) the text scanned inside general entities. Fails when the total
  exceeds the limit, checked after each addition, whatever addition
  triggered it.
- **Parameter entity size**: per parameter-entity name a running size of
  its declared values, added across redeclarations of the same name
  (references add nothing to it); fails when any name's size exceeds the
  limit; the declared values also add to the total (probe `reduced`,
  `*/parameter/*`, `*/total/declared/*`).
- **Entity replacement**: +1 for each node (element start, attribute name,
  entity reference …, as the scanners report) produced while inside a
  general entity; fails when exceeding. A built-in entity reference
  (`&lt;` …): the SAX parser (C1) delivers its character before the
  reference counts as a node, the StAX reader (C3) counts first, so its
  character count at the failure is one lower (probe `reduced`,
  `c3/replacement/builtin/*`).
- Counters start at zero for each parse (a pooled parser reset by Tika
  keeps the *limits* but not the counts — verify by probe).
- A failure is a fatal error (`SAXParseException` in SAX/DOM,
  `XMLStreamException` in StAX) raised where the check fires; the parse
  stops.

### 2.3 Error identity per configuration

- C1/C2/C3: froe exposes only the error *key* (table above); the message
  text is not reproduced.
- C4: the full message is reproduced, with line and column (Xerces'
  location rules, Apache side). Every limit is modelled, message and
  location included; nothing is refused (WP13 follow-up; one known
  location residual, §6).
- C3: the error text stays as keys. It is unobservable: the only `StAX`
  caller is the PDF XFA extraction, whose failure text reaches only the
  `X-TIKA:EXCEPTION:warn` metadata value; the extraction head output
  records the number of values per name, not their text, and the indexer
  reads back only `Content-Type` (questions/wp13.md, §3.2 row).

### 2.4 The limit message (C4)

`XMLMessages.properties` (Apache-2.0) gives the pattern
`JAXP00010005: The length of entity "{0}" is "{1}" that exceeds the "{2}" limit set by "{3}".`
Arguments, observable:

- `{0}`: the current entity's display name (`[xml]` for the document
  entity; Apache side).
- `{1}` and `{2}`: integers formatted by `java.text.MessageFormat` in the
  default locale `en_US`: decimal digits with `,` grouping every three
  digits (`8,151`, `1,000`).
- `{3}`: where the limit value came from. For C4 it is the literal
  `jaxp.properties`. The full set of literals (verify by probe):
  `default`, `FEATURE_SECURE_PROCESSING`, `system property`, `property`
  (set through the API), `jaxp.properties`. The other limit messages
  (`JAXP00010001` expansions, `JAXP00010002` attributes, `JAXP00010003`
  parameter entity size, `JAXP00010004` total size, entity replacement)
  are in the same properties file with their own argument lists. Probed
  (`cases`, `reduced`): the entity replacement code is `JAXP00010007`.
  The expansion failure (C4) is a `SAXParseException` with no system
  identifier at line 1, column 1 (where the started entity begins);
  reading an external entity counts as an expansion, as parameter
  entities and references in attribute values do. The attribute failure
  reads `JAXP00010002:  Element "e" has more than "10,000" attributes,
  "10,000" is the limit imposed by the JDK.` (two spaces after the
  colon), right after the 10,001st attribute, with the document's system
  identifier.

The size and node messages (C4, probes `reduced`, `large`, `nodes`,
`c4fuzz`; `{3}` is `FEATURE_SECURE_PROCESSING` for the plain parser,
`system property` under lowered values):

- `JAXP00010004: The accumulated size of entities is "X" that exceeded the "L" limit set by "S".`
- `JAXP00010003: The length of entity "%p" is "X" that exceeds the "L" limit set by "S".`
  (a parameter entity is named with its `%`).
- `JAXP00010007: The total number of nodes in entity references is "X" that is over the limit "L" set by "S".`

Where they fire (C4, probed; questions/wp13.md §6 rows):

- **Accumulated size.** An internal entity is read in loads of at most 64
  units into a 1,024-unit buffer. The size grows by what each scanner call
  read and is checked at the end of the call (a name, a content run, a
  literal, a data run, a skipped string; one unit for a single
  character). Reference syntax (`&`, `#`, `;`, character-reference digits,
  the entity name in content) is not counted; in attribute values the
  entity name is. A built-in reference adds 1 (2 for `>` and `"` in
  attribute values); a character reference adds its units inside a
  general entity only. Skipped spaces add the buffer distance from the
  previous space, negative across a load. The total restarts after the
  internal subset. Declared values count per literal call, a surrogate
  pair as 1.
- **Nodes.** Element and attribute names, character and built-in
  references (after the `;`), comments, PIs and CDATA sections (at their
  end), and character runs: checked after the following `<` (`</` for an
  end tag) or `&` is consumed; a run that reached the entity's end
  continues into the parent and counts only if the parent is a general
  entity. End tags are not nodes.
- **Location** after a line end between two literal reads of an entity
  value: column 2 when more of the value follows, column 1 when the
  stream ends there (`Premature end of file.`).

## 3. The SJSXP StAX reader (C3)

Public references: `javax.xml.stream.XMLInputFactory` and
`XMLStreamReader` Javadoc (event types, `next()`, `getText`, property
names `IS_NAMESPACE_AWARE`, `IS_COALESCING`, `IS_REPLACING_ENTITY_REFERENCES`,
`SUPPORT_DTD`, `IS_SUPPORTING_EXTERNAL_ENTITIES`), the `java.xml` module
summary (`accessExternalDTD`, `jdk.xml.*` limits), Tika 1.28.5
`XMLReaderUtils.getXMLInputFactory` (Apache-2.0, readable).

Observable behaviour froe relies on — the scanner underneath is the same
Xerces scanner as C1 (Apache), driven event by event:

1. **Configuration in force** (as Tika 1.28.5 configures the default
   factory on JDK 21; verify by probe): namespace-aware; not coalescing;
   entity references replaced (no `ENTITY_REFERENCE` events for declared
   internal entities; their text arrives as character events); DTD
   supported (the internal subset is read and its declarations apply);
   the JDK default entity expansion limit **64,000** (Tika's limit of 20 is
   not applied to StAX), which fails one count earlier than §2.2's rule:
   the 64,000th expansion already fails (probe `cases`,
   `c3/exp/flat/64000`); other limits as §2.1.
2. **External DTDs and entities are read from the file system.** After
   the internal subset, the reader loads an external subset when the
   file exists and goes on without it when it does not; a reference to
   an external general entity reads the file, and a missing one fails
   with `FileNotFoundException` (probe `cases`, `c3/stax/external-*`,
   `c3/stax/existing-external-*`). The outcome is the deployment's file
   system, so froe refuses these documents as undecidable
   (`Deployment`).
3. **Event mapping** the XFA extractor consumes (froe maps them onto its
   SAX-like handler): `START_ELEMENT`/`END_ELEMENT` with namespace URI and
   local name; `CHARACTERS` (any chunking — the extractor concatenates);
   `CDATA` sections reported as their own event; whitespace in
   DTD-declared element-only content reported as `SPACE`;
   `END_DOCUMENT`. Comments and PIs are ignored by the consumer.
4. **Fresh per-reader state.** A new reader starts with newly allocated,
   zero-filled buffers and fresh name objects (not taken from the
   thread's pool, §4). Consequences froe reproduces:
   - a start tag or attribute whose name scan fails without consuming
     the character fails with `ElementUnterminated` (start tag) or
     `EqRequiredInAttribute` (attribute) in both readers; the message
     names the last element this parse scanned (`null` at the root), so
     no outcome depends on an earlier parse and froe, which keeps only
     the key, refuses nothing (probe `cases`, `*/stax/*-name-colon-1.1`);
   - a UCS-2 stream of odd byte length pairs its last byte with a zero.
5. **Errors.** `next()` throws `XMLStreamException`; everything already
   delivered stays delivered (Tika records the exception and continues
   with the AcroForm fields).

## 4. Thread-local buffer pool (C1, C2, C4)

Observable behaviour (probed: `pool.tsv`, below):

- SAX/DOM parsers obtain the reader byte buffers (8,192 bytes) and the
  entity character buffers (8,192 characters for the document entity,
  1,024 for internal entities) from a per-thread pool; a buffer returned
  by an earlier parse on the same thread is handed out again **without
  clearing**. Only the first parse on a thread sees zeros.
- Therefore any read of a buffer position that the current parse has not
  written shows an earlier parse's data. froe does not reproduce this; it
  tracks what the current parse wrote and **refuses** (undecidable,
  "JVM history") whenever such a stale position would become visible:
  the UCS-2 odd-final-byte pairing with a byte this reader never wrote,
  and any character-buffer read beyond the high-water mark.
- StAX readers (C3) do not use the pool: zeros (§3.4).
- Probed (`pool.tsv`): an odd-length UCS-2 document parsed after `<r/>`
  is well-formed, after the filler document an error; froe refuses it as
  `JvmHistory`.
- **Rewrite scope (inventory R41b).** The tracking of what the current
  parse wrote into the pooled buffers is R41-derived wherever it sits:
  the entity character buffer and the UCS reader's byte buffer in
  `tika/xml` (C1, C2; zeros for C3), and the UCS-2 reader's byte buffer
  of the hyphenation grammar reader (`HX/reads.rs`, C4). A clean session
  rebuilds it from the two bullets above and §3.4: for each buffer,
  which positions this parse has written, and the refusal when a read or
  the odd-byte pairing reaches a position it has not.

## 5. Black-box probe plan

Run in the pinned image (`--rm --network none`), with Tika 1.28.5 and its
dependencies from `/opt/sling/artifacts` on the class path where Tika is
involved (see `crates/froe/tests/fixtures/tika/xml/README.md`, `SaxDump.java`).

1. **Limit values**: print `XMLSecurityManager`-visible values through the
   public API — `SAXParser.getProperty("jdk.xml.<limit>")` for C1 (after
   Tika's configuration), for a plain `SAXParserFactory` (C4) and
   `XMLInputFactory.getProperty` for C3.
2. **Limit boundaries**: for each limit and configuration, documents at
   limit and limit+1 (entity expansions: chains, nested, in attributes,
   parameter entities; attributes per element; names of 1000/1001 units in
   each name position, XML 1.0 and 1.1, BMP and supplementary; total size
   via many entities; a parameter entity grown by repeated references;
   replacement via elements inside an entity). Record: OK/fatal, key,
   message, line, column, and for SAX the events before the failure.
3. **Message formatting**: limit messages with lengths 999…1,234,567 to
   confirm grouping; each state literal by setting the limit via system
   property, API property, FSP and `jaxp.properties`.
4. **StAX**: the C3 factory over the `xml` corpus (`tests/fixtures/tika/xml.zip`
   inputs) printing every event type with text/name, and the exception
   message at failure; specially: external DTD, external entity refs,
   65,000 expansions, start tags/attributes whose names fail to scan,
   odd-length UCS-2, DTD element-content whitespace (`SPACE`), CDATA.
5. **Buffer pool**: two successive parses on one thread where the second
   is an odd-length UCS-2 document; vary the first parse's content; show
   the last character depends on it (justifies the refusal).

## 6. Risks and notes

- **C4 reaches every limit** (probe `cases`, `c4/*`; the plain parser
  names `FEATURE_SECURE_PROCESSING` in the size messages). All of them
  are modelled, message and location included (§2.4); the former
  `Unsupported` refusals are gone. **Known residual:** in a local
  100,000-grammar fuzz run (`c4fuzz 777001 100000`), 41 cases (0.041%)
  give the right code and value but a column off by 1–2 (twice more): one
  counting step's timing at some load alignments is not modelled
  (provenance.md, WP13 follow-up).
- Tika SAX keeps its limit of 20 across pool resets (froe's doc says
  "checked in the image"); re-verify with probe 2.

## 7. Existing froe tests and fixtures that must keep passing

- `crates/froe/src/tika/xml/sax.rs` and `decoder_tests.rs` unit tests;
  `crates/froe/tests/tika_dcxml_tests.rs` and the XML-family vector archives
  `tests/fixtures/tika/xml.zip` (2,943 vectors incl. `c*` entity/limit
  and `l*` long-name families), `svg.zip`, `fictionbook.zip`, `dif.zip`
  and the WordML/SpreadsheetML/XLIFF archives.
- `crates/froe/tests/tika_pdf_tests.rs` with `tests/fixtures/tika/pdf-xmp.pack.zip`
  (DOM/XMP) and the PDF packs that carry XFA (`pdf-parser.pack.zip`,
  `pdf.pack.zip`), and `crates/froe/src/tika/pdf/extract/xfa.rs` tests.
- Hyphenation: `.../hyphenation/xml/reader_cases.rs` (name-limit
  messages and lengths), `image_cases.rs`, `vector_cases.rs`, `sweep.rs`;
  fixtures `tests/fixtures/lucene-custom-analysis/hyphenation-xml*.txt`.

## 8. Acceptance criteria

1. The limit bookkeeping (values, counters, comparisons, keys, C4 message
   arguments), the StAX-specific behaviour and the buffer-pool refusal
   rules are re-implemented from this spec only, in place of the current
   GPL-mixed code: `tika/xml/state.rs` (`Limits` and the limit constants),
   `tika/xml/entity.rs` (`check_limit`, `check_declared_entity_limit`,
   `check_entity_limit`, `check_node_count`, the expansion count in
   `start_entity`, StAX branches), the `stax` branches in `document.rs`,
   `element.rs`, `document11.rs`, `input.rs`; `hyphenation/xml/loads.rs`
   (`check_name_limit`, `grouped`), and the recycled-buffer refusal in
   `hyphenation/xml/reads.rs` / `tika/xml/input.rs`.
2. All tests in §7 pass unchanged.
3. Probe corpora 2–4 are committed as fixtures and match exactly (or each
   divergence is a documented refusal).
