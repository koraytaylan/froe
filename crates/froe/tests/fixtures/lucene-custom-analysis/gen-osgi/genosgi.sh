#!/bin/bash
# usage: genosgi.sh <fixture dir> <family>...: regenerates <family>.vectors.txt in the fixture dir
# Sling (sling.sh start) through oak-lucene's bundle class loader, from <family>.cases.txt.
G="$(cd "$(dirname "$0")" && pwd)"; D="${OSGI_WORK:-$G/work}"
NAME=froe-osgi-lucene-probe
F=$1; shift
mkdir -p $D/w/fixture $D/w/gen && chmod 777 $D/w/fixture $D/w/gen
cp $F/GenVectors.java $F/GenVectorsAll.java $D/w/fixture/
stems=""
for family in "$@"; do
  cp $F/$family.cases.txt $D/w/fixture/
  rm -f $D/w/fixture/$family.vectors.txt
  stems="$stems${stems:+,}/w/fixture/$family"
done
chmod 666 $D/w/fixture/*
timeout 300 podman exec $NAME sh -c '
A=/opt/sling/artifacts
CP=$A/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar
for j in oak-api oak-core oak-core-spi oak-store-spi oak-commons oak-shaded-guava oak-query-spi oak-jackrabbit-api oak-security-spi; do CP=$CP:$A/org/apache/jackrabbit/$j/1.90.0/$j-1.90.0.jar; done
cd /w/fixture && javac -nowarn -encoding UTF-8 -cp $CP -d /w/gen GenVectors.java GenVectorsAll.java 2>&1 | grep -v "^Note:"; true' || exit 1
timeout 3500 podman exec $NAME curl -s --max-time 3400 -u admin:admin "http://localhost:8080/content/froeosgi.html?mode=gen&stems=$stems"
for family in "$@"; do
  [ -s $D/w/fixture/$family.vectors.txt ] && cp $D/w/fixture/$family.vectors.txt $F/$family.vectors.txt
done
