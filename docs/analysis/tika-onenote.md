# Tika OneNote parser (`microsoft.onenote.OneNoteParser`)

This file covers what the pinned image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) hands
Oak 1.90.0 for `application/onenote; format=one`, and how froe reproduces it.

- The chain around the leaf parser is in `tika-parsers.md`: XHTML head newlines, `SafeContentHandler`, the write limit, and the four `X-Parsed-By` values under OSGi.
- Code: `crates/froe/src/tika/onenote/`.
- Vectors: `crates/froe/tests/fixtures/tika/onenote.zip`, with the generator and README in `onenote/`.

Sources read: `tika-parsers-1.28.5`, `org/apache/tika/parser/microsoft/onenote/`. That covers:

- `OneNoteParser`, `OneNoteDocument`, `OneNotePtr`, `OneNoteTreeWalker`, `OneNoteTreeWalkerOptions`, `OneNoteLegacyDumpStrings`, `OneNotePropertyEnum`, `PropertyValue`, `JCID`, `GUID`, `ExtendedGUID`, `FileChunkReference`, `FndStructureConstants` and the other structure classes;
- the `fsshttpb/` package as far as it runs (§4).

| Parser | API | Image | froe |
|---|---|---|---|
| `microsoft.onenote.OneNoteParser` | `onenote::parse_onenote` | text from [MS-ONESTORE] sections; alternative packaging fails or is string-dumped | **exact** (one refusal in the corpus) |

## 1. Dependencies under OSGi

`OneNoteParser` itself needs only these libraries, and all of them link:

- tika-core;
- commons-io (`IOUtils`, `EndianUtils`, `BoundedInputStream`);
- commons-lang3;
- commons-codec;
- slf4j.

POI is absent from the image. That matters only for the `fsshttpb` package: `fsshttpb.streamobj.basic.ExGuid` refers to `org.apache.poi.openxml4j.exceptions.InvalidOperationException`, so linking it throws `NoClassDefFoundError`.

Two probes confirmed this:

- a well-formed alternative-packaging file gives `ERROR java.lang.NoClassDefFoundError` from the running Sling;
- a header that makes `AlternativePackaging` throw first gives the string dump.

`NoClassDefFoundError` is an `Error`, so `OneNoteParser`'s `catch (Exception e)` does not catch it. Oak treats any `Throwable` as a failed extraction.

## 2. `OneNoteParser.parse`

1. `IOUtils.toByteArray`, then `OneNotePtr.deserializeHeader` at fixed offsets.
   - The header needs 296 bytes.
   - The 728 reserved bytes after them are read only unless `guidFileFormat` (bytes 48–63) is the alternative packaging GUID `{638DE92F-A6D4-4BC1-9A36-B3FC2511A5B7}`.
   - So a file shorter than 296 bytes fails, and so does a non-alternative file shorter than 1024. Both cases are an `IOException`, wrapped in `TikaException`.
2. If `guidLegacyFileVersion` (bytes 32–47) is nil, the file is [MS-ONESTORE]. This check comes before the alternative-packaging check. The order of work is:
   - The whole tree is read.
   - Seventeen header fields are set with `set` as `onenote:<name>` = `"0x" + Long.toHexString(value)`, before any body event, so they become seventeen head newlines:
     - `buildNumberCreated`, `buildNumberLastWroteToFile`, `buildNumberNewestWritten`, `buildNumberOldestWritten`;
     - `cbExpectedFileLength` (the 64-bit field);
     - `cbFreeSpaceInFreeChunkList`;
     - `cbLegacyExpectedFileLength`, which is always `0x0`: Tika reads the legacy length into `cbExpectedFileLength`;
     - `cbLegacyFreeSpaceInFreeChunkList`, `crcName`, `cTransactionsInLog`;
     - the four `ffv…` fields, `grfDebugLogFlags`, `nFileVersionGeneration` and `rgbPlaceholder`.
   - Then the walk (§3).
   - Then the walk's metadata:
     - `CREATOR`, `onenote:mostRecentAuthors` and `onenote:originalAuthors` when non-empty;
     - `onenote:creationTimestamp`, always set (`Long.MAX_VALUE` when there is none);
     - `onenote:lastModifiedTimestamp`, in milliseconds;
     - `MODIFIED`, set to the largest `LastModifiedTime` + 315532800.

     These count as head newlines only if the walk wrote nothing.
3. Otherwise, if the alternative packaging GUID is present, the alternative-packaging path runs (§4).
4. Otherwise `TikaException("Invalid OneStore document - could not parse headers")`.

## 3. The tree and the walk

`OneNoteDocument` is read whole before any output. froe ports the reader in these places:

- `store.rs`: file access, the cursor and the structures;
- `deserialize.rs`: file node lists, file nodes, revisions, global ID tables, object declarations;
- `properties.rs`: `ObjectSpaceObjectPropSet`, `PropertySet` and `PropertyValue`.

