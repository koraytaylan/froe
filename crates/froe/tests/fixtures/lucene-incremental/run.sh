#!/bin/sh
# Usage: run.sh SCRIPT_NAME [mergepolicy] [jvmflags]
#   (script in ./scripts, output in ./out/NAME). The ram/ fixtures were
#   made with the default flags (TRACE-*-4.txt and the files) and with
#   "-XX:-UseCompressedOops" (TRACE-*-8.txt); their .cfs files are left out.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
NAME=$1
POLICY=${2:-tiered}
FLAGS=${3:-}
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
rm -rf "$HERE/out/$NAME" "$HERE/idx/$NAME"
mkdir -p "$HERE/out/$NAME" "$HERE/idx/$NAME" "$HERE/classes"
timeout 1800 podman run --rm --pull=never -v "$HERE:/w" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
if [ ! -f /w/classes/IncProbe.class ] || [ /w/IncProbe.java -nt /w/classes/IncProbe.class ]; then javac -nowarn -cp \"\$CP\" -d /w/classes /w/IncProbe.java; fi
java $FLAGS -cp \"/w/classes:\$CP\" IncProbe /w/scripts/$NAME /w/idx/$NAME /w/out/$NAME $POLICY"
