# Clean-room specification: `java.util.Random` (seeded, exact sequence)

`java.util.Random`'s generator is a **published algorithm**: its Javadoc
specifies the seed scrambling, the 48-bit linear congruential step and the
derivation of `nextInt(bound)` and `nextLong()` exactly, "for the sake of
portability" (class description). Implement from the Javadoc; no JDK source
is needed or permitted.

## 1. Scope

| Consumer (under `crates/froe/src/`) | API used | Why exactness matters |
|---|---|---|
| `writer/content_edit/session/values.rs` (one generator per content-edit batch, seeded by a generated, recorded `counter-seed`) | `new Random(seed)` | plan, apply and `--generated` replay of a batch must draw identical counter values and names |
| `writer/index/approximate_counter.rs` (`CounterRandom` for the seeded generator) | `nextInt(bound)` for bound = 100 and bound = `max(100, 2·max)/100`; `nextLong()` twice per counter property name | same as above; the counter name is froe's own version-4 UUID text built from the two `nextLong` values (high word, low word), version nibble forced to 4 and IETF variant bits set — froe's design, not `UUID.randomUUID` |
| `tika/pdf/text/bidi/tests.rs` (test only; has its own private copy) | `new Random(20261209)`, `nextInt(bound)` | regenerates the random strings of the recorded vector file made by `PdfBidiVectors.java` in the image |
| `tests/fixtures/tika/generator/GenPdfParser.java`, `gen_ops.py` | — (Java / Python side generators) | fixtures only |

Not needed: `nextDouble`, `nextFloat`, `nextGaussian`, `nextBytes`,
`nextBoolean`, streams, `setSeed` after construction, thread safety, the
unseeded constructor, `nextInt(origin, bound)`, `nextLong(bound)`.

Note on a consumer wrapper: `approximate_counter.rs` used to return 0
**without drawing** when asked for a bound ≤ 1. That was fixed in WP-L; it
now consumes the draw, and its test pins the image's stream (seed 42:
`nextInt(1)` = 0, then `nextInt(100)` = 63, 48). The generator itself must
behave as below (`nextInt(1)` consumes one draw and returns 0).

## 2. Required behaviour (all from the Javadoc of JDK 21 `java.util.Random`)

* State: 48 bits.
* Construction with `seed` (64-bit signed): state = (seed XOR 0x5DEECE66D)
  AND (2^48 − 1) (Javadoc of `Random(long)` / `setSeed(long)`).
* Step `next(bits)` (1 ≤ bits ≤ 32): state = (state × 0x5DEECE66D + 0xB) AND
  (2^48 − 1), 64-bit wrapping arithmetic; result = the top `bits` bits of the
  48-bit state, i.e. state shifted right (unsigned) by 48 − bits, taken as a
  signed 32-bit integer (so `next(32)` can be negative) (Javadoc of `next(int)`,
  Knuth TAOCP vol. 2 §3.2.1).
* `nextInt(bound)`, bound > 0 — exactly the procedure printed in the Javadoc
  of `nextInt(int)`:
  * if bound is a power of two: one draw r = next(31); result =
    (bound × r) shifted right by 31 (64-bit product), i.e. the high bits;
  * otherwise: draw r = next(31), candidate = r mod bound; if
    r − candidate + (bound − 1) overflows 32-bit signed arithmetic (is
    negative), reject and draw again; else return candidate. The number of
    draws consumed is therefore variable.
  * bound ≤ 0: `IllegalArgumentException` with message `bound must be
    positive` (probe-confirmed). froe callers never pass it; an implementation
    may reject it as a programming error.
* `nextLong()`: (next(32) as signed 64-bit, shifted left 32) + next(32) as
  signed 64-bit (sign-extended second half, 64-bit wrapping add) — Javadoc of
  `nextLong()`.

## 3. Public references

* JDK 21 Javadoc, `java.util.Random`: class description (48-bit seed, linear
  congruential formula, portability guarantee), `Random(long)`, `setSeed(long)`,
  `next(int)`, `nextInt(int)`, `nextLong()`.
* D. E. Knuth, *The Art of Computer Programming*, vol. 2, §3.2.1.

## 4. Black-box probe plan

In the pinned image (`java Probe.java`): for seeds {0, 1, −1, 42, −7,
123456789012345, Long.MIN_VALUE, Long.MAX_VALUE, 20261209} and 10 000 random
seeds from a fixed meta-seed, print a fixed script of draws: `nextInt(b)` for
b ∈ {1, 2, 3, 10, 64, 100, 100000, 2^30, 2^30+1, Integer.MAX_VALUE} (the
non-power-of-two large bounds exercise rejection), interleaved with
`nextLong()`; also print `new Random(1).nextInt(0)`'s exception. Diff the
implementation's output against the dump. Already probe-confirmed this
session: `new Random(42).nextInt(100)` = 30, `new Random(42).nextInt(1)` = 0,
`nextInt(0)` → `java.lang.IllegalArgumentException: bound must be positive`.

## 5. Existing tests that must keep passing

* `crates/froe/src/java/random.rs::draws_match_the_images_jdk` — seeds 42, −7,
  123456789012345; draws nextInt(100), nextInt(3), nextInt(64), nextInt(1),
  nextLong ×2, nextInt(100000); expected values printed by the image's JDK
  (e.g. seed 42 → 30, 0, 43, 0, 5694868678511409995, 5111195811822994797, 55519).
* `crates/froe/src/writer/index/approximate_counter.rs::a_seeded_counter_replays`.
* `crates/froe/src/tika/pdf/text/bidi/tests.rs` (vector digests over
  `tests/fixtures/tika/pdf-text/bidi-vectors.txt`).
* Content-edit replay tests that pin `counter-seed` values.

## 6. Acceptance criteria

1. Implementation written from the Javadoc formulas only.
2. Byte-identical output for the whole probe dump of §4.
3. §5 tests pass unchanged; the bidi test uses the shared implementation
   instead of its private copy (optional consolidation).
