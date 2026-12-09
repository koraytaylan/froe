# Oak's text extraction for plain text — vectors

What Oak 1.90.0's `FulltextBinaryTextExtractor.newBinary` (Tika 1.28.5
inside the `oak-lucene` bundle) returns for `text/plain`, `text/csv` and
`text/tsv` binaries in the pinned image
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`.
See `docs/analysis/tika-text.md`.

## Files

- `GenerateTextVectors.java` — writes the cases, turns the probe's output
  into `expected.tsv`, and writes the `Math.pow` table (usage in its header).
- `extract.jsp` — the probe: runs `newBinary` itself, via the bundle's class
  loader, over a node with `jcr:mimeType`, `jcr:encoding`, a binary property
  and an index definition with `tika/maxExtractLength`.
- `cases.tsv` (2574 cases, 2638 values) — id, `jcr:mimeType` (`~` none),
  `jcr:encoding`, `maxExtractLength` (`-` none), property name, blob stream
  `available()` behaviour (`R` remaining / `Z` zero), the values as specs
  (format in the generator's header) the Rust test expands identically.
  Covers all 173 charsets' names and aliases plus odd labels in a `meta`,
  each charset decoding generated text and up to ~15 KB of random bytes,
  31 `meta` syntaxes × 7 labels, comments, the 8 KiB detection window, BOMs,
  CSV/TSV/quoted tables around the sniffer's threshold and 20 000-char mark,
  chunk boundaries (4096 / 8192 / 20 000) in UTF-8 and UTF-16, write limits
  (0…200 000, -1, -2), multi-valued properties sharing one `Metadata`,
  declared types, and 600 fixed-seed random cases.
- `expected.tsv` — id, number of values Oak returned, then per value the
  UTF-16BE hex of the text (≤ 64 units, `-` empty) or
  `#<units>:<SHA-256 prefix>`.
- `pow.tsv` — SHA-256 of `Math.pow(n, 0.3)` and `Math.pow(n, 0.2)` bits,
  n = 1..20000; `src/tika_text/data/pow-deltas.bin` holds their ULP offsets
  from the portable `ownPow` the sniffer port uses.

## Regenerating

From `crates/froe`, with `V` a scratch directory:

```sh
IMG=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
T=$PWD/tests/fixtures/tika_text
timeout 300 podman run --rm --network none --entrypoint java -v $T:/w:ro -v $V:/v $IMG \
  /w/GenerateTextVectors.java cases /v/textcases.tsv /v/textprobe.tsv
# The probe: a Sling instance with $V mounted at /vectors.
timeout 60 podman run -d --name froe-tika-probe -p 127.0.0.1:18931:8080 -v $V:/vectors $IMG
# ...wait for Sling to start, then install and run the JSP:
U=http://127.0.0.1:18931
timeout 60 curl -s -u admin:admin -F jcr:primaryType=sling:Folder $U/apps/froetika
timeout 60 curl -s -u admin:admin -F html.jsp=@$T/extract.jsp $U/apps/froetika
timeout 60 curl -s -u admin:admin -F jcr:primaryType=nt:unstructured \
  -F sling:resourceType=froetika $U/content/froetika
timeout 590 curl -s -u admin:admin 'http://127.0.0.1:18931/content/froetika.html?cases=textprobe'
timeout 60 podman rm -f froe-tika-probe
timeout 300 podman run --rm --network none --entrypoint java -v $T:/w -v $V:/v $IMG \
  /w/GenerateTextVectors.java expect /v/textcases.tsv /v/textprobe.out.tsv /w/expected.tsv
cp $V/textcases.tsv $T/cases.tsv
timeout 300 podman run --rm --network none --entrypoint java -v $T:/w -v $PWD/src/tika_text/data:/d $IMG \
  /w/GenerateTextVectors.java pow /w/pow.tsv /d/pow-deltas.bin
```

The probe needs the network only for the loopback port; the generator runs
with `--network none`.
