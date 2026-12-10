# Media parsers: audio, MIDI, MP3, FLV and JBIG2 as the image runs them

This document covers five leaf parsers. Each section says what the pinned
image's Tika 1.28.5 does for a type, on JDK 21.0.10, and what froe reproduces
(`crates/froe/src/tika/<module>/`). The chain around every leaf is described
in [`tika-parsers.md`](tika-parsers.md) §1–§2:

- `CompositeParser` wraps the leaf, then Oak's `DefaultParser`, then the
  bundle's `DefaultParser`, giving four `X-Parsed-By` values.
- `extract.jsp` passes a `ByteArrayInputStream`, wrapped in a
  `TikaInputStream`.
- Any throw makes Oak index `TextExtractionError`; froe answers
  `ExtractionError::Failed` for it.

Four of the five parsers write little or no body text, so the head decides
their output. It is `\n\n`, then one `\n` per metadata value (except the
`title` name), then the `dc:title` text, then `\n\n`. For these parsers the
exact count and order of metadata values *is* the text.

| Module | Parser (`org.apache.tika.parser.`) | Types | Entry point |
|---|---|---|---|
| `audio` | `audio.AudioParser` | `audio/basic`, `audio/vnd.wave`, `audio/x-aiff` | `froe::tika::audio::parse_audio` |
| `midi` | `audio.MidiParser` | `audio/midi`, `application/x-midi` | `froe::tika::midi::parse_midi` |
| `mp3` | `mp3.Mp3Parser` | `audio/mpeg` | `froe::tika::mp3::parse_mp3` |
| `flv` | `video.FLVParser` | `video/x-flv` | `froe::tika::flv::parse_flv` |
| `jbig2` | `image.ImageParser` | `image/x-jbig2` | `froe::tika::jbig2::parse_jbig2` |

`jlang` holds the JDK behaviour they share:

- `Float`/`Double.toString` (the JDK 19+ shortest-repr algorithm);
- `Integer.parseInt` with Unicode digits;
- `String.trim`;
- `Date.toString` in `Etc/UTC`, the image's zone;
- the iteration order of a `HashMap<String, ?>`.

## 1. `AudioParser`

`AudioSystem.getAudioFileFormat(new SkipFullyInputStream(stream))` asks the
providers in `JDK13Services` order, which is the reverse of `module-info`.
The image adds none, so the order is:

1. `WaveExtensibleFileReader`
2. `WaveFloatFileReader`
3. `WaveFileReader`
4. `SoftMidiAudioFileReader`
5. `AuFileReader`
6. `AiffFileReader`

How the readers behave:

- Each `SunFileReader` marks 200 bytes and resets after an attempt.
  `UnsupportedAudioFileException`, or an `EOFException` that the reader
  turns into one, passes to the next reader.
- `SkipFullyInputStream` skips with commons-io 2.21 `IOUtils.skipFully`. A
  negative count throws `IllegalArgumentException`; a short skip consumes
  the rest and throws `EOFException`.
- The two RIFF readers walk chunks with `RIFFReader`. A `LIST` chunk whose
  body is shorter than 4 bytes runs out of input, so that reader gives up.
- `WAVE_FORMAT_EXTENSIBLE` with a frame size of 0 throws
  `ArithmeticException`. It is checked after the sub-format test, and the
  parse fails.
- `SoftMidiAudioFileReader` reads a standard MIDI file (§2) as 44100 Hz,
  16-bit stereo `PCM_SIGNED`.

If no reader accepts the input, it throws `UnsupportedAudioFileException`,
which the parser swallows: the output is the head with `Content-Type`
unchanged. If a reader accepts it, the metadata is set in this order:

1. `Content-Type` becomes the file type: WAVE → `audio/vnd.wave`,
   AU → `audio/basic`, AIFF/AIFF-C → `audio/x-aiff`. MIDI leaves it
   unchanged.
2. `channels`.
3. `samplerate` and `xmpDM:audioSampleRate` (`Float.toString`), unless the
   rate is exactly -1.
4. `bits`.
5. `xmpDM:audioSampleType`, for 8, 16 or 32 bits only.
6. `encoding`.
7. The format's properties, extensible WAVE only, in `HashMap` order:
   `channelOrder` and `channelMask` when the mask is non-zero, then always
   `validBitsPerSample`.

The parser writes no body.

## 2. `MidiParser`

`MidiSystem.getSequence` goes through `StandardMidiFileReader` (`SMFParser`):

