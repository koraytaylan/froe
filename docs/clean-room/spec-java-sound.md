# Clean-room spec: `javax.sound` as froe needs it (`MidiSystem.getSequence`, `AudioSystem.getAudioFileFormat`)

Behavioural specification for re-implementing, without reading OpenJDK
source, the JDK sound readers that Tika 1.28.5's `MidiParser` and
`AudioParser` call in the pinned image
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10+7). Origins of the code being replaced (all GPLv2 +
Classpath Exception, Oracle): `com/sun/media/sound/StandardMidiFileReader.java`
(and its `SMFParser`), `javax/sound/midi/Track.java`, `Sequence.java`,
`MetaMessage.java`, `com/sun/media/sound/SunFileReader.java`,
`WaveFileReader.java`, `WaveFloatFileReader.java`,
`WaveExtensibleFileReader.java`, `RIFFReader.java`, `AuFileReader.java`,
`AiffFileReader.java`, `SoftMidiAudioFileReader.java`,
`com/sun/media/sound/JDK13Services.java`, `java.desktop`'s `module-info.java`.

The Tika parsers (Apache-2.0) and the commons-io / Tika stream wrappers may
be read freely; froe's `tika/midi/mod.rs`, `tika/audio/mod.rs` (except the
reader chain) and `tika/audio/stream.rs` are ports of those and are not in
scope for rewriting.

## 1. Scope

| Surface | froe consumer | Needed |
|---|---|---|
| `MidiSystem.getSequence(InputStream)` → `Sequence` | `tika/midi/mod.rs` (`MidiParser`: Tika stream whose `skip` stops short silently) and `tika/audio/mod.rs` via `SoftMidiAudioFileReader` (`AudioParser`'s `SkipFullyInputStream`, whose `skip` throws `EOFException` when short) | division type, list of tracks, per track the events in order with tick and, for meta events, type and data; the outcome class (invalid data / EOF / other throwable); bytes consumed and whether any read asked past the end |
| `AudioSystem.getAudioFileFormat(InputStream)` | `tika/audio/mod.rs` | the `AudioFileFormat`'s file type (→ Tika content type), channels, sample rate (`float`), sample size in bits, encoding name, `AudioFormat.properties()` in iteration order; or "no reader accepted"; or the throwable that escaped |

Not needed: playback, writing, `Sequencer`, `getMidiFileFormat`
beyond what `getSequence` does, `AudioInputStream`, frame lengths, file
properties (no reader sets any).

## 2. Required behaviour

General: all multi-byte integers in SMF and AIFF/AU are big-endian; in
RIFF/WAVE little-endian, except the four-character codes, which are
compared as byte strings. "Unsupported" below means
`UnsupportedAudioFileException` (the provider declines); "invalid" means
`InvalidMidiDataException`; "EOF" means `EOFException`.

### 2.1 Standard MIDI file reader

Header (SMF 1.0 §2.1, "Standard MIDI Files 1.0", MMA):
1. Read 4 bytes; not `MThd` → invalid.
2. Read the header length `L` (signed 32-bit), then format (signed 16),
   track count `n` (signed 16), division (signed 16).
3. Division: positive → PPQ. Otherwise the frame code is the negation of
   the division arithmetically shifted right by 8 (i.e. of the signed high
   byte): 24 → SMPTE_24, 25 → SMPTE_25, 29 → SMPTE_30DROP, 30 → SMPTE_30;
   anything else (including division 0) → invalid. This check happens
   **before** step 4.
4. Skip `L − 6` bytes, computed in wrapping 32-bit arithmetic. A negative
   count makes the underlying stream's `skip` throw
   `IllegalArgumentException` (message
   `Skip count must be non-negative, actual: N` from commons-io/Tika; it
   fails the whole Tika parse). A short skip is silent on the Tika stream
   and EOF on the skip-fully stream.
5. Format not 0 and not 1 → invalid (checked after the skip).
6. Read up to `n` tracks (none when `n ≤ 0`):
   - Find the next `MTrk`: repeatedly skip the previous non-`MTrk` chunk's
     length (as `DataInputStream.skipBytes`: loops over `skip` until done
     or a skip returns ≤ 0), and if the bytes skipped differ from the
     length, stop reading tracks **quietly** (the sequence keeps the tracks
     read so far). So a zero length skips nothing and the walk goes on,
     while a **negative** length stops the list right after that chunk's
     8-byte header (probe `midi/foreign/-1`, `-5`, `-2147483648`). On the
     skip-fully stream a short skip lets `EOFException` escape
     (`midi/foreign-short/*/fully`); then read a
     4-byte id and a signed 32-bit length (running out of data here is EOF
     and fails); repeat until the id is `MTrk`.
   - A negative `MTrk` length stops the track list quietly.
   - A length larger than the remaining data: the reader allocates the
     length and fails to fill it; the track list stops quietly and the
     whole remaining input counts as consumed with "asked past the end".
     If that length exceeds 64 MiB, froe refuses (`Undecidable::Heap`:
     the JVM heap decides between a failure and the quiet stop). Probed
     with `-Xmx1g` (`midi-heap.tsv.gz`): lengths up to at least
     1,006,632,960 read quietly; from 1,073,741,824 the read fails with
     `java.io.IOException` (not `OutOfMemoryError`) and nothing is
     consumed. The boundary moves with the heap, so the refusal stays.
   - Otherwise parse the chunk's bytes as a track (below).
7. The result's track count is the number of tracks parsed.

Track parsing (SMF 1.0 §2.3), until the chunk's bytes are exhausted or an
end-of-track meta event (type 0x2F) has been read:
- Delta time: variable-length quantity of unbounded length, accumulated in
  a 64-bit signed integer with wrapping (each byte shifts left by 7 and
  adds the low 7 bits); the tick is the running sum, also wrapping.
- Status byte: a byte ≥ 0x80 is a status; channel statuses (0x80–0xEF)
  become the running status, system statuses (0xF0–0xFF) do not. A byte
  < 0x80 reuses the running status and is itself the first data byte. The
  running status starts as 0, which is not a valid status → invalid.
- Channel messages: 0x8n, 0x9n, 0xAn, 0xBn, 0xEn take two data bytes;
  0xCn, 0xDn take one. Data bytes are not range-checked.
- 0xF0 and 0xF7: a variable-length length, then that many bytes.
- 0xFF: a type byte, a variable-length length, then that many bytes; a
  type ≥ 128 → invalid (checked after the data is taken).
- Any other system status (0xF1–0xF6, 0xF8–0xFE) → invalid.
- Lengths: the variable-length value is narrowed to 32-bit signed by
  truncation; negative, or larger than the bytes left in the chunk →
  invalid.
- Reading any byte beyond the chunk's end (in a delta, status, data byte,
  type or length) → EOF (fails the Tika parse; message
  `invalid MIDI file` — only the class is observed).

