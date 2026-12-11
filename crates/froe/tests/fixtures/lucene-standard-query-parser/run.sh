#!/bin/bash
# usage: run.sh > vectors.tsv
# Regenerates inputs.tsv with gen_inputs.py, then runs Oracle.java on it inside the pinned Sling
# image, offline, on the image's own JVM (Temurin 21.0.10) under its en_US locale.
# OAK_LUCENE_JAR: the image's oak-lucene-1.90.0.jar (default: under SLING_ARTIFACTS, the image's
# Maven artifacts directory, as for lucene-custom-analysis). It embeds Lucene 4.7.2.
G="$(cd "$(dirname "$0")" && pwd)"
JAR="${OAK_LUCENE_JAR:-${SLING_ARTIFACTS:-/nonexistent}/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar}"
[ -f "$JAR" ] || { echo "set OAK_LUCENE_JAR or SLING_ARTIFACTS" >&2; exit 1; }
python3 -I "$G/gen_inputs.py" "$G/inputs.tsv" >/dev/null || exit 1
OUT="$(mktemp -d)" || exit 1
timeout 1200 podman run --rm --pull=never --network none --name froe-standard-query-parser \
  -v "$G":/probe:ro -v "$JAR":/oak-lucene.jar:ro -v "$OUT":/out \
  --entrypoint java \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -Duser.language=en -Duser.country=US -cp /oak-lucene.jar /probe/Oracle.java /probe/inputs.tsv /out/vectors.tsv \
  >&2 || exit 1
cat "$OUT/vectors.tsv"
rm -rf "$OUT"
