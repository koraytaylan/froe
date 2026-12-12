#!/bin/sh
# The measurement of QL §13.5's recursion depths (review finding F6 of
# plan 0013, task 1375), appended to raw.tsv by measure.py. Every probe
# is a fresh JVM's first query (a cold JVM, the shallowest the image
# goes); see measure.py.
#   run.sh ascend   one ascending scan per shape on one JVM: the JIT
#                   warms with every step, so these are upper bounds only
#   run.sh tree     the XPath tree shapes (chains, lists, path unions,
#                   OR -> UNION splits, mixed) and the SQL-2 UNION chain
#   run.sh parser   the parser-nesting shapes (SQL-2, XPath, full text)
#   run.sh OP...    the operations given (see measure.py)
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
case "$1" in
ascend)
  exec python3 -I "$HERE/measure.py" raw.tsv \
    ascend:xpath-or:500:25:1000 \
    ascend:sql2-parens:2000:25:2500 \
    ascend:xpath-list:500:25:1000 \
    ascend:sql2-functions:1250:25:1750 \
    ascend:xpath-and:1000:50:2000 \
    ascend:xpath-parens:1750:25:2250 \
    ascend:sql2-union:500:25:1000 \
    ascend:xpath-not:1750:25:2250 \
    ascend:xpath-nested:500:20:1000 \
    ascend:xpath-functions:600:25:1100 \
    ascend:fulltext-parens:4000:100:5500 \
    ascend:xpath-or:1002:100:3000 \
    ascend:native-parens:2000:25:2500 \
    ascend:nodetype-path:2000:250:5500 ;;
tree)
  exec python3 -I "$HERE/measure.py" raw.tsv \
    bisect:xpath-or:500:1000:25:3 \
    bisect:xpath-list:500:850:25:3 \
    cold:xpath-binary:9 cold:xpath-binary:9 cold:xpath-binary:9 \
    cold:xpath-binary:10 cold:xpath-binary:10 cold:xpath-binary:10 \
    cold:xpath-or:1001 cold:xpath-or:1001 cold:xpath-or:1001 \
    cold:xpath-split:1001 cold:xpath-split:1001 cold:xpath-split:1001 \
    bisect:sql2-union:500:1000:25:3 \
    bisect:xpath-and:1000:2000:25:3 \
    bisect:xpath-or:1002:2002:25:3 \
    bisect:xpath-nested:500:840:20:3 \
    bisect:xpath-mixed:500:1000:20:3 \
    bisect:xpath-andor:500:1000:25:3 ;;
parser)
  exec python3 -I "$HERE/measure.py" raw.tsv \
    bisect:xpath-functions:700:800:25:3 \
    bisect:xpath-parens:1750:1900:25:3 \
    bisect:xpath-not:1750:1775:25:3 \
    bisect:sql2-functions:1250:1300:25:3 \
    bisect:sql2-parens:2000:2250:25:3 \
    bisect:native-parens:2000:2075:25:3 \
    bisect:fulltext-parens:4000:5400:100:3 ;;
*)
  exec python3 -I "$HERE/measure.py" raw.tsv "$@" ;;
esac
