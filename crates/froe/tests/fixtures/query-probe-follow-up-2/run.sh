#!/bin/sh
# Runs P2.java in the pinned image (plan 0013, probe follow-up 2 and the CLI
# follow-up): external binaries in a FileDataStore, identifier paths, and
# ValueFactory.createValue. Usage: run.sh WORKDIR  (WORKDIR gets
# segmentstore/, datastore/ and out.tsv; out/out.tsv here is one such run).
# One container, removed on exit.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
W="$1"
mkdir -p "$W" && chmod 777 "$W"
timeout 560 podman run --rm --pull=never --network none --platform linux/amd64 --memory 3g --pids-limit 512 \
  --name froe-query-probe-follow-up-2 --entrypoint /bin/sh \
  -v "$HERE:/probe:ro" -v "$W:/work" \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c 'A=/opt/sling/artifacts; CP=$(ls $A/org/apache/jackrabbit/oak-*/1.90.0/*.jar $A/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/*.jar $A/org/apache/jackrabbit/jackrabbit-data/2.22.3/*.jar $A/org/apache/sling/org.apache.sling.jcr.jcr-wrapper/2.0.0/*.jar $A/org/apache/sling/org.apache.sling.commons.log/6.0.4/*-all.jar $A/org/apache/commons/commons-lang3/3.20.0/*.jar $A/org/apache/commons/commons-collections4/4.5.0/*.jar $A/commons-io/commons-io/2.21.0/*.jar $A/commons-codec/commons-codec/1.21.0/*.jar $A/io/dropwizard/metrics/metrics-core/3.2.6/*.jar | grep -v "oak-lucene\|oak-store-document\|oak-auth-external\|oak-authorization-principalbased" | tr "\n" ":"); mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /probe/P2.java && java -Xmx1g -cp "/tmp/classes:$CP" P2 /work'
