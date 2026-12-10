#!/usr/bin/env bash
# Run single-file Java probes in the pinned image and write their TSV output
# (docs/clean-room/harness.md, process.md §4.1).
#
#   run-probe.sh [--timeout SECONDS] PROBE.java OUTPUT.tsv[.gz] [PROBE ARGS...]
#   run-probe.sh [--timeout SECONDS] --manifest DIRECTORY/vectors.manifest
#
# A manifest holds one run per line, `PROBE OUTPUT [ARGS...]`, paths relative
# to the manifest's directory; blank lines and `#` comments are skipped.
#
# Each run:
#   * lints the probe first (lint-probes.sh) and refuses a non-public one;
#   * copies it into a private scratch directory mounted read-only;
#   * runs `java PROBE.java ARGS...` with --rm --pull=never --network none,
#     a read-only root, memory and process limits, under `timeout`;
#   * removes the named container on every exit path and fails if it
#     survived;
#   * checks the `# end: N` trailer, then moves the output into place
#     atomically (gzip -9n when OUTPUT ends in .gz, so reruns are
#     byte-identical). A failed run leaves the previous output untouched.
set -euo pipefail

IMAGE=docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9
here=$(cd "$(dirname "$0")" && pwd)
limit=600

usage() {
    sed -n '5,6p' "$0" | sed 's/^# *//' >&2
    exit 2
}

scratch=
container=
cleanup() {
    if [[ -n $container ]]; then
        timeout 60 podman rm --force --ignore "$container" >/dev/null 2>&1 || true
    fi
    if [[ -n $scratch ]]; then
        rm -rf "$scratch"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

run_one() {
    local probe=$1 output=$2
    shift 2
    [[ -f $probe ]] || { echo "run-probe: no such probe: $probe" >&2; return 1; }
    "$here/lint-probes.sh" "$probe" >/dev/null

    scratch=$(mktemp -d "${TMPDIR:-/tmp}/froe-probe.XXXXXX")
    chmod 700 "$scratch"
    mkdir "$scratch/probe"
    cp "$probe" "$scratch/probe/"
    chmod -R a+rX "$scratch/probe"
    container="froe-probe-$$-$RANDOM$RANDOM"

    local status=0
    timeout --kill-after=15 "$limit" podman run --rm --pull=never --network none \
        --name "$container" --platform linux/amd64 \
        --read-only --tmpfs /tmp:rw,size=256m --memory 2g --pids-limit 512 \
        --volume "$scratch/probe:/probe:ro" --workdir /probe \
        --entrypoint java "$IMAGE" \
        -Xmx1g -Dfile.encoding=UTF-8 "/probe/$(basename "$probe")" "$@" \
        >"$scratch/output.tsv" 2>"$scratch/stderr.txt" || status=$?

    timeout 60 podman rm --force --ignore "$container" >/dev/null 2>&1 || true
    if timeout 60 podman container exists "$container"; then
        echo "run-probe: container $container survived the run" >&2
        return 1
    fi
    container=

    if (( status != 0 )); then
        echo "run-probe: $probe exited with status $status (124 or 137: timed out)" >&2
        grep -v 'does not match the expected platform' "$scratch/stderr.txt" >&2 || true
        return 1
    fi
    local trailer
    trailer=$(tail -n 1 "$scratch/output.tsv")
    if [[ $trailer != "# end: "* ]]; then
        echo "run-probe: $probe output lacks the '# end: N' trailer" >&2
        return 1
    fi

    local staged="$output.partial"
    if [[ $output == *.gz ]]; then
        gzip -9 -n -c "$scratch/output.tsv" >"$staged"
    else
        cp "$scratch/output.tsv" "$staged"
    fi
    mv -f "$staged" "$output"
    rm -rf "$scratch"
    scratch=
    echo "run-probe: $output (${trailer#\# end: } cases)"
}

run_manifest() {
    local manifest=$1 directory line
    directory=$(cd "$(dirname "$manifest")" && pwd)
    while IFS= read -r line || [[ -n $line ]]; do
        [[ -z ${line// /} || $line == \#* ]] && continue
        local fields
        read -r -a fields <<<"$line"
        (( ${#fields[@]} >= 2 )) || { echo "run-probe: bad manifest line: $line" >&2; return 1; }
        run_one "$directory/${fields[0]}" "$directory/${fields[1]}" "${fields[@]:2}"
    done <"$manifest"
}

if [[ ${1:-} == --timeout ]]; then
    [[ ${2:-} =~ ^[0-9]+$ ]] || usage
    limit=$2
    shift 2
fi
case ${1:-} in
    --manifest) [[ $# -eq 2 ]] || usage; run_manifest "$2" ;;
    ''|-*) usage ;;
    *) [[ $# -ge 2 ]] || usage; run_one "$@" ;;
esac
