#!/bin/sh
# Runs CowProbe.java in the pinned Sling image against its own oak-lucene:
#   podman run --rm --pull=never -v "$PWD":/w --entrypoint /bin/sh \
#     apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
#     /w/run.sh > EXPECTED.txt
# The copy-on-write directory's copier runs lazily (after IndexWriter.close)
# and eagerly (each task as it is queued); EXPECTED.txt is the output.
CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":")
mkdir -p /tmp/cow-classes
javac -nowarn -cp "$CP" -d /tmp/cow-classes /w/CowProbe.java || exit 1
for mode in lazy eager; do
  echo "== $mode"
  rm -rf /tmp/cow-work && mkdir -p /tmp/cow-work
  # Oak's own log lines (timestamped) are left out.
  java -cp "/tmp/cow-classes:$CP" CowProbe $mode /tmp/cow-work 2>/dev/null | grep -v '^[0-9]'
done
