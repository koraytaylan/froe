#!/usr/bin/env bash
# Refuse probe sources that reach past the public Java API (process.md
# §2.1.5): any `*.java` under the given paths (default: this directory)
# containing a line of `forbidden-probe-patterns.txt`, matched as a fixed
# string. The same list drives the `probes_use_only_public_api` test.
#
#   lint-probes.sh                     # every probe under tests/fixtures/clean-room
#   lint-probes.sh path/Probe.java     # one probe, as run-probe.sh does before running it
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
patterns="$here/forbidden-probe-patterns.txt"
(( $# )) || set -- "$here"

probes=()
while IFS= read -r -d '' probe; do
    probes+=("$probe")
done < <(find "$@" -type f -name '*.java' -print0 | sort -z)

if (( ${#probes[@]} == 0 )); then
    echo "lint-probes: no probe sources under: $*" >&2
    exit 1
fi

if grep -n -H -F -f "$patterns" -- "${probes[@]}" >&2; then
    echo >&2
    echo "lint-probes: the lines above use a forbidden (non-public) API marker;" >&2
    echo "probes may use only public, documented java.* and javax.* API." >&2
    exit 1
fi
echo "lint-probes: ${#probes[@]} probe(s) clean"