- **Header.** The reader takes the `MThd` magic and the length as an `int`.
  It then skips `length - 6` bytes (wrapping), so a length below 6 is a
  negative skip: `IllegalArgumentException`, and the parse fails.
- **File type.** Read as a signed short and checked after the skip; only 0
  and 1 are valid.
- **Division.** A timing above 0 means PPQ. Otherwise the frame code
  `-(timing >> 8)` must be 24, 25, 29 or 30.
- **`nextTrack`.** It skips to the next `MTrk`. A short skip, a negative
  length or a short read ends the track list.
- **Large tracks.** A track allocation over 64 MiB past the end of the input
  depends on the heap, so froe refuses it (`Undecidable::Heap`).
- **`readTrack`.** Handles running status and the sysex and meta lengths. A
  meta type of 128 or more is invalid data.
- **Reading past the track** throws `EOFException`, and the parse fails.
- **Events.** `Track.add` keeps events in tick order. A zero-length end of
  track only moves the end tick.

`InvalidMidiDataException` is swallowed: the output is the head with
`Content-Type` set to `audio/midi`. On success:

- the parser sets `tracks`, `patches` (always `0`: the JDK's
  `Sequence.getPatchList` is empty) and `divisionType`;
- it writes one `p` per track holding the data of every meta event of type
  1–15 as ISO-8859-1;
- empty strings write nothing.

## 3. `Mp3Parser`

1. The parser sets `Content-Type` and `xmpDM:audioCompressor` = `MP3`.
2. It reads every ID3 v2 tag at the start of the stream. For each of v2.2,
   v2.3 and v2.4 the last tag wins.
3. `MpegStream` searches for an MPEG frame. The first valid frame header
   makes `skipFrame` call `org.apache.poi.util.IOUtils`. POI is absent from
   the image, so **every file with audio fails with `NoClassDefFoundError`**,
   which includes every real MP3. Without a frame the duration is 0.
4. `LyricsHandler` reads the last 10 368 bytes (`TailStream`) for a Lyrics3
   v2 block and an ID3 v1 tag.

### ID3 v2

- **Tag header.** Flag bit 0x02, not 0x40, announces an extended header. A
  flags byte read at the end of the stream is -1, so the extended-header
  branch is taken.
- **Extended header.** Its size is a plain `int`. A negative size throws
  `NegativeArraySizeException`; a size over 1 000 000 throws `IOException`;
  a short read throws.
- **Tag size and data.** The tag size is a 7-bit integer. Data shorter than
  that size is zero-padded.
- **Pushback.** `MpegStream`'s pushback holds 8 bytes, and a -1 pushed back
  becomes 0xFF.
- **Frame layout.** Frames are (name, size, flags) = (3, 3, 0) bytes for
  v2.2 and (4, 4, 2) for v2.3 and v2.4. Sizes are plain integers, clamped to
  `[0, remaining]`.
- **End of frames.** Iteration stops at a zero byte. A frame header that
  runs past the tag data throws.
- **Text** (`getTagString`). The encoding byte selects ISO-8859-1, UTF-16
  (with BOM), UTF-16BE or UTF-8. Trailing NULs are trimmed. A naked BOM
  gives the empty string.
- **Comments** (`getComment`):
  - an empty frame throws;
  - an invalid encoding byte gives `null`, which throws
    `NullPointerException` only if that tag's comments are the ones chosen;
  - a double-byte description scan can read one byte past the end, which
    throws;
  - when three zero bytes follow the description, it keeps one byte of its
    terminator.
- **Genre** (`extractGenre`). It is `(n)` resolved through `GENRES`
  (`Integer.parseInt`, so Unicode digits count). A `)` without a `(` throws
  `StringIndexOutOfBoundsException`; a `)` before the `(` gives `null`.

### ID3 v1 and Lyrics3

- **ID3 v1.** Fields are cut at the first NUL. They are then trimmed of
  every byte that is at most `' '` as a signed byte, which includes 0x80 and
  above. The genre is `GENRES[min(id, 126)]`, where entry 126 is the empty
  sentinel. The track is set when byte 125 is 0 and byte 126 is not.
  Exactly one comment exists, with no language and no description.
- **Lyrics3 v2.** The handler finds `LYRICS200` and reads the 6-digit size
  (UTF-8, then `parseInt`). It decodes the fields as US-ASCII and walks them
  as 3-letter names with 5-digit lengths, taking `LYR`. A bad number throws
  `NumberFormatException`; an index out of range throws
  `StringIndexOutOfBoundsException`.

### Output

