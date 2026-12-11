#!/bin/sh
# Usage: run.sh   (output in ./out.txt)
# The JVM's heap is ergonomic, a quarter of the podman machine's memory, so
# the output holds for the machine it ran on.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
CLASSES=$(mktemp -d)
trap 'rm -rf "$CLASSES"' EXIT
timeout 300 podman run --rm --pull=never -v "$HERE:/w" -v "$CLASSES:/c" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
javac -nowarn -cp \"\$CP\" -d /c /w/HeapProbe.java &&
java -XX:+PrintFlagsFinal -version 2>/dev/null | grep -E ' MaxHeapSize | UseG1GC ' &&
grep MemTotal /proc/meminfo &&
java -cp \"/c:\$CP\" HeapProbe" > "$HERE/out.txt"
