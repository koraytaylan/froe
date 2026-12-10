# Question log: WP4b — charsets part B

This is the question log for WP4b ([`process.md`](../process.md) §2.3,
§8): the multi-byte charset families (double-byte, EUC, ISO-2022,
GB18030, HKSCS, ISCII, JIS X 0213, `x-JISAutoDetect`), their REPLACE and
REPORT behaviour, flush, and where a full output stops a decode.
Spec: [`spec-java-charsets.md`](../spec-java-charsets.md), part B
(§2.3.4–§2.3.17).

The implementer asked no questions of an analyst. Black-box probes through
the WP0 harness settled every point the spec left open. The probes are
`MultiByteProbe.java` and `MultiByteReaderProbe.java` in
`crates/froe/tests/fixtures/clean-room/wp4b-charsets/`. Each answer below
names the vectors that pin it. Where a probe contradicted the spec, the
probe won (process.md §2.3); those cases are listed under Corrections.

## Behaviour settled by probe (no question needed)

- **Tables.** Every charset's mapping is recorded by decoding, from each
  state, every byte path the decoder accepts as one step, up to four
  bytes. That covers every double-byte, EUC, HKSCS and IBM-EUC form, and
  the ISO-2022 escapes. GB18030's four-byte forms are recorded by linear
  index as runs. Data: `src/java_charset/data/multi-byte.tsv` and
  `gb18030.tsv`; the cells are replayed through the decoder by
  `stateless_tables_replay_through_the_decoder`.
- **Error versus full output under REPORT (spec §2.2 asks WP4b to probe
  this).** The order is recorded per table cell: the `!` suffix in the
  data marks cells where a decode with no output room reports overflow
  rather than the error, or rather than waiting.
  - The DB family reports overflow first: before an error, and before
    waiting on a lead byte.
  - EUC-JP, EUC-TW, HKSCS, IBM-EUC and SJIS-0213 report the error first.
  - ISO-2022-JP in katakana mode: bytes `60`–`7F` overflow first, while
    bytes `80`–`FF` report malformed 1 first.

  Pinned by `cases.tsv.gz` and the `*-report` readers of
  `reader.tsv.gz`.
- **ISO-2022-JP state.**
  - There is one mode (ASCII, Roman, katakana, JIS X 0208, JIS X 0212)
    plus a saved mode.
  - `0E` saves the mode and enters katakana; `0F` restores the saved
    mode.
  - Escapes set the mode only.
  - `ESC $ @` and `ESC $ B` decode the same pairs.
- **ISO-2022-CN state.**
  - Escapes that fail also set the SO designation back to GB 2312: a
    malformed or unmappable escape, and `ESC N`/`ESC O` characters.
  - The shifted flag survives every escape.
  - The single-shift designations (`ESC $ * H`, `ESC $ + I`) do not
    change how later bytes decode.

  `x-ISO-2022-CN-CNS` and `x-ISO-2022-CN-GB` behave the same way.
- **ISO-2022-KR.** `ESC $ ) C` changes nothing, whether shifted or not.
- **x-ISCII91 as a state machine.** Feeding single bytes from a fresh
  decoder reaches 217 states that behave differently. That count includes
  what each state does with full output, and what its flush writes. Data:
  `src/java_charset/data/iscii.tsv` (`MultiByteProbe machine
  x-ISCII91`). Checked on every pair (`iscii-pairs.tsv.gz`, which also
  records the `InputStreamReader` result) and by fuzz.
- **x-JISAutoDetect's candidates.** These are the image's plain
  `Shift_JIS` and `EUC-JP`, not `windows-31j`:
  - `87 40`, `F0 40` and `FA 40` are malformed 1;
  - `81 60` decodes to U+301C.

  Pinned by `cases.tsv.gz` (`case/x-JISAutoDetect/...`). The guess is
  made from the window §2.3.15 describes. For a whole-array decode split
  at k (the `S<k>` field), the window is the bytes before the split.

## Open points (owner's acceptance needed)

Both points were settled on 2026-12-10. O2 is a coordinator decision:
"Big5's F9D6–F9DC change after the JVM has used x-Big5-Solaris is JVM
history (a decided cause per the owner's rules); froe reproduces a fresh
JVM". The analyst recorded it in spec §2.3.4 and in plan 0012's SCOPE.md.
O1 is recorded in spec §2.3.14.

- **O2 — `Big5` depends on the JVM's history.** In a fresh JVM, `Big5`
  rejects these sequences:
  - `F9 D6`–`F9 DC`: `F9` is malformed 1, and the next byte starts a new
    step;
  - for example, `F9 D9` decodes to `FFFD FFFD`.

  After any decode with `x-Big5-Solaris` in the same JVM, `Big5` maps the
  seven sequences as `x-Big5-Solaris` does: `F9 D6`–`F9 DC` decode to
  U+7881, U+92B9, U+88CF, U+58BB, U+6052, U+7CA7 and U+5AFA, with no
  error. `Charset.forName("x-Big5-Solaris")` alone does not switch it.

  Probe: `MultiByteProbe decode Big5 f9d9 @x-Big5-Solaris @Big5 f9d9
  @x-Big5-Solaris f9d9 @Big5 f9d9 f9d6 f9dc f9dd` gives:
  - `FFFD FFFD` twice;
  - then `58BB`;
  - then `58BB`, `7881`, `5AFA`;
  - and `F9 DD` stays malformed.

  froe implements the fresh-JVM `Big5`, as the step tables and
  `hashes.tsv` record it. A process-wide switch would make froe's output
  depend on the order its own requests arrive in.

  The full fuzz run's 24 divergences are exactly the `Big5` cases that
  decode one of these sequences after the run had used `x-Big5-Solaris`
  (from case 118 on). The committed fuzz subset holds none of them.
  The owner should accept this divergence, or decide that the server's
  JVM must be assumed to have used `x-Big5-Solaris`.
- **O1 — x-ISCII91 `reset()`** (froe does not depend on it). A reset does not appear to clear the held
  character. The table walk, which resets one decoder between paths, saw
  a held character from an earlier path. froe creates a fresh decoder
  for every decode and every reader, and its `reset` returns to the
  initial state, so no froe output depends on this. No vector pins it.

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §2.3.12: "Katakana modes: byte `21`–`5F` -> U+FF40 + byte value" | `MultiByteProbe trie`, `trie/ISO-2022-JP/kana/` in `src/java_charset/data/multi-byte.tsv` | Every byte `00`–`5F` other than `0E`, `0F` and `1B` decodes to U+FF40 + byte value, control bytes included (`0A` -> U+FF4A). `60`–`7F` are malformed 1, and `80`–`FF` malformed 1. The SO state's table equals the `ESC ( I` state's. | Yes: amended by the dirty-room analyst, 2026-12-10. The implementation follows the probe. |
| §2.3.14: "the held character is written before the next character"; "An unmapped byte is unmappable 1, except that when a character is held back the held character is written first" | `MultiByteProbe iscii`, `iscii/...` in `iscii-pairs.tsv.gz` (inputs `a181`, `a1ef`, `ef41`, `f041`) | A held character followed by an unmapped byte writes the held character then U+FFFF, with **no** error under REPORT (`A1 81` -> `0901 FFFF`). Bytes `EF` and `F0` (no held character) write U+FFFD as ordinary output and swallow the next byte (`EF 41` -> `FFFD FFFD`, no error). After a held character, `EF` writes held + one U+FFFD (`A1 EF` -> `0901 FFFD`). | Yes: amended by the dirty-room analyst, 2026-12-10. The implementation follows the probe (state machine data). |