Track event order (`javax.sound.midi.Track.add` Javadoc: kept in time
order): every event except an end-of-track meta with **empty** data is
inserted after all existing events whose tick is ≤ its tick (stable by
arrival for equal ticks; negative ticks sort first). An end-of-track meta
with empty data is not stored as an event; it only moves the track's end
tick to the maximum. A type 0x2F meta event with non-empty data is a normal
event (verify by probe that it also terminates parsing — it does in the
current model).

`Sequence.getPatchList()` returns an empty array in this JDK (Tika writes
`patches = 0`).

Probed (WP17, `questions/wp17.md`):
- A type `2F` meta event with data also ends the track: it is stored as an
  ordinary event, and the track still ends with its own empty
  end-of-track event at the end tick (`midi/end/*`).
- The end tick starts at 0 and becomes the maximum of 0 and every event's
  tick, the empty end-of-track events included; events with negative
  ticks sort before it (`midi/ticks/*`).
- The reader never resets the stream, whatever the outcome, and reads
  exactly what the format asks, with no read-ahead (every `midi/*` row).
- Data bytes ≥ `80` after a channel status are taken as data, unchecked
  (`midi/running/4`, `midi/status-after/*`).

### 2.2 `AudioSystem.getAudioFileFormat` provider chain

The image installs no extra providers. Providers are tried in this order
(the reverse of `java.desktop`'s `provides javax.sound.sampled.spi.
AudioFileReader` list):

1. WAVE-extensible reader, 2. WAVE-float reader, 3. WAVE (PCM/A-law/µ-law)
reader, 4. MIDI-as-audio reader, 5. AU reader, 6. AIFF/AIFF-C reader.

Each reader starts from byte 0 (marks and resets the stream; the Tika
stream supports unlimited mark). A reader's Unsupported or EOF passes to
the next reader. Any other throwable escapes and fails the parse. If all
decline, `UnsupportedAudioFileException` is thrown (Tika swallows it).

Accepted results map to Tika metadata (Tika logic, listed for
completeness): file type WAVE → `audio/vnd.wave`, AU → `audio/basic`,
AIFF/AIFC → `audio/x-aiff`, MIDI → none; `channels`; `samplerate`
(`Float.toString`) and `xmpDM:audioSampleRate` (Java `(int)` of the float:
NaN → 0, saturating) unless the rate is exactly −1; `bits`;
`xmpDM:audioSampleType` for 8/16/32; `encoding` (`PCM_SIGNED`,
`PCM_UNSIGNED`, `PCM_FLOAT`, `ULAW`, `ALAW`); then the format properties.

All skips below go through the skip-fully stream: a skip past the end is
EOF (→ decline); a negative skip is `IllegalArgumentException` (escapes,
fails the parse) — but `DataInputStream.skipBytes` with a count ≤ 0 skips
nothing and never calls `skip`.

#### 2.2.1 RIFF chunk walking (readers 1 and 2)
- The root header: leading 0x00 bytes are skipped; then a 4-byte id, a
  32-bit **unsigned** little-endian size, and for ids `RIFF`/`LIST` a
  4-byte form type. The root must be `RIFF` with form type `WAVE`, else
  Unsupported. The root's size limits everything read inside it (reads
  beyond it see end of data).
- Sub-chunks are read sequentially: before opening the next, the rest of
  the current chunk is skipped (a chunk's size limits reads inside it).
  Opening a chunk skips leading 0x00 bytes (so a zero pad byte after an
  odd-sized chunk is absorbed — chunks are **not** otherwise padded to
  even size), reads the id and unsigned size, and for `LIST`/`RIFF`
  sub-chunks also the 4-byte type (a `LIST` whose size is < 4 runs out →
  EOF → decline). If no non-zero byte remains, the chunk is empty with an
  empty id.
- Walking continues while the root has bytes left; it stops at the first
  `data` chunk. Every `fmt ` chunk encountered is parsed (the last one
  parsed wins). No `data` chunk, or no `fmt ` before it → Unsupported.
- A field read past the `fmt ` chunk's size → EOF → decline.

#### 2.2.2 WAVE-extensible reader
`fmt ` fields (little-endian): format tag (u16) must be 0xFFFE else
Unsupported (immediately, even if a later `fmt ` would qualify); channels
(u16); sample rate (u32); byte rate (u32, ignored); block align (u16);
bits per sample (u16); extension size (u16) must be 22 else Unsupported;
valid bits (u16) must be ≤ bits else Unsupported; channel mask (u32);
sub-format GUID (u32, u16, u16, 8 bytes).
After the walk succeeds: the GUID must be the KSDATAFORMAT_SUBTYPE_PCM
(first field 1) or _IEEE_FLOAT (first field 3) GUID with the standard tail
`-0000-0010-8000-00AA00389B71` (Microsoft WAVEFORMATEXTENSIBLE docs);
otherwise Unsupported. PCM with 8 bits → `PCM_UNSIGNED`, other PCM →
`PCM_SIGNED`, float → `PCM_FLOAT`. Then, if block align is 0, an
`ArithmeticException` escapes and **fails the parse**. Its message is
"/ by zero" until HotSpot compiles the path, after which the JVM may
throw a preallocated exception with a null message: JVM history. Tika
records only the exception class, so the message is unobservable; froe
reports "/ by zero" (coordinator note, 2026-12-10).
Sample rate = the u32 converted to `float` (round to nearest).
Properties, in the order `properties()` iterates them (probed,
`audio/ext/*`): always `validBitsPerSample` (decimal) first; then, if the
mask is non-zero, `channelOrder` (space-separated names of the set bits
from bit 0 upward: FL FR FC LF BL BR FLC FLR BC SL SR TC TFL TFC TFR TBL
TBC TBR for bits 0–17 — `FLR`, not `FRC`, probed — and `w<k+1>` for a set
bit k ≥ 18, i.e. `w19`…`w32`) and `channelMask` (decimal).

#### 2.2.3 WAVE-float reader
`fmt `: format tag must be 3 else Unsupported; channels; sample rate
(u32); byte rate; block align — 0 → Unsupported; bits. After the walk:
`PCM_FLOAT`, no properties.

#### 2.2.4 WAVE reader (PCM, A-law, µ-law)
Sequential, not chunk-limited:
- 4-byte `RIFF`, a 32-bit size (ignored), 4-byte `WAVE`; mismatch →
  Unsupported (the magic checks happen after all 12 bytes are read).
- Find `fmt `: read 4-byte ids; for any other id read a little-endian
  signed 32-bit length, add 1 if it is odd and positive, skip it (≤ 0
  skips nothing).
- `fmt `: length (signed LE 32); format tag (LE 16): 1 → PCM_SIGNED,
  6 → ALAW, 7 → ULAW, else Unsupported; channels (LE signed 16) ≤ 0 →
  Unsupported; sample rate (LE signed 32; negative values pass through and
  become negative floats); byte rate and block align ignored; bits (LE
  signed 16) ≤ 0 → Unsupported; PCM with 8 bits → PCM_UNSIGNED. The
  excess is computed in `int` arithmetic with the chunk's 8-byte header
  counted: `(length + 8) − 24`, skipped when `length + 8 > 24` (no even
  padding of the `fmt ` chunk itself). A length from `0x7FFFFFF8` to
  `0x7FFFFFFF` wraps negative and skips nothing, so `data` is looked for
  right after the 16 bytes; `0x7FFFFFF7` skips and runs out (probe
  `audio/fmt-length/*`).
- Find `data` the same way as `fmt ` (odd lengths padded), then read its
  4-byte length (must be present).

#### 2.2.5 MIDI-as-audio reader
Runs §2.1 over the skip-fully stream. A sequence → format: 2 channels,
44100 Hz, 16 bits, PCM_SIGNED, no file type mapping. Invalid → Unsupported;
EOF → decline; `IllegalArgumentException` (header length < 6) escapes.

#### 2.2.6 AU reader (Sun/NeXT `.snd`, big-endian only)
Magic `.snd` else Unsupported; header size (signed 32) < 24 →
Unsupported; data size ignored; encoding; sample rate ≤ 0 → Unsupported;
channels ≤ 0 → Unsupported; encoding 1 → ULAW 8, 2 → PCM_SIGNED 8,
3 → 16, 4 → 24, 5 → 32, 6 → PCM_FLOAT 32, 7 → PCM_FLOAT 64, 27 → ALAW 8,
else Unsupported; skip header size − 24; frame size
`((bits + 7) / 8) × channels` overflowing 32-bit → Unsupported.

#### 2.2.7 AIFF / AIFF-C reader
`FORM` else Unsupported; a 32-bit size (ignored); form type: `AIFC` means
AIFF-C, **anything else** is treated as plain AIFF. Then chunks (id,
signed 32-bit length), no even padding:
- `COMM`: length < 18 (AIFF) or < 22 (AIFF-C) → Unsupported; channels
  (u16) 0 → Unsupported; frame count ignored; bits (u16) outside 1..32 →
  Unsupported; sample rate = 80-bit extended (below) narrowed to `float`;
  AIFF-C: compression id `NONE` → PCM_SIGNED, `ulaw` → ULAW with bits
  forced to 8, else Unsupported. Encoding for AIFF is PCM_SIGNED (8-bit
  included). A later `COMM` replaces an earlier one.
- `SSND`: read two 32-bit ints, stop.
- Others (including `FVER`): skipped.
- After each chunk, skip `length − bytes consumed` if positive (18 or 22
  for `COMM`).
- No `COMM` before `SSND` → Unsupported.
Extended → double (Apple SANE layout, but **the sign bit is not treated as
a sign**: the 16-bit exponent field is read unsigned): exponent 0 and
mantissa 0 → 0.0; exponent 0x7FFF → 3.4028234663852886E38 (= `(double)
Float.MAX_VALUE`); otherwise `hi × 2^(E−16383−31) + lo × 2^(E−16383−63)`
where `hi`/`lo` are the unsigned upper/lower 32 mantissa bits and the
powers of two are exact (`Math.pow(2, k)`: subnormal/zero below the
normal range, +∞ above). A large exponent yields `0 × ∞ = NaN` whenever
**either** 32-bit mantissa half is zero (probed over 33 exponents × 14
mantissas, `audio/aiff-rate/*`).

## 3. Public references

- MMA "Standard MIDI Files 1.0" (RP-001); `javax.sound.midi.MidiSystem`,
  `Sequence` (division constants), `Track.add`, `MetaMessage` Javadoc.
- `javax.sound.sampled.AudioSystem.getAudioFileFormat`,
  `AudioFileFormat`, `AudioFormat` (`properties()`, `NOT_SPECIFIED`),
  `AudioFormat.Encoding` Javadoc; `java.util.ServiceLoader` (provider
  discovery).
- Microsoft "Multimedia Programming Interface and Data Specifications 1.0"
  (RIFF/WAVE), WAVEFORMATEXTENSIBLE documentation (channel mask bits,
  sub-format GUIDs).
- Apple "Audio Interchange File Format 1.3" and AIFF-C draft (1991);
  Sun `audio_filehdr` (.au) format description.
- IEEE 754 (80-bit extended), JLS §5.1.3 narrowing.

## 4. Black-box probe plan

In the image (`java -Djava.awt.headless=true Probe.java`):
1. `ProviderOrder.java`: print `ServiceLoader.load(AudioFileReader.class)`
   order as `AudioSystem` sees it (e.g. by feeding a file every reader
   accepts and checking which `getType()` wins: a WAVE that is valid both as
   extensible-PCM and plain PCM is impossible, so instead wrap
   `AudioSystem.getAudioFileFormat` and record which reader class first
   returns via a stack-capturing `InputStream`).
2. `MidiProbe.java`: for the existing generator corpus
   (`tests/fixtures/tika/midi/GenMidi.java`, `Mutate.java`) plus crafted
   cases (each rule of §2.1: header length 0..8 and negative, format
   −1/0/1/2, division edge values 0, 0x8000, 0xE7xx, 0xE3xx; running
   status at track start; 0xF1–0xFE statuses; meta type 0x7F/0x80;
   lengths with 5+ VLQ bytes and > 2^31; tracks of length past EOF; chunk
   lists with foreign chunks; equal/negative ticks; EOT with data), print
   the outcome class, track count, division, and per track the list of
   (tick, meta type, hex data). Run each with both stream kinds
   (`TikaInputStream` and a skip-fully wrapper) and record bytes consumed.
3. `AudioProbe.java`: for the existing `tests/fixtures/tika/audio`
   generator corpus plus crafted cases per §2.2 rule, print the
   `AudioFileFormat` fields and `properties()` in iteration order, or the
   escaping throwable, or "unsupported".
4. Compare against Tika end-to-end via `extract.jsp` (already captured in
   the `.expected` files).

## 5. Existing froe tests and fixtures that must keep passing

- `crates/froe/tests/tika_midi_tests.rs` with
  `crates/froe/tests/fixtures/tika/midi.zip` (563 vectors; generator
  `tests/fixtures/tika/midi/GenMidi.java`, `Mutate.java`, README).
- `crates/froe/tests/tika_audio_tests.rs` with
  `crates/froe/tests/fixtures/tika/audio.zip` (581 vectors; generator
  `tests/fixtures/tika/audio/GenAudio.java`, `Mutate.java`, README).
- `crates/froe/src/tika/midi/smf.rs` unit test `events_keep_tick_order`
  (black-box expectation; move with the rewrite).
- Embedded-document paths that reach these parsers (`tika_parse_tests.rs`,
  `tika_reuse_tests.rs`) where they include audio/MIDI vectors.

## 6. Acceptance criteria

- Every vector in both corpora reproduces exactly (status and text at all
  four write limits), as today.
- The §4 probe outputs (new, larger corpora) match field for field,
  including bytes consumed / past-end flags that froe's stream model uses.
- The 64 MiB heap refusal for over-long MIDI tracks is preserved.
