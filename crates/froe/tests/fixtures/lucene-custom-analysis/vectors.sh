#!/bin/bash
# usage: vectors.sh family...
# Writes the full <family>.cases.txt with make_cases.py into FULL_VECTORS, runs them in the image
# into the full <family>.vectors.txt there, and stores them compactly next to this script as
# <family>.inputs.txt and <family>.expected.txt with compact.py.
# FULL_VECTORS: where the full files go (default: $TMPDIR/lucene-custom-analysis-full); they are
# kept there for reading a mismatch in full.
G="$(cd "$(dirname "$0")" && pwd)"
FULL="${FULL_VECTORS:-${TMPDIR:-/tmp}/lucene-custom-analysis-full}"
mkdir -p "$FULL" || exit 1
FULL="$(cd "$FULL" && pwd)"
python3 "$G/make_cases.py" "$FULL" "$@" || exit 1
ARGS=""
for family in "$@"; do ARGS="$ARGS /fixture/$family"; done
CASES_DIRECTORY="$FULL" "$G/run.sh" GenVectorsAll $ARGS 2>&1 | grep -v "^WARNING" | grep -v "^$"
python3 "$G/compact.py" "$FULL" "$G" "$@" || exit 1
for family in "$@"; do
  printf '%s: %s cases, %s full lines in %s\n' "$family" "$(grep -c '^case' "$FULL/$family.vectors.txt")" \
    "$(wc -l < "$FULL/$family.vectors.txt")" "$FULL"
done
