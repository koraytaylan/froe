# Clean-room differential harness (WP0)

Every clean-room work package proves its Rust module against black-box
observations of the pinned JDK, using the shared harness that
[`process.md`](process.md) §4 describes. This page is the user guide. The
worked example under `crates/froe/tests/fixtures/clean-room/harness-example/`
shows the whole loop: a probe, its committed output, and a passing Rust test.

| Piece | Path |
|---|---|
| Probe runner | `crates/froe/tests/fixtures/clean-room/run-probe.sh` |
| Public-API probe lint | `crates/froe/tests/fixtures/clean-room/lint-probes.sh`, reading `forbidden-probe-patterns.txt` |
| Rust vector loader and comparator | `crates/froe/tests/clean_room/` (`mod clean_room;` in a test binary) |
| Worked example | `harness-example/HarnessExampleProbe.java`, `crates/froe/tests/clean_room_harness_tests.rs` |
| Provenance log | [`provenance.md`](provenance.md) |
| Question logs | [`questions/`](questions/) |

## 1. The loop

1. **Write a probe.** A probe is a single-file Java 21 program (`java
   Probe.java`) that uses only public, documented `java.*` and `javax.*` API
   (process.md §2.1.5). Start from `HarnessExampleProbe.java`. Copy its
   nested `Vectors` class, everything below the "Copy everything below"
   line, unchanged: a single-file program cannot import a shared helper.
   Put the probe in a directory named for the work package, for example
   `crates/froe/tests/fixtures/clean-room/wp2-number-text/`.
2. **List its runs** in a `vectors.manifest` next to it. Each line is
   `PROBE OUTPUT [ARGS...]`, with paths relative to the manifest. The
   manifest records how every committed vector file was produced.
3. **Run it** in the pinned image:

   ```console
   $ timeout 900 crates/froe/tests/fixtures/clean-room/run-probe.sh \
         --manifest crates/froe/tests/fixtures/clean-room/wp2-number-text/vectors.manifest
   ```

   You can also run a single probe:
   `run-probe.sh [--timeout SECONDS] Probe.java out.tsv[.gz] [ARGS...]`.
4. **Commit** the probe, the manifest and the output together.
5. **Test the Rust side** with `clean_room::load` and `compare` (§4).

## 2. The probe runner

`run-probe.sh` needs podman with the pinned image already pulled:
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`,
which ships Temurin 21.0.10+7. For each run, the script:

- **lints the probe first** and refuses to run it if it uses a forbidden marker;
- **copies the probe** into a private (`0700`) scratch directory under
  `$TMPDIR`, mounted read-only at `/probe`;
- **runs the container**: `podman run --rm --pull=never --network none`, under
  `timeout` (default 600 s, change it with `--timeout`; the run is killed 15 s
  after the deadline). The container also gets a read-only root, a 256 MiB
  `/tmp` tmpfs, `--memory 2g`, `--pids-limit 512`, `-Xmx1g` and
  `--platform linux/amd64`, which is the image's only platform. On Apple
  silicon the image runs under emulation;
- **names the container** and removes it with `podman rm --force` on every
  exit path, including timeout and Ctrl-C. The run fails if the container
  still exists afterwards;
- **checks the output** ends with the `# end: N` trailer. Only then does it
  move the output into place atomically, so a failed run leaves the previous
  file untouched. Output named `*.gz` is written with `gzip -9 -n`, so
  rerunning a deterministic probe produces byte-identical files.

On macOS, podman machine shares only some host paths with its VM. The
default `$TMPDIR` (`/var/folders/...`) and `/private/tmp` both work.

## 3. Vector file format

The format is ASCII text, one record per line:

```text
# probe: HarnessExampleProbe
# java.version: 21.0.10
# java.vendor: Eclipse Adoptium
# java.runtime.version: 21.0.10+7-LTS
# seed: 20261210                       (seeded corpora only)
case_id	input	result	exception_class	exception_message
objects-check-index/2/3	2,3	2	\N	\N
objects-check-index/3/3	3,3	\N	java.lang.IndexOutOfBoundsException	Index 3 out of bounds for length 3
# end: 2
```

- **Metadata.** `# key: value` lines come before the header. `Vectors` always
  writes the probe name and the Java version properties. Add more with
  `vectors.metadata(key, value)` before the first case.
- **Rows.** Each row records either a return or a throw:
  - a **return** has `exception_class` and `exception_message` both `\N`. Its
    `result` is the escaped `String.valueOf(value)`, or `\N` for `null`;
  - a **throw** has `result` = `\N`, `exception_class` = `getClass().getName()`,
    and `exception_message` = the escaped `getMessage()`, or `\N` for a `null`
    message.

  `Vectors.run(caseId, input, action)` decides which. It catches every
  `Throwable`.
