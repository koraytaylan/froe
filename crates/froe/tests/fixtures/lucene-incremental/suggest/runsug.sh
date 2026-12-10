#!/bin/sh
# Usage: runsug.sh SCRIPT_NAME [mergePolicy]   (script in ./sugscripts, output in ./sugout/NAME)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
NAME=$1
shift
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
rm -rf "$HERE/sugout/$NAME"
mkdir -p "$HERE/sugout/$NAME" "$HERE/sugclasses"
timeout 300 podman run --rm --pull=never -v "$HERE:/w" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
if [ ! -f /w/sugclasses/SugProbe.class ] || [ /w/SugProbe.java -nt /w/sugclasses/SugProbe.class ]; then javac -nowarn -cp \"\$CP\" -d /w/sugclasses /w/SugProbe.java; fi
java -cp \"/w/sugclasses:\$CP\" SugProbe /w/sugscripts/$NAME /w/sugout/$NAME $*"
