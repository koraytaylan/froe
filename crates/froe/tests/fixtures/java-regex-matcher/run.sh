#!/bin/bash
# usage: run.sh MainClass [args...] > output
# Compiles MainClass.java next to this script and runs it inside the pinned Sling image, offline,
# on the image's own JVM (Temurin 21.0.10). Needs nothing but the JDK, so nothing else is mounted.
G="$(cd "$(dirname "$0")" && pwd)"
cd "$G" || exit 1
exec timeout 1200 podman run --rm --network none --user 0 --entrypoint /bin/sh \
  -v "$G":/work:z -e MAIN="$1" \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c 'mkdir -p /tmp/c && cd /work && javac -nowarn -encoding UTF-8 -d /tmp/c "$MAIN.java" 1>&2 && java -Xss64m -Dfile.encoding=UTF-8 -cp /tmp/c "$@"' sh "$@"
