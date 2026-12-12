#!/bin/sh
# Runs F7bProbe in the pinned image, offline, and leaves no container
# (plan 0013, task 1375 review finding F7b: a node type whose
# jcr:nodeTypeName is not a NAME). Usage: run.sh MODE  (types or base;
# output in ./out/MODE.tsv).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
MODE=$1
IMG=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
CLASSES=$(mktemp -d)
NAME=froe-query-f7b-$$
trap 'timeout 30 podman rm --force "$NAME" >/dev/null 2>&1 || true; rm -rf "$CLASSES"' EXIT
mkdir -p "$HERE/out"
timeout "${PROBE_TIMEOUT:-600}" podman run --rm --pull=never --network none --name "$NAME" \
  --memory 3g -v "$HERE:/w" -v "$CLASSES:/c" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
javac -nowarn -encoding UTF-8 -cp \"\$CP\" -d /c /w/F7bProbe.java &&
java -Xmx1g -Dfile.encoding=UTF-8 -cp \"/c:\$CP\" F7bProbe $MODE /w/out/$MODE.tsv"
