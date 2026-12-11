# Question log: WP6 — `java.util.zip` drivers (R12–R15)

This is the question log for WP6 ([`process.md`](../process.md) §2.3),
covering [`spec-java-zip.md`](../spec-java-zip.md).

No questions went to the dirty-room analyst. The points the spec left
open or marked "verify by probe" were settled by black-box probes in the
pinned image (`wp6-zip/ZipProbe.java`, public API only). They are
recorded below so the analyst can fold them into the spec.

## Points settled by probe (spec silent or marked "verify by probe")

| Spec reference | What was open | Probe and case ids | Observed behaviour |
|---|---|---|---|
| §2.2 | Counters across a throwing `inflate` | `inflater.tsv.gz`, `inflater/*/flip/*`, `inflater/header/*` | The input consumed and output produced before zlib met the damage stay in `getBytesRead`/`getBytesWritten` and `getRemaining`; a second call throws the same message and consumes nothing more (`Xincorrect header check/2/2/0*2`). |
| §2.4 | Pending output across `reset()` and entries | `zip/exact-multiples/*`, zip fuzz | Reproduced with the flag kept across `reset()`. |
| §3.1 step 5 | Further malformed-name forms | `names.tsv.gz` (152,584 cases: every 1- and 2-byte name, 3- and 4-byte names over 22 leads × 14 tails, mixed prefixes/suffixes with flag bit 11 set and clear, 20,000 seeded random names) | Flag bit 11 never changes the outcome. One rule fits every case, with `i` the lead byte of the first sequence that fails and `n` the bytes from it to the end: a byte that leads nothing (`80`–`C1`, `F8`–`FF`) gives `off i, length 1`; a two-byte lead gives `off i+1, length 1`; a three-byte lead gives `off i, length 3` when three bytes are there, `off i+1, length 1` when two are there and the second is a continuation byte (after `E0`, at least `A0`; `ED A0`–`ED BF` count as plausible), else `off i, length 2`, and `off i+1, length 1` when it is last; `F0`–`F7` give `off i, length 4` when four bytes are there, else `off i, length 1`. |
| §3.1 steps 6–8 | Order of the checks after the name | `zip/encrypted*`, `zip/stored-descriptor-bad-name`, zip fuzz | The name is decoded first, then the encrypted flag, then the descriptor/method check, then the extra field is read. |
| §3.1 step 8 | Tolerance of malformed extras | `zip/zip64-extra-*`, `zip/extra-three-bytes`, zip fuzz | Records are walked from the start; a record whose length runs past the field stops the walk; tag 1 with length < 16 is skipped; every tag-1 record of ≥ 16 bytes supplies both sizes (uncompressed, then compressed), even when only one header field is `0xFFFFFFFF`, and a later such record overrides an earlier one (found by the zip fuzz). |
| §3.2 | `available()` before the first entry and after the last | `zip/*` (`v` tokens) | 1 before the first `getNextEntry`, 1 after each successful `getNextEntry`, 0 after a read returned -1. Closing an open entry inside `getNextEntry` reads it to its end, so it is 0 after a `getNextEntry` that returns null at the end of the archive; a null return itself does not set it back to 1. |
| §3.3 | Reads served from pushed-back bytes | `zip/basic/*` (`s252:252` after the third header) | The read takes the pushed-back bytes and then, if the request is not yet met, reads the source for the rest in the same call (as the `PushbackInputStream` Javadoc says). |
| §3.4 | State after an exception at the end of a DEFLATED entry | `zip/deflated-bad-crc/*`, `zip/descriptor-bad-crc/*` | The entry stays open: every later read, including the one `getNextEntry` makes to close it, runs the end-of-entry steps again (pushing the inflater's unused input back again, re-reading a descriptor), so the second or third attempt can end in `IOException: Push back buffer is full`. A STORED entry whose CRC fails is closed: the next `getNextEntry` reads on. |
| §4 | The reset message | `buffered.tsv.gz` | `java.io.IOException: Resetting to invalid mark`. |
| §5 | Same-value `setLevel`/`setStrategy` | `deflater.tsv.gz`, `deflater/45`, `deflater/65` | Setting the level or strategy the stream already has does not make the next call a parameter change; a change and back (`l7 l6`) does. |
| §5 | Message of the error after `finish()` | `deflater/147`–`deflater/150` | `java.lang.InternalError: stream error`, only when the compression function or strategy changes (a 6 → 9 level change after `finish()` is accepted). Once `finish()` has been called and a deflate call made, the change fails at every later call. |
| §5 | Bad arguments | `deflater/0`–`deflater/44` | Constructor level outside −1..9, `setStrategy` outside 0..2 and a flush other than 0, 2, 3: `IllegalArgumentException` with a null message; `setLevel` outside −1..9: `IllegalArgumentException: invalid compression level`. |

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §5: the parameter-change call "consumes no new input" | `deflater/51` (`l0` mid-stream: `1/1000/3/n`) | When the compression function or the strategy changes on a stream that has started, the call compresses the input given so far with the old settings (zlib `deflateParams` flushing with `Z_BLOCK` over the caller's input), so it does consume it. With no function or strategy change (`l9` from 6, `deflater/55`) it consumes nothing. On a fresh stream it consumes nothing (as the spec says). | Yes: amended by the dirty-room analyst, 2026-12-11 |
| §2.3: "A zero-length output buffer: returns 0 (verify by probe whether input is consumed — zlib makes no progress, so expected none)" | `inflater/text6/raw/1048576/0,3` (`I478;0/425/53/0/`) | zlib progresses through headers and block headers without output space: the zero-length call consumed 53 bytes. | Yes: amended by the dirty-room analyst, 2026-12-11 |
| §3.3: "a read that is served from pushed-back bytes returns only those, verify by probe" | `zip/basic/512` | It reads the source for the rest of the request (see above). | Yes: amended by the dirty-room analyst, 2026-12-11 |
