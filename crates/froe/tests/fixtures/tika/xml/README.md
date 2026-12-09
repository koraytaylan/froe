# `xml` vectors (application/xml → `xml.DcXMLParser`)

2943 inputs exercising the image's XML parsing (Tika 1.28.5 `XMLReaderUtils.parseSAX`
over JDK 21.0.10's internal Xerces) through `DcXMLParser`: XML declarations, DOCTYPE
internal subsets, entities and the entity expansion limit, CDATA, character references,
attributes, namespaces, line endings (incl. CR/LF and supplementary characters at the
8192-char and 64-char buffer boundaries, padded with comments to keep outputs small),
document structure, long names and runs, control characters, encodings (UTF-8 malformed
sequences, UTF-16/UCS-4 with and without BOM, single- and multi-byte JDK charsets, EBCDIC, and `n98*`: Shift_JIS, windows-31j,
EUC-JP, ISO-2022-JP, GBK, GB2312, Big5, EUC-KR, UTF-16/32 and IBM037/IBM1047 documents that reach
the JDK `InputStreamReader` path, valid, malformed and truncated, padded across the 8192-byte buffer),
XML 1.1 documents (`a99*`: NEL/LSEP line ends, supplementary
name characters, attribute normalization, prefix undeclaring, entity references in attribute
values, each at the 8192-char buffer end), every truncation of a rich document (`o*`), Dublin Core metadata (`q*`, also as
`image/svg+xml`), and 770 fuzzed mutations (`z*`).
The generator thins out the largest families (`TRIM` in `gen_xml.py`) to keep this
corpus small; 314 of the 3124 vectors it first wrote were dropped that way.

Files (in `../xml.zip`): `NAME.bin` input, `NAME.type` Content-Type, optional `NAME.encoding`
(Content-Encoding), `NAME.expected` the image's result (see `../README.md`), `NAME.meta`
the metadata names and value counts after the parse.

Name prefixes: `a` declarations, `b` DOCTYPE, `c` entities/limits, `d` CDATA, `e` char refs,
`f` attributes, `g` namespaces, `h` line endings, `i` structure, `j` supplementary chars,
`k` long runs, `l` long names, `m` control chars, `n` encodings, `o` truncations,
`q` Dublin Core, `z` fuzz.

## How generated

    python3 -I gen_xml.py <work>/xml/xmlc        # deterministic; fuzz uses random.Random(20261209)
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/xmlc/xml-NN -1 1        # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.encoding/.expected/.meta` files were packed, flattened, into `../xml.zip`:

    python3 -I zip_vectors.py <flattened dir> ../xml.zip   # sorted names, fixed dates, deflate 9

`zip_vectors.py` packs the other XML-family archives (`svg`, `fictionbook`, `dif`, `wordml`,
`spreadsheetml`, `xliff`) the same way.

## SaxDump (debugging aid, not a source of expected results)

`SaxDump.java` prints the SAX events `XMLReaderUtils.parseSAX` (tika-core 1.28.5, the image's
JDK) delivers, one line per event with exact `char[]` chunk boundaries as UTF-16 hex:

    run.sh <dir> 'mkdir -p /w/cls && javac -cp /a/org/apache/tika/tika-core/1.28.5/tika-core-1.28.5.jar -d /w/cls /w/SaxDump.java \
      && java -cp /w/cls:/a/org/apache/tika/tika-core/1.28.5/tika-core-1.28.5.jar:/a/commons-io/commons-io/2.21.0/commons-io-2.21.0.jar \
         SaxDump .events /w/*.bin'

It writes `NAME.events` beside each input. Its fatal/OK status agrees with every `.expected`
here, and its text (a space per startElement plus characters and ignorableWhitespace) matches
the expected text of every vector.

## Tables (`tables/`)

The port's data tables were dumped from the image's own JDK, not typed in:
`Chars.java` prints `XMLChar.CHARS` as ranges per mask bit (`src/tika/xml/chars.rs`; the
`NCName` bits equal the `Name` bits without `:`), `Enc.java` prints `EncodingMap`'s IANA→Java
map with each Java name's canonical charset and whether it is single-byte
(`src/tika/xml/encodings.rs`), and `Aliases.java` prints `Charset.availableCharsets()` with
their aliases (`src/tika/xml/jdk_charsets.rs`):

    run.sh tables 'javac -d /w/cls /w/Chars.java && java -cp /w/cls Chars'   # likewise Enc, Aliases

`Decoders.java` dumps the JDK decoders' tables that the tests' JDK decoder ports read
(`src/tika/xml/decoder_tests.rs`), into `tables/decoders.zip`: `NAME.sbcs` (256 big-endian
`u16`s) for the single-byte charsets the corpus uses, `NAME.dbcs` (`DoubleByte` `b2min`,
`b2max`, `b2cSB`, the lead-byte flags and rows) for Shift_JIS, windows-31j, GBK, GB2312, Big5
and EUC-KR, and EUC-JP's JIS X 0201/0208/0212 tables (ISO-2022-JP reuses 0208):

    run.sh tables 'java --add-opens java.base/sun.nio.cs=ALL-UNNAMED Decoders.java /w/decoders.zip'
