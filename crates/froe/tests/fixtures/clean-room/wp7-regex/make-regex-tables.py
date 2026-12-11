#!/usr/bin/env python3
"""Builds crates/froe/src/regex/data/*.txt from the RegexDataProbe outputs.

    python3 -I make-regex-tables.py        (from any directory)

Every table is a black-box product of the pinned image (data.manifest):

* scripts.txt   KEY SCRIPT          every key Character.UnicodeScript.forName accepts
* blocks.txt    KEY<TAB>BLOCK       every candidate UnicodeBlock.forName accepted
* names.txt     front-coded Character.getName for code points with a name of their own
* name-ranges.txt START END         code points whose getName is "<block> <HEX>"
* casing.txt    POINT UNITS...      String.toUpperCase (English) where it differs from
                                    Character.toUpperCase(int)
* graph.txt     START END CLASS     the grapheme class \\X treats each code point as

Keys are stored upper-cased (forName compares case-insensitively).

Written clean-room; no JDK or prior-port source consulted.
"""

import gzip
import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "..", "..", "..", "src", "regex", "data")


def unescape(field):
    if field == "\\N":
        return None
    out = []
    i = 0
    while i < len(field):
        c = field[i]
        if c == "\\":
            n = field[i + 1]
            if n == "u":
                out.append(chr(int(field[i + 2:i + 6], 16)))
                i += 6
                continue
            out.append({"\\": "\\", "t": "\t", "n": "\n", "r": "\r"}[n])
            i += 2
            continue
        out.append(c)
        i += 1
    # Join surrogate pairs written as two \\u escapes.
    text = "".join(out)
    return text.encode("utf-16", "surrogatepass").decode("utf-16", "surrogatepass")


def rows(name):
    path = os.path.join(HERE, name)
    opener = gzip.open if name.endswith(".gz") else open
    with opener(path, "rt", encoding="ascii") as handle:
        lines = handle.read().split("\n")
    assert lines[-2].startswith("# end: "), name
    for line in lines:
        if not line or line.startswith("#") or line.startswith("case_id\t"):
            continue
        case_id, raw, result, exception, message = line.split("\t")
        yield case_id, raw, unescape(result), exception


def write(name, lines):
    os.makedirs(OUT, exist_ok=True)
    with open(os.path.join(OUT, name), "w", encoding="utf-8", newline="\n") as handle:
        handle.write("".join(line + "\n" for line in lines))


def scripts():
    keys = {}
    for case_id, raw, result, exception in rows("data-scripts.tsv"):
        if result is not None:
            key = unescape(raw).upper()
            assert keys.get(key, result) == result, key
            keys[key] = result
    write("scripts.txt", ["%s %s" % (key, keys[key]) for key in sorted(keys)])


def blocks():
    keys = {}
    for case_id, raw, result, exception in rows("data-blocks.tsv.gz"):
        if result is not None:
            key = unescape(raw).upper()
            assert keys.get(key, result) == result, key
            keys[key] = result
    write("blocks.txt", ["%s\t%s" % (key, keys[key]) for key in sorted(keys)])


def names():
    lines = []
    ranges = []
    previous_name = ""
    previous_point = -1
    for case_id, raw, result, exception in rows("data-names.tsv.gz"):
        if case_id.startswith("default/"):
            start, end = raw.split("-")
            ranges.append("%s %s" % (start, end))
            continue
        point = int(raw, 16)
        shared = 0
        limit = min(len(previous_name), len(result), 35)
        while shared < limit and previous_name[shared] == result[shared]:
            shared += 1
        delta = point - previous_point
        line = "%s %s %s" % ("" if delta == 1 else format(delta, "X"), chr(ord("0") + shared), result[shared:])
        # An empty suffix leaves no trailing space (the reader treats a
        # missing third field as empty).
        lines.append(line.rstrip(" "))
        previous_name = result
        previous_point = point
    write("names.txt", lines)
    write("name-ranges.txt", ranges)


def casing():
    lines = []
    for case_id, raw, result, exception in rows("data-casing.tsv"):
        if case_id.startswith("upper/en/"):
            units = " ".join(format(ord(c), "X") for c in result.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "surrogatepass"))
            lines.append("%s %s" % (raw, units))
    write("casing.txt", lines)


# Signature (see RegexDataProbe.signature) -> the grapheme class Java's \X
# gives the code point. SpacingMark and Extend answer identically everywhere
# the probe looks, so they are one class, "E".
SIGNATURES = {
    "bbbbbbjbbbbbbbb/bbbjjbbjbbbbbbb/1221111": "O",  # Other
    "bbbbbbjbbbbbbbb/bbbjjbbjbbbbbbb/1321111": "P",  # Extended_Pictographic
    "bbbbbbbbbbbbbbb/bbbbbbbbbbbbbbb/1121111": "C",  # Control
    "jbbbbbbbbbbbbbb/bbbbbbbbbbbbbbb/1121111": "N",  # LF
    "bbbbbbbbbbbbbbb/bjbbbbbbbbbbbbb/1121111": "R",  # CR
    "bbbjjjjjjjjjjjj/bbbjjbbjbbbbbbb/2232143": "E",  # Extend and SpacingMark
    "bbbjjjjjjjjjjjj/bbbjjbbjbbbbbbb/3232143": "Z",  # ZWJ
    "bbbbbjjbbbbbbbb/bbbjjjbjbbbbbbb/1222112": "I",  # Regional_Indicator
    "bbbbbbjbbbbbbbb/bbbjjjjjjjjjjjj/1222113": "B",  # Prepend
    "bbbbbbjbjbbbbbb/bbbjjbbjjjbjjbb/1222113": "L",  # Hangul L
    "bbbbbbjbjjbjbbb/bbbjjbbjbjjbbbb/1222113": "V",  # Hangul V
    "bbbbbbjbbjjjjbb/bbbjjbbjbbjbbbb/1222113": "T",  # Hangul T
    "bbbbbbjbjbbbbbb/bbbjjbbjbjjbbbb/1221111": "S",  # Hangul LV
    "bbbbbbjbjbbbbbb/bbbjjbbjbbjbbbb/1221111": "X",  # Hangul LVT
}


def graph():
    lines = []
    for case_id, raw, result, exception in rows("data-graph.tsv.gz"):
        start, end = raw.split("-")
        lines.append("%s %s %s" % (start, end, SIGNATURES[result]))
    # Merge neighbouring runs that map to the same class.
    merged = []
    for line in lines:
        start, end, cls = line.split()
        if merged and merged[-1][2] == cls and int(merged[-1][1], 16) + 1 == int(start, 16):
            merged[-1][1] = end
        else:
            merged.append([start, end, cls])
    write("graph.txt", ["%s %s %s" % tuple(run) for run in merged if run[2] != "O"])


if __name__ == "__main__":
    scripts()
    blocks()
    names()
    casing()
    graph()