- **Escaping.** Printable ASCII other than `\` stands for itself. `\\`, `\t`,
  `\n` and `\r` are escapes, and every other UTF-16 code unit is written
  `\uXXXX` in upper-case hex. Escaping works per code unit, so lone
  surrogates survive. A field that is exactly `\N` is `null`; escaped text can
  never produce it, because a real backslash is always doubled.
- **Input column.** The probe chooses the form: escaped text
  (`Vectors.escape`), lower-case hex for bytes (`Vectors.hex`), or a composite
  form documented in the probe, such as `index,length`.
- **Results that are not strings.** Format these in the probe so the text is
  stable, for example with `Arrays.toString`, hex, or `Double.toHexString`
  where bit patterns matter.
- **Trailer.** `# end: N` is the row count. A missing or wrong trailer means
  the output was truncated, and the loader refuses the file. Case ids must be
  unique.

## 4. Rust side

`crates/froe/tests/clean_room/` is a module that test binaries include:

```rust
mod clean_room;

use clean_room::{Case, Outcome};

fn checked_index(case: &Case) -> Outcome { /* call the Rust implementation */ }

#[test]
fn check_index_matches_java() {
    clean_room::load("harness-example/harness-example.tsv")
        .compare_prefix("objects-check-index/", checked_index)
        .assert_conforms();
}
```

**Loading.** `load(path)` takes a path relative to
`crates/froe/tests/fixtures/clean-room`. It inflates `*.gz` with the
harness's own RFC 1951/1952 decoder (`gzip.rs`) and checks the CRC-32 and
length. It then parses and validates the file and panics on any defect.
The decoder deliberately does not use `froe::zlib`: the crate's `Inflater`
driver is itself a rewrite target (R12), and the harness must keep working
while that driver is stubbed out at cut-over.

**Inputs.** `Case::input_text()` returns Rust text. `input_utf16()` returns
UTF-16 units, lone surrogates included. `input_bytes()` decodes hex, and
`case.input` is the raw column.

**Outcomes.** Build what the Rust side did with these constructors:

- `Outcome::returned(text)`;
- `returned_display(value)`;
- `returned_utf16(units)`;
- `returned_null()`;
- `threw(class, message)`;
- `threw_without_message(class)`.

Comparison runs on the escaped forms, so it is exact.

**Comparing.** `compare(f)` runs over every case and `compare_prefix(prefix,
f)` over the cases whose ids start with `prefix`. Both compare `result`,
`exception_class` and `exception_message` separately. `assert_conforms()`
panics with a report like this:

```text
harness-example/harness-example.tsv (cases objects-check-index/*): 5 of 7 cases diverge (15 fields)
  objects-check-index/3/3 (line 76) input "3,3": result expected "\\N", actual "3"
  objects-check-index/3/3 (line 76) input "3,3": exception_class expected "java.lang.IndexOutOfBoundsException", actual "\\N"
  ...
```

It lists the first 20 divergent fields, then a count of the rest. It also
fails when no case was selected, so a misspelt prefix cannot pass
vacuously.

## 5. Seeded fuzz corpora

Fuzz inputs come from the probe, never from Rust, so that both sides see the
same inputs (process.md §4.2):

1. **Take a seed and a count as arguments.** The example's form is `fuzz SEED
   COUNT`. Generate inputs with `java.util.SplittableRandom(seed)`. Its
   Javadoc promises identical sequences for the same seed only within one
   program. In practice the pinned image reproduces the example's corpus
   byte for byte. Either way, the recorded file is the authority, not the
   generator.
2. **Record the seed** as metadata: `vectors.metadata("seed", ...)`.
3. **Write each generated input into the input column**, so the Rust test
   reads inputs from the file and never re-implements the generator.
   `VectorFile::seed()` returns the recorded seed.
4. **Size the committed corpus.** Commit a fixed subset as `.tsv.gz`; the
   example has 5,000 cases in about 200 KB. This is the subset CI keeps. Run
   the full 10^5 or 10^6 parity corpus locally with a larger COUNT into an
   uncommitted file, or into a separate manifest line if its compressed size
   is reasonable. Record each run's seed and count in the provenance log.

## 6. Public-API probe lint

`forbidden-probe-patterns.txt` lists the markers of non-public API, matched
as fixed strings: `jdk.internal`, `sun.` (which also catches `com.sun.`),
`setAccessible`, `--add-` and `privateLookupIn`. Two gates read this list:

- **`lint-probes.sh [PATHS...]`** checks every `*.java` under the given paths,
  defaulting to the clean-room fixture tree. `run-probe.sh` calls it before
  every run, and CI runs it as a step.
- **`probes_use_only_public_api`** in `clean_room_harness_tests.rs` makes the
  check part of the ordinary test suite.

The lint is deliberately coarse: a comment that mentions a forbidden
package also fails. Reword the comment rather than weakening the list.

## 7. Logs

- **Provenance.** [`provenance.md`](provenance.md) gets one row per work
  package (process.md §3).
- **Questions.** `questions/<wp>.md`, created from
  [`questions/TEMPLATE.md`](questions/TEMPLATE.md), holds a package's
  questions and the analyst's behaviour-only answers (process.md §2.3).
- **Module headers.** Each new module's header names its spec, its public
  references and its probe corpus, and states "written clean-room; no JDK
  or prior-port source consulted".
