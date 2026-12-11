#!/bin/sh
# Runs ExactProbe in the pinned image, offline, and leaves no container.
# Usage: run.sh [JAVA_OPTION...] -- cases out/cases.tsv
#        run.sh [JAVA_OPTION...] -- depth FROM STEP TO out/depth-NAME.tsv
# Output paths are relative to this directory.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
OPTIONS=""
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
  OPTIONS="$OPTIONS $1"
  shift
done
[ "$1" = "--" ] && shift
MODE=$1
shift
CLASSES=$(mktemp -d)
NAME=froe-query-exact-$$
trap 'podman rm --force "$NAME" >/dev/null 2>&1 || true; rm -rf "$CLASSES"' EXIT
# The last argument is the output file, written under /w.
ARGS=""
for arg in "$@"; do
  case "$arg" in
    out/*) ARGS="$ARGS /w/$arg" ;;
    *) ARGS="$ARGS $arg" ;;
  esac
done
timeout "${PROBE_TIMEOUT:-1800}" podman run --rm --pull=never --network none --name "$NAME" \
  --memory 3g -v "$HERE:/w" -v "$CLASSES:/c" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
javac -nowarn -encoding UTF-8 -cp \"\$CP\" -d /c /w/ExactProbe.java &&
java -Xmx1g $OPTIONS -Dfile.encoding=UTF-8 -cp \"/c:\$CP\" ExactProbe $MODE $ARGS"
