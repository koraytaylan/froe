#!/bin/sh
# Usage: run.sh CASE   (fallback or stored; output in ./out/CASE)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
NAME=$1
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
rm -rf "$HERE/out/$NAME"
mkdir -p "$HERE/out/$NAME"
CLASSES=$(mktemp -d)
trap 'rm -rf "$CLASSES"' EXIT
timeout 600 podman run --rm --pull=never --network none -v "$HERE:/w" -v "$CLASSES:/c" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
javac -nowarn -encoding UTF-8 -cp \"\$CP\" -d /c /w/ExcerptProbe.java &&
java -Dfile.encoding=UTF-8 -cp \"/c:\$CP\" ExcerptProbe $NAME /w/out/$NAME"
