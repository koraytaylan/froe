#!/bin/sh
# Runs ReviewProbe in the pinned image, offline, and leaves no container.
# Usage: run.sh MODE   (v1old, v1types, v1 or v2; output in ./out/MODE.tsv)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
MODE=$1
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
CLASSES=$(mktemp -d)
NAME=froe-query-lucene-review-$$
trap 'podman rm --force "$NAME" >/dev/null 2>&1 || true; rm -rf "$CLASSES"' EXIT
mkdir -p "$HERE/out"
timeout "${PROBE_TIMEOUT:-600}" podman run --rm --pull=never --network none --name "$NAME" \
  --memory 3g -v "$HERE:/w" -v "$CLASSES:/c" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
javac -nowarn -encoding UTF-8 -cp \"\$CP\" -d /c /w/ReviewProbe.java &&
java -Xmx1g -Dfile.encoding=UTF-8 -cp \"/c:\$CP\" ReviewProbe $MODE /w/out/$MODE.tsv"