`CompositeTagHandler` answers each field from the first tag that has it, in
the order v2.4, v2.3, v2.2, v1. The metadata is set in this order:

1. `dc:title` and `title`;
2. creator: `dc:creator`, `meta:author`, `creator`, `Author`;
3. `xmpDM:artist`, `xmpDM:albumArtist`, `xmpDM:composer`, `xmpDM:album`,
   `xmpDM:compilation`, `xmpDM:releaseDate`, `xmpDM:genre`;
4. one `xmpDM:logComment` per comment of the first tag that has comments;
5. `xmpDM:trackNumber` and `xmpDM:discNumber`.

A `null` value **removes** its names.

The body is written in this order, and empty values write no element:

1. `h1` holding the title;
2. `p` holding the artist;
3. `p` holding the album with `, track N` and `, disc D` (a missing album
   prints `null`);
4. `p` holding the year;
5. `p` holding the genre;
6. `p` holding `0.0`;
7. a `p` for each comment;
8. `p class="lyrics"` holding the lyrics.

## 4. `FLVParser`

The parser checks, in order:

- the `FLV` signature;
- version 1;
- a 9-byte header;
- a zero first previous-tag size.

Each mismatch throws `TikaException` before any output. Then it sets
`Content-Type`, `hasVideo` and `hasAudio`, and walks the tags:

- **Input ending.** The end of input where a tag would start ends the walk.
  Anywhere else in a tag header or a skipped body, it throws `EOFException`.
- **Script-data tags** (0x12) are read whole, zero-padded past the end, and
  two AMF0 values are read from them. If the second is an object or an ECMA
  array, every entry with a non-null value is set with
  `metadata.set(key, value.toString())`.
- **Previous-tag size.** A size that does not match ends the walk normally.

How the values are formatted:

- Numbers use `Double.toString`.
- Dates use `new Date((long) d).toString()` in UTC, Julian before
  1582-10-15 (a BCE year prints as its year of era).
- Objects and arrays use `HashMap.toString`, in `HashMap` iteration order.
  froe models JDK 21's table, its resizes and its tree slots with the
  crate's one clean-room hash-order model (`crate::java_hash`:
  `JavaHashMap` and `java_hash::to_string`; spec
  `docs/clean-room/spec-java-hash-collections.md`), pinned by orders the
  image printed.
- Strict arrays use `ArrayList.toString`.
- Type 13 is the string `UNDEFINED`; unknown types are `null`.

The output is the head only, so the metadata count and `dc:title` are what
show.

froe refuses only nesting deeper than 1000, where the JVM's stack could
overflow (`Undecidable::StackDepth`). Keys decode with the JDK's UTF-8
decoder itself (`charsets::decode_fixed`).

## 5. `ImageParser` for `image/x-jbig2`

`ImageIO.getImageReadersByMIMEType("image/x-jbig2")` is empty in the image.
The parser reads nothing, and `ImageParser`'s translation of the ImageIO
names runs over the metadata it was handed: `CommentExtensions
CommentExtension` and `markerSequence com` become `comment` and
`w:comments`, `Data BitsPerSample` becomes `tiff:BitsPerSample` (one
trailing space stripped). That metadata is Oak's per-property `Metadata`,
an input froe receives, so no earlier parse's state is involved. The text
is the head only.

## 6. Vectors

The real-format files and their seeded mutations are written in the image
(`tests/fixtures/tika/<module>/README.md` and generator sources), then
extracted through the running Sling's `extract.jsp`. Each vector is checked
at four write limits.

| Corpus | Vectors | Image `OK` / `ERROR` | froe |
|---|---|---|---|
| `audio` | 581 | 566 / 15 | all agree |
| `midi` | 563 | 472 / 91 | all agree |
| `mp3` | 728 | 496 / 232 (134 `NoClassDefFoundError`) | all agree |
| `flv` | 474 | 193 / 281 | all agree |
| `jbig2` | 40 | 40 / 0 | all agree |

The vectors are stored as `tests/fixtures/tika/<module>.zip`. The shared
stand-in charsets in `tests/tika_leaf` decode UTF-8, UTF-16 (with BOM),
UTF-16BE and US-ASCII as the JDK does, replacing malformed input.

None of the parsers depends on how many bytes one `read` returns: every read
is a `readFully`-style loop, a single-byte read, or a skip that loops until
it is done. The one stream property they rely on is `mark`/`reset`. The
`AudioSystem` readers mark 200 bytes and then read past that before they
reset. That works for `ByteArrayInputStream` and for any stream whose mark
has no limit.
