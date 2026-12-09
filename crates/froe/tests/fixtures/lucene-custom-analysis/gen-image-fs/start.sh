#!/bin/bash
# usage: start.sh
# Boots the pinned Sling image offline, as its own entry point does, as the container
# froe-image-fs, and waits until Sling answers. Remove it with `podman rm -f froe-image-fs`.
NAME=froe-image-fs
IMAGE=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
timeout 120 podman run -d --name $NAME --network none $IMAGE >/dev/null || exit 1
for i in $(seq 1 160); do
  code=$(timeout 30 podman exec $NAME curl -s --max-time 20 -o /dev/null -w '%{http_code}' -u admin:admin \
    http://localhost:8080/.json 2>/dev/null)
  [ "$code" = "200" ] && break
  sleep 5
done
echo "root answers $code"
