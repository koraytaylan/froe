# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |
| WP2 | Agent session, number text | 2026-12-10 | Yes (see WP2 below) | None asked; 6 probe corrections in `questions/wp2.md` | `wp2-number-text/` | Pending |

## Detail template

Copy this section for each work package.

```markdown
### WPn — <scope>

- **Spec(s):** spec-....md
- **Implementer session(s) and dates:** ...
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or its
  history, no quarantined document, no dirty-room tool, and no reflection
  into JDK internals in probes.
- **Questions asked:** `questions/wpn.md`: Qn, ... (or "none")
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/<dir>/*.java`
- **Vector files:** each file with its manifest line, case count and seed
- **Contamination incidents:** none, or what happened, when, and the
  coordinator's decision
- **Similarity review:** analyst session, date, result ("clean", or the
  regions rewritten independently)
```

## WP0 — Differential harness

- **Spec:** process.md §4 and §8. This package has no `spec-*.md`.
- **Implementer session and date:** one clean-room agent session, 2026-12-10.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1: no OpenJDK source, no R-entry port file or its history,
  no quarantined document, and no dirty-room tool. `inventory.md` was read
  only for its table of paths and names, to learn which files to avoid.
- **Incidental exposure:** The session read the module doc comment of
  `crates/froe/src/zlib/mod.rs`, while checking whether the kept inflate
  engine was reachable for decompressing vectors. That file is not an
  R-entry, but its doc comment describes the R12 and R13 drivers
  (`Inflater`, `Deflater`) at the level of their public Java behaviour. It
  shows no code from them. To be conservative, the coordinator should not
  assign WP6 (zip) to this session. No other area is affected.
- **Questions asked:** none.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/harness-example/HarnessExampleProbe.java`.
  It is public API only, using `String.hashCode`, `Integer.toString(int,
  int)`, `Objects.checkIndex` and the identity of strings.
- **Vector files** (both produced by `harness-example/vectors.manifest`):
  - `harness-example.tsv`: 87 hand-picked cases;
  - `harness-example-fuzz-seed-20261210.tsv.gz`: 5,000 `String.hashCode`
    cases, seed 20261210.
- **Similarity review:** not applicable. WP0 replaces no R-entry.

## WP2 — Number text

- **Spec:** `spec-java-number-text.md`.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no R28/R29 port body or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in the probe. `inventory.md` was read only
  for its tables of paths, names and callers (R28, R29, the keep rows for
  the number helpers, §3's data line and the §4 quarantine list).
- **How the R-entry code was removed without reading it:** the three R
  functions (`custom/java.rs` `parse_int`, `jlang/mod.rs` `parse_int`,
  `java/numbers.rs` `parse_java_i32`), and the keep-classified
  `float_to_string`/`double_to_string` that share `jlang/mod.rs`, were cut
  by a script that located each item by its signature line (found with
  `grep` for the function name, which shows only that line) and its doc
  comment, and replaced the span with a delegation to the new module,
  printing only line counts. A now-unused import the compiler named was
  deleted the same way. The bodies, and the module doc comments of those
  three files, were not displayed. The coordinator should check those
  module doc comments for prose that still describes the removed code.
- **Incidental exposure:** the keep-classified `tika/javanum/mod.rs` (read
  as a caller, permitted by §2.2.6) had a module doc comment naming two
  JDK-internal identifiers of the `toString` algorithm. Nothing from it was
  used; the new module was already written and its two-digit rule comes
  from spec §2.2. That doc comment was replaced, since the `toString` code
  it described now delegates to the new module.
- **Public references:** the Java SE 21 Javadoc listed in spec §6; Rust
  `core::fmt` documentation (`{:e}`, `{:.1e}`) and `str::parse::<f32|f64>`;
  Unicode 15.0 `Nd` digit runs, taken from the probe's own digit table.
- **Questions asked:** none; probe corrections are in `questions/wp2.md`.
- **New module:** `crates/froe/src/java_number/` (public as
  `froe::java_number`). It serves every `Double`/`Float.toString` consumer
  except the segment store (see the residual divergence below), and
  R28/R29. The other independent `parseInt`/`parseDouble`/`BigDecimal`
  helpers (keep-classified) were not re-pointed.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp2-number-text/NumberTextProbe.java`.
- **Vector files** (all produced by `wp2-number-text/vectors.manifest`;
  seeded files use seed 20261210):
  - `hand.tsv`: 3,525 hand-picked cases (toString specials and the spec's
    subnormal lists, `valueOf(double)`, the parse grammar list, integer
    boundaries and radices, the digit tables over all BMP units,
    `BigDecimal` constructor, `compareTo` and layout sweeps);
  - `double-sweep.tsv.gz`: 20,795 cases (significands 0–4096 of exponent
    fields 0 and 1, ±; every power of ten 1e-325…1e308 ±3 ulp; 1e-3 and
    1e7 ±5 ulp);
  - `float-sweep.tsv.gz`: 16,959 cases (the same shape for `float`);
  - `double-fuzz-seed-20261210.tsv.gz`, `float-fuzz-seed-20261210.tsv.gz`:
    20,000 random bit patterns each;
  - `parse-fuzz-seed-20261210.tsv.gz`: 10,000 inputs × (`parseDouble`,
    `parseFloat`) = 20,000 cases (random decimals of 1–40 digits, exact
    `double`/`float` halfway points ± one unit in the 40th digit, grammar
    soup, hexadecimal literals);
  - `int-fuzz-seed-20261210.tsv.gz`: 10,000 inputs × (`parseInt`,
    `parseLong`) = 20,000 cases;
  - `bigdecimal-fuzz-seed-20261210.tsv.gz`: 10,000 cases;
  - `valueof-fuzz-seed-20261210.tsv.gz`: 10,000 cases;
  - `float-digest-{000-064,064-128,128-192,192-256}.tsv`: 256 FNV-1a
    digests, one per block of 2^24 `float` bit patterns, covering all 2^32.
    CI checks block 0 (every subnormal); the ignored test
    `every_float_bit_pattern_prints_as_java_prints_it` checks all 256 in
    release (run 2026-12-10: all match, 83 s).
- **Full local parity run** (uncommitted; `the_local_parity_corpora_match_java`
  with `FROE_WP2_PARITY_CORPUS`), 2026-12-10, every case conforms:
  10 × `double-fuzz SEED 1000000` (seeds 20261211–20261220, 10^7 random
  doubles); `float-fuzz 20261211 1000000`; `parse-fuzz 20261211 1000000`
  (2 × 10^6 cases); `int-fuzz 20261211 1000000` (2 × 10^6 cases);
  `bigdecimal-fuzz 20261211 1000000`; `valueof-fuzz 20261211 100000`.
- **Residual divergence, segment store (needs the owner's decision):**
  `content/property.rs` `double_to_text`, the segment store's independent
  `Double.toString`, was left untouched because the brief allows unifying
  it only if its output stays byte-identical. It does not: it takes Rust's
  tie-break (upwards) where Java takes the even candidate, and differs
  from the image's `Double.toString` on 2,431 of the 10^7 random doubles
  above (for example `43157a64a4d2830d`: froe `1.5113867978753953E15`,
  Java `1.5113867978753952E15`; also `dtoa/430c6bf526340002` in
  `double-sweep.tsv.gz`). Delegating it to
  `froe::java_number::double_to_string` fixes this, but changes the bytes
  froe writes for those values (towards what Oak writes).
- **Contamination incidents:** none.
- **Similarity review:** pending.
