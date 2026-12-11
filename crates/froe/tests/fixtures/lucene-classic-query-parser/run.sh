#!/bin/bash
# usage: run.sh > vectors.tsv
# Regenerates inputs.tsv with gen_inputs.py, then runs Oracle.java on it inside the pinned Sling
# image, offline, on the image's own JVM (Temurin 21.0.10) and its own oak-lucene-1.90.0.jar
# (which embeds Lucene 4.7.2), under the image's default locale and time zone.
G="$(cd "$(dirname "$0")" && pwd)"
python3 -I "$G/gen_inputs.py" "$G/inputs.tsv" >/dev/null || exit 1
OUT="$(mktemp -d)" || exit 1
timeout 1200 podman run --rm --pull=never --network none --name froe-classic-query-parser \
  -v "$G":/probe:ro -v "$OUT":/out \
  --entrypoint java \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -cp /opt/sling/artifacts/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar \
  /probe/Oracle.java /probe/inputs.tsv /out/vectors.tsv \
  >&2 || exit 1
cat "$OUT/vectors.tsv"
rm -rf "$OUT"
