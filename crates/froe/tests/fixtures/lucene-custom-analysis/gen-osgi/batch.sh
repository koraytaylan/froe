#!/bin/bash
# usage: batch.sh <list> <prefix> <chunk lines>: probes the list in chunks, results in w/<prefix>.NNN.out
G="$(cd "$(dirname "$0")" && pwd)"; D="${OSGI_WORK:-$G/work}"
python3 -I $G/names.py $1 $D/w/$2.in || exit 1
cd $D/w && rm -f $2.part.* && split -l $3 -a 3 $2.in $2.part.
for part in $2.part.*; do
  n=${part##*.}
  [ -s $2.$n.out ] && continue
  $G/sling.sh probe $part $2.$n.out || echo "failed $part"
  echo "done $part $(wc -l < $2.$n.out 2>/dev/null)"
done
echo batch-finished
