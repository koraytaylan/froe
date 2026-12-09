#!/bin/bash
# usage: sling.sh start | env | probe <in> <out> | stop
# Runs the pinned Sling image offline (its own launch, oak_tar) as froe-osgi-lucene-probe,
# with this directory's w/ mounted at /w, and talks to it with the image's curl.
G="$(cd "$(dirname "$0")" && pwd)"; D="${OSGI_WORK:-$G/work}"
NAME=froe-osgi-lucene-probe
IMAGE=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
call() { timeout 590 podman exec $NAME curl -s --max-time 580 -u admin:admin "$@"; }
case "$1" in
start)
  mkdir -p $D/w && chmod 777 $D/w
  timeout 120 podman run -d --name $NAME --network none -v $D/w:/w $IMAGE >/dev/null || exit 1
  for i in $(seq 1 120); do
    code=$(call -o /dev/null -w '%{http_code}' http://localhost:8080/.json 2>/dev/null)
    [ "$code" = "200" ] && break
    sleep 5
  done
  echo "root answers $code"
  call -F'sling:resourceType=froe/osgiprobe' http://localhost:8080/content/froeosgi >/dev/null
  ;;
upload)
  timeout 60 podman cp $G/probe.jsp $NAME:/tmp/probe.jsp
  call -T /tmp/probe.jsp http://localhost:8080/apps/froe/osgiprobe/html.jsp -o /dev/null -w '%{http_code}\n'
  ;;
env)
  call "http://localhost:8080/content/froeosgi.html?mode=env"
  ;;
probe)
  call "http://localhost:8080/content/froeosgi.html?mode=probe&in=$2&out=$3"
  ;;
stop)
  timeout 120 podman rm -f $NAME >/dev/null 2>&1; echo stopped
  ;;
esac
