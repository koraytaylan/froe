#!/bin/sh
# Runs FollowUpProbe in the pinned image, offline, and leaves no container
# (plan 0013, task 1375 review follow-up 3). Usage: run.sh MODE [ARG]
#   values      native text of multi-valued and external values (item 3)
#   npe         the spellcheck/suggest NullPointerException texts (item 4)
#   cycle CASE  ContentMirrorStoreStrategy over a cyclic :index (item 2)
# Output in ./out/MODE[-ARG].tsv. HEAP sets -Xmx (default: the JVM's own
# ergonomic heap in a 3 GiB container).
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
MODE=$1
ARG=${2:-}
OUT=$MODE${ARG:+-$ARG}
IMG=apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
CLASSES=$(mktemp -d)
WORK=$(mktemp -d)
chmod 777 "$WORK"
NAME=froe-query-review-3-$$
trap 'podman rm --force "$NAME" >/dev/null 2>&1 || true; rm -rf "$CLASSES" "$WORK"' EXIT
XMX=${HEAP:+-Xmx$HEAP}
mkdir -p "$HERE/out"
timeout "${PROBE_TIMEOUT:-600}" podman run --rm --pull=never --network none --name "$NAME" \
  --memory 3g --pids-limit 512 -v "$HERE:/w" -v "$CLASSES:/c" -v "$WORK:/work" --entrypoint /bin/sh "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | grep -v 'oak-store-document\|oak-auth-external\|oak-authorization-principalbased' | tr '\n' ':');
javac -g -nowarn -encoding UTF-8 -cp \"\$CP\" -d /c /w/FollowUpProbe.java &&
java $XMX -Dfile.encoding=UTF-8 -cp \"/c:\$CP\" FollowUpProbe $MODE /w/out/$OUT.tsv /work $ARG"
