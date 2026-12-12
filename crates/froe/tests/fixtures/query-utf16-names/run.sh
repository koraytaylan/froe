#!/bin/sh
# Runs Utf16Probe.java in the pinned image (plan 0013, UTF-16 follow-up 2):
# statements whose names, paths, literals and bound texts hold an unpaired
# surrogate. Usage: run.sh WORKDIR  (WORKDIR gets segmentstore/ and
# out.tsv; out/out.tsv here is one such run). Offline; one container,
# removed on exit.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
W="$1"
IMG=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
NAME=froe-query-utf16-names-$$
mkdir -p "$W" && chmod 777 "$W"
trap 'timeout 60 podman rm --force "$NAME" >/dev/null 2>&1 || true' EXIT
timeout "${PROBE_TIMEOUT:-600}" podman run --rm --pull=never --network none --platform linux/amd64 \
  --memory 3g --pids-limit 512 --name "$NAME" --entrypoint /bin/sh \
  -v "$HERE:/probe:ro" -v "$W:/work" "$IMG" -c "
CP=\$(find /opt/sling/artifacts -name '*.jar' | tr '\n' ':');
mkdir -p /tmp/classes &&
javac -nowarn -encoding UTF-8 -cp \"\$CP\" -d /tmp/classes /probe/Utf16Probe.java &&
java -Xmx1g -Dfile.encoding=UTF-8 -cp \"/tmp/classes:\$CP\" Utf16Probe /work"
