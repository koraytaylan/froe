#!/bin/bash
# usage: dump.sh <out dir> [names file]
# With start.sh's container running: records the Sling JVM's user, working directory and mounts,
# every name on the image's own file system and the launcher volume (not /proc, /sys, /dev or other mounts) that contains
# a comma or a backslash or begins or ends with a character <= U+0020, and every directory and
# symbolic link (with its target); with a names file, also File.exists for each name, asked by a
# JVM running as the Sling process's user in its working directory.
NAME=froe-image-fs
OUT="$1"
mkdir -p "$OUT"
x() { timeout 590 podman exec "$@"; }
PID=$(x $NAME sh -c 'for p in /proc/[0-9]*; do grep -q "org.apache.sling" $p/cmdline 2>/dev/null && { echo ${p#/proc/}; break; }; done')
echo "sling pid $PID"
x $NAME sh -c "readlink /proc/$PID/cwd; stat -c '%u %g' /proc/$PID; cat /proc/$PID/cmdline | tr '\0' ' '; echo; cat /proc/$PID/mountinfo" > "$OUT/process.txt"
x -u 0 $NAME sh -c "find / /opt/sling/launcher -xdev \\( -name '*,*' -o -name '*\\\\*' -o -name ' *' -o -name '* ' -o -name '*[[:cntrl:]]*' \\) -printf '%y\\t%m\\t%U\\t%G\\t%p\\t%l\\n'" > "$OUT/odd-names.txt"
x -u 0 $NAME sh -c "find / /opt/sling/launcher -xdev \\( -type d -o -type l \\) -printf '%y\t%m\t%U\t%G\t%p\t%l\n'" > "$OUT/tree.txt"
if [ -n "$2" ]; then
  CWD=$(head -1 "$OUT/process.txt")
  USER_ID=$(sed -n 2p "$OUT/process.txt" | cut -d' ' -f1)
  timeout 60 podman cp "$(dirname "$0")/FileExists.java" $NAME:/tmp/FileExists.java
  timeout 60 podman cp "$2" $NAME:/tmp/exists-names.txt
  x -u "$USER_ID" -w "$CWD" $NAME java /tmp/FileExists.java /tmp/exists-names.txt /tmp/exists-out.txt
  timeout 60 podman cp $NAME:/tmp/exists-out.txt "$OUT/exists.txt"
fi
wc -l "$OUT"/*.txt
