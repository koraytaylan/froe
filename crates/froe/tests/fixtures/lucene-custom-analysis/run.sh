#!/bin/bash
# usage: run.sh MainClass [args...]
# Compiles MainClass.java (GenVectors*.java for GenVectorsAll) next to this script and runs it inside
# the pinned Sling image, offline. The extractors read JDK internals (the Thai break data, the ICU
# normalization data, the collation rules), hence the --add-exports/--add-opens flags.
# SLING_ARTIFACTS: the image's Maven artifacts directory (docs/interop.md), mounted read-only as /a.
# The case files are mounted as /fixture: CASES_DIRECTORY (vectors.sh sets it), else this directory.
# The JVM runs as the Sling process does: as the image's sling user (uid 999) in its working
# directory /opt/sling, the user.dir relative system identifiers expand against and files open from.
G="$(cd "$(dirname "$0")" && pwd)"
A="${SLING_ARTIFACTS:-$G/../../../sling-img/sling/artifacts}"
F="${CASES_DIRECTORY:-$G}"
[ -d "$A" ] || { echo "set SLING_ARTIFACTS to the image's artifacts directory" >&2; exit 1; }
case "$1" in GenVectorsAll) SOURCES="GenVectors.java GenVectorsAll.java" ;; *) SOURCES="$1.java" ;; esac
cd "$G" || exit 1
exec timeout 3000 podman run --rm --network none --user 999:999 --entrypoint /bin/sh \
  -v "$A":/a:ro -v "$G":/work:z -v "$F":/fixture:z -e SOURCES="$SOURCES" \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c '. /work/cp.sh
X="--add-exports java.base/jdk.internal.icu.text=ALL-UNNAMED --add-exports java.base/jdk.internal.icu.lang=ALL-UNNAMED --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED --add-exports java.base/sun.text=ALL-UNNAMED --add-exports java.base/sun.util.locale.provider=ALL-UNNAMED"
mkdir -p /tmp/c && cd /work && javac -nowarn -encoding UTF-8 $X -cp $CP -d /tmp/c $SOURCES 2>&1 | grep -v "^Note:"
cd /opt/sling && java $X --add-opens java.base/java.text=ALL-UNNAMED --add-opens java.base/sun.util.locale.provider=ALL-UNNAMED -Xss64m -cp /tmp/c:$CP "$@"' sh "$@"
