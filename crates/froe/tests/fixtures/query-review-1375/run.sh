#!/bin/sh
# Runs ReviewProbe.java in the pinned image (plan 0013, task 1375's review
# findings F2, F3, F5, E1 and E2). Usage: run.sh WORKDIR  (WORKDIR gets
# segmentstore/ and out.tsv; out/out.tsv here is one such run). One
# container, removed on exit. Class path as probe follow-up 2's run.sh.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
W="$1"
mkdir -p "$W" && chmod 777 "$W"
timeout 560 podman run --rm --pull=never --network none --platform linux/amd64 --memory 3g --pids-limit 512 \
  --name froe-query-review-1375 --entrypoint /bin/sh \
  -v "$HERE:/probe:ro" -v "$W:/work" \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c 'A=/opt/sling/artifacts; CP=$(ls $A/org/apache/jackrabbit/oak-*/1.90.0/*.jar $A/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/*.jar $A/org/apache/jackrabbit/jackrabbit-data/2.22.3/*.jar $A/org/apache/sling/org.apache.sling.jcr.jcr-wrapper/2.0.0/*.jar $A/org/apache/sling/org.apache.sling.commons.log/6.0.4/*-all.jar $A/org/apache/commons/commons-lang3/3.20.0/*.jar $A/org/apache/commons/commons-collections4/4.5.0/*.jar $A/commons-io/commons-io/2.21.0/*.jar $A/commons-codec/commons-codec/1.21.0/*.jar $A/io/dropwizard/metrics/metrics-core/3.2.6/*.jar | grep -v "oak-lucene\|oak-store-document\|oak-auth-external\|oak-authorization-principalbased" | tr "\n" ":"); mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /probe/ReviewProbe.java && java -Xmx1g -cp "/tmp/classes:$CP" ReviewProbe /work'
