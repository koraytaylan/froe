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
| `sun/nio/cs/StreamDecoder` (`InputStreamReader`'s engine) | GPLv2+CE | **Not here**: the Java charsets spec covers it (froe `tika/xml/decoder.rs`, `hyphenation/xml/java_reads.rs`). |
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
| entity expansions `jdk.xml.entityExpansionLimit` | **20** (set by Tika) | 64,000 (default) | 64,000 (default) **(see §6 risk)** | `EntityExpansionLimit` |
| attributes per element `jdk.xml.elementAttributeLimit` | 10,000 | 10,000 | 10,000 (not modelled) | `ElementAttributeLimit` |
| total entity size `jdk.xml.totalEntitySizeLimit` | 50,000,000 | 50,000,000 | 50,000,000 (not modelled) | `TotalEntitySizeLimit` |
| single parameter entity `jdk.xml.maxParameterEntitySizeLimit` | 1,000,000 | 1,000,000 | 1,000,000 (not modelled) | `MaxEntitySizeLimit` |
| general entity replacement `jdk.xml.entityReplacementLimit` | 3,000,000 | 3,000,000 | 3,000,000 (not modelled) | `EntityReplacementLimit` |
| name length `jdk.xml.maxXMLNameLimit` | 1,000 | 1,000 | **1,000, set by `jaxp.properties`** | `MaxXMLNameLimit` |
| single general entity size `jdk.xml.maxGeneralEntitySizeLimit` | 0 = unlimited (still adds to the total) | same | same | — |
| element depth `jdk.xml.maxElementDepth` | 0 = unlimited | same | same | — |

(verify each value by probe: §5.1.)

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
  attribute, entity, PI target … as the scanners check them; also a
  namespace URI value bound by the namespace scanner). Independent per
  name, not accumulated.
- **Total entity size**: one running total per parse, accumulating (a) the
  sizes of entity values as declared (general and parameter, in the DTD)
  and (b) the text scanned inside general entities. Fails when the total
  exceeds the limit, checked after each addition, whatever addition
  triggered it.
- **Parameter entity size**: per parameter-entity name a running size;
  the analyser keeps the maximum over names; fails when that maximum
  exceeds the limit (also adds to the total).
- **Entity replacement**: +1 for each node (element start, attribute name,
  entity reference …, as the scanners report) produced while inside a
  general entity; fails when exceeding.
- Counters start at zero for each parse (a pooled parser reset by Tika
  keeps the *limits* but not the counts — verify by probe).
- A failure is a fatal error (`SAXParseException` in SAX/DOM,
  `XMLStreamException` in StAX) raised where the check fires; the parse
  stops.

### 2.3 Error identity per configuration

- C1/C2/C3: froe exposes only the error *key* (table above); the message
  text is not reproduced.
- C4: the full message is reproduced, with line and column (Xerces'
  location rules, Apache side). Only `MaxXMLNameLimit` is currently
  modelled.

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
  are in the same properties file with their own argument lists; build
  them only if C4's other limits are modelled.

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
   not applied to StAX); other limits as §2.1.
2. **External access refused.** A DOCTYPE with an external subset: the
   internal subset is processed first, then the attempt to load the
   external subset fails with a fatal error keyed `AccessExternalDTD`.
   A reference to an *external* general entity fails with
   `AccessExternalEntity`. Both surface as `XMLStreamException` from
   `next()`.
3. **Event mapping** the XFA extractor consumes (froe maps them onto its
   SAX-like handler): `START_ELEMENT`/`END_ELEMENT` with namespace URI and
   local name; `CHARACTERS` (any chunking — the extractor concatenates);
   `CDATA` sections reported as their own event; whitespace in
   DTD-declared element-only content reported as `SPACE`;
   `END_DOCUMENT`. Comments and PIs are ignored by the consumer.
4. **Fresh per-reader state.** A new reader starts with newly allocated,
   zero-filled buffers and fresh name objects (not taken from the
   thread's pool, §4). Consequences froe reproduces:
   - where the SAX path's outcome would depend on a stale, recycled QName
     (a start tag or attribute whose name scan fails without consuming
     the character), the StAX reader reports the fatal error keyed
     `ElementUnterminated` (start tag) or `EqRequiredInAttribute`
     (attribute) — **(verify by probe)**;
   - a UCS-2 stream of odd byte length pairs its last byte with a zero.
5. **Errors.** `next()` throws `XMLStreamException`; everything already
   delivered stays delivered (Tika records the exception and continues
   with the AcroForm fields).

## 4. Thread-local buffer pool (C1, C2, C4)

Observable behaviour (verify by probe):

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

- **C4 models only the name limit.** The hyphenation grammar reader does
  not count entity expansions (default 64,000), total entity size,
  parameter entity size, replacement or attributes per element. A grammar
  exceeding them (e.g. an expansion bomb in the internal subset) would
  fail in the image with the corresponding `JAXP0001000x` message but is
  not reproduced or refused by froe today. Probe 2 under C4 decides
  whether these are reachable and must be added.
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
