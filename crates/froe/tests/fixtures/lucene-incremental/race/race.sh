#!/bin/sh
# Runs Race.java in the pinned Sling image against its own Lucene 4.7.2:
#   podman run --rm --pull=never -v "$PWD":/w --entrypoint /bin/sh \
#     apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
#     /w/race.sh > EXPECTED.txt
# Each scenario runs with the merge thread first (delay=0) and with close
# first (delay=3000); EXPECTED.txt is the output.
CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":")
mkdir -p /tmp/race-classes
javac -nowarn -cp "$CP" -d /tmp/race-classes /w/Race.java || exit 1
for s in none mergeonly both; do
  for d in 0 3000; do
    echo "== $s delay=$d"
    java -cp "/tmp/race-classes:$CP" Race $s $d | grep -v "^_.*\.cf[es] "
  done
done
for s in none pairmerge pairboth; do
  for d in 0 3000; do
    echo "== $s pairs delay=$d"
    java -cp "/tmp/race-classes:$CP" Race $s $d pairs | grep -v "^_.*\.cf[es] "
  done
done