The Java quirks are kept:

- **Position drift.**
  - GUID reads do not seek.
  - A character read past the end gives 0xFFFF and still advances.
  - A short `read(ByteBuffer)` throws and leaves the position at the end.
  - Seeking before 0 or past the end throws.
- **List checks.**
  - The 24-bit node sizes are computed in `int` arithmetic.
  - The list header's magic, ID and fragment sequence are checked.
  - The footer must be `0x8BC215C38233BA4B`.
- **Property values.**
  - Context-ID streams are read when the OID stream's header says extended streams are present.
  - The stream counters never advance.
  - A property array (type 0x10) catches only `IOException` and keeps what it has.
  - A negative `int` count throws `IllegalArgumentException`.
  - The reserved bit of a property ID must be 1.
- **File data.** `ObjectDeclarationFileData3RefCountFND`'s `<ifndf>` GUID goes through `GUID.fromCurlyBraceUTF16Bytes`, and only whether that throws matters:
  - it removes `{`, `-` and `}`;
  - the rest must be of even length ≤ 32;
  - each pair must be a sign or hex digit, then a hex digit, as `Character.digit(…, 16)` accepts them, including the non-ASCII digits (the table is taken from JDK 21).
  - A `G` gives `NumberFormatException`.

The walk uses the parser's default options, so `crawlAllFileNodesFromRoot` is on and revisions do not select anything. Every node of the root list is walked depth first: its child list, then its property set, then its file data. Within a property value the order is:

1. the branch for its property ID (below);
2. every object its compact IDs refer to, looked up in `guidToObject` and walked again;
3. its nested property set.

The branches, in order:

| Property | Effect |
|---|---|
| `LastModifiedTimeStamp` `0x18001D77` | keep the maximum (FILETIME → seconds) |
| `CreationTimeStamp` `0x14001D09` | keep the minimum (+ 315532800) |
| `LastModifiedTime` `0x14001D7A` | keep the maximum (+ 315532800) |
| `Author` `0x1C001D75` | its bytes into `mostRecentAuthors` if an `AuthorMostRecent` came before, else `originalAuthors` if an `AuthorOriginal` did, else `authors`; both flags reset |
| `AuthorMostRecent` / `AuthorOriginal` | set the flag |
| types 1–6 (scalars) | nothing |
| otherwise | read the raw data (below) |

What reading the raw data does depends on the property:

- **`TextExtendedAscii` `0x1C003498`:** `<p>` with the bytes decoded as US-ASCII.
- **`RichEditTextUnicode` `0x1C001C22`:**
  - Take the bytes before the first zero pair at an even offset. If there is none, or it is at offset 0, nothing is written.
  - Otherwise decode them as UTF-16LE.
  - If `﷟HYPERLINK\s+"([^"]+)"([^"]+)$` matches (`find`; group 2 runs to the end, so no quote may follow the URL's closing quote), write `<a>` with group 2.
  - Otherwise write `<p>` with the text.
- **Other binary properties (`0x1C001C12`, `0x1C001C30`):** read but not written.
- **Every other property:** read but not written. The options list three UTF-16 properties to print, but the walker asks the `EnumSet` for a `PropertyIDType` object, which is never in it, so no UTF-16 property is printed.

Each read can fail in three ways, and each one fails the parse:

- a size larger than the file → `TikaMemoryLimitException`;
- a negative size → `IllegalArgumentException`;
- a short read → `IOException`.

File data (`FileDataStoreObjectReferenceFND` 0x94):

- A length larger than the file fails the parse.
- A short read adds `X-TIKA:EXCEPTION:embedded_stream_exception` to the metadata and the walk goes on.
- Otherwise the bytes are parsed as an embedded document (the image writes nothing for it), followed by an empty `<div class="embedded">`.

Author values are a `HashSet` of the strings decoded as UTF-16LE. froe writes them in first-seen order rather than hash order, which leaves the counts unchanged; only counts reach the text.

## 4. Alternative packaging (FSSHTTPB) and the string dump

`MSOneStoreParser.parse` starts with `AlternativePackaging.doDeserializeFromByteArray(bytes, 0)`, which reads:

- four GUIDs (`UUID.nameUUIDFromBytes`, which never throws);
- the reserved `int`;
- a `StreamObjectHeaderStart32bit` at byte 68.

The `StreamObjectHeaderStart32bit` is read least-significant bit first. Each of these throws an `Exception`:

- a header type other than 2;
- a 14-bit type outside `StreamObjectTypeHeaderStart`;
- a compound type without the compound bit.

A length of 32767 is followed by a `Compact64bitInt` at byte 72, which cannot throw there. The next field is the storage index's `ExGuid`, so if nothing threw, the parse fails with `NoClassDefFoundError`. If something did throw, `OneNoteLegacyDumpStrings.dump` runs:

1. **Two scans.** An ASCII pass (bytes 0x20–0x7E) runs first. Then a UTF-16LE pass, where a byte ≥ 0x20 followed by a zero byte counts as one character.
2. **Buffering.** Both scan buffers of 1,000,000 bytes and never look at a buffer's last byte. The run is not reset between buffers, so a string crossing a boundary is written once at the boundary and again, whole but with one character missing, where it ends.
3. **`writeIfUseful`.** Runs of at least 8 characters are decoded as ISO-8859-1 and written with a following `\n` when both conditions hold:
   - Java `split(" ")` gives more than one part, meaning a non-space character follows the first space;
   - `(float) numAlpha / (float) length > 0.6f`. `numAlpha` counts the alphabetic characters plus the *positions* `i` for which `Character.isWhitespace(i)` holds, because Tika passes the index.

## 5. What froe refuses, and why

check_corpus allows one refusal, and the corpus has exactly one:

- `e007`, an object that refers to itself after writing text. The image writes about 20,000 characters, then throws `StackOverflowError`. froe fails the parse with no write limit and with limit 0. Under the two limits that cut that text, it refuses with `Undecidable::StackDepth`, because whether the limit or the stack comes first depends on the image's thread stack.

The other refusals never occur in the corpus. Each one covers an input whose outcome in the image depends on its heap or thread stack (`Undecidable::Heap`, `StackDepth`, or `Hang` for the fragment loop), not on the bytes:

- A file node list nested deeper than 64 levels.
- A fragment chain that revisits a fragment more than three times without growing. The image would loop until its heap is exhausted. If the list does grow, the image throws `OutOfMemoryError` and froe fails the parse.
- Global ID table copies, dependency overrides or compact-ID arrays with more than 500,000 entries.
- Property sets nested deeper than 64 levels.
- A walk deeper than 256 objects:
  - If it follows a reference cycle that writes nothing, froe fails the parse, like the image's `StackOverflowError`.
  - If the cycle writes text and there is no write limit, froe also fails the parse.
  - If the cycle writes text and there is a write limit, froe refuses: whether the image hits the limit or overflows its stack first is not determined by the input.

Shared references multiply the walk: an object referred to twice by each of n nested objects is walked 2^n times, and the image does walk them all (70 s for n = 10 in an author chain, 440 s for n = 16). Every walk that writes text is bounded by the write limit or `SecureContentHandler`'s zip-bomb check; a walk of an object that writes nothing, gives no stream exception and stays within the depth bound leaves only the author flags it ends with and the position it seeks to, so froe walks each (object, author flags) pair once and replays that outcome (`onenote-dag.zip` pins it). Decoding uses the JDK's own decoders (`charsets::decode_fixed`).

## 6. Input stream

`OneNoteParser` reads the whole stream with `IOUtils.toByteArray` before it parses anything, and works on that array from then on. It never calls `available()`, and the way the stream splits its reads cannot change the result, so the segment-blob stream Oak passes in parses the same as a byte array.

## 7. Vectors

`gen_onenote.py` (in the fixture directory) writes the corpus byte for byte from [MS-ONESTORE] and [MS-FSSHTTPB]. It is deterministic: each vector has its own fixed `random.Random` seed. The results come from `sling.sh extract` in the running image. The corpus contains:

- **`s000`–`s139`: [MS-ONESTORE] 2010 sections.**
  - Header; root list with the object space manifest; revision manifest lists with one to three revisions.
  - Revision manifest start nodes 4, 6 and 7, with dependent revisions, `GlobalIdTableEntry2`/`3`, dependency overrides, roots and role declarations.
  - Object groups with global ID tables and every property-set declaration kind (`0x2D`, `0x2E`, `0xA4`, `0xA5`, `0xC4`, `0xC5`).
  - Content: sections, pages, titles, outlines, outline elements and rich text (UTF-16 with and without terminator, hyperlinks, `TextExtendedAscii`), authors in all three roles, timestamps, property arrays and nested sets, images, `<ifndf>` file data with valid and invalid GUIDs, file data stores with embedded data.
  - Lists are split into fragments with every ending, and chunk references use every compression format.
- **`m000`–`m239`:** truncations, byte and `int` overwrites, deletions and duplications of the sections.
- **`a000`–`a089`:** alternative-packaging files with defined, undefined and compound stream object headers, some with a 32767 length, and ASCII, UTF-16LE and Latin-1 strings for the dump.
- **`e000`–`e009`: edge cases.**
  - A legacy file version without the alternative-packaging GUID.
  - Files shorter than 296 bytes and exactly 1024 bytes, one byte, and garbage.
  - A 1 MB dump with a string across the buffer boundary.
  - Self-referencing objects, with and without text.
  - File data that runs past the end of the file and file data larger than the file.

Image results: see the fixture README. froe agrees on every vector at all four write limits, apart from the one refusal.
