#!/usr/bin/env python3
"""Stores a family's full cases and vectors compactly, as the tests read them.

Usage: compact.py <full directory> <output directory> family...

Reads <family>.cases.txt (make_cases.py) and <family>.vectors.txt
(GenVectorsAll) from the full directory and writes, to the output directory:

* <family>.inputs.txt — the family's cases with every distinct input stored
  once: `text <escaped value>` lines number the values from 0, and each run
  of `input` lines of a case becomes one `inputs <ranges>` line
  (`0-41,57`), so shared corpora cost nothing per case. Values are
  re-escaped shorter (see shorten), and blobs written as `packed` lines
  (see Packer).
* <family>.expected.txt — what the image produced, per case: the lines
  before the first input verbatim (a construction error; one longer than
  LONG_LINE characters is stored as `digest <hex>` of that line alone),
  then one line per
  input holding the first 16 hex digits of the SHA-256 of that input's
  rendering (the vector lines after its `input` line, each ending in a line
  feed, with the JVM's helpful NullPointerException text cut after the class
  name), then `end`.

The full vectors stay reproducible: vectors.sh regenerates them before
compacting, and keeps them where it says.
"""
import hashlib
import os
import sys

NULL_POINTER = "java.lang.NullPointerException"
LONG_LINE = 512
REPEAT = 8


def blur(line):
    """Cuts every chained exception's helpful NullPointerException message."""
    parts = []
    for part in line.split(" | "):
        at = part.find(NULL_POINTER)
        parts.append(part if at < 0 else part[: at + len(NULL_POINTER)])
    return " | ".join(parts)


def digest(lines):
    text = "".join(blur(line) + "\n" for line in lines)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def ranges(numbers):
    out = []
    start = previous = numbers[0]
    for number in numbers[1:]:
        if number == previous + 1:
            previous = number
            continue
        out.append(str(start) if start == previous else "%d-%d" % (start, previous))
        start = previous = number
    out.append(str(start) if start == previous else "%d-%d" % (start, previous))
    return ",".join(out)


def unescape(text):
    """GenVectors.unesc: the UTF-16 units of an escaped value."""
    units = []
    at = 0
    while at < len(text):
        char = text[at]
        if char != "\\":
            units.append(ord(char))
            at += 1
            continue
        code = text[at + 1]
        if code == "u":
            units.append(int(text[at + 2 : at + 6], 16))
            at += 6
        else:
            units.append(ord({"\\": "\\", "t": "\t", "n": "\n", "r": "\r"}[code]))
            at += 2
    return units


def token(unit):
    """One unit as the compact files write it: printable text as itself."""
    if unit == 0x5C:
        return "\\\\"
    if unit in (0x09, 0x0A, 0x0D):
        return {0x09: "\\t", 0x0A: "\\n", 0x0D: "\\r"}[unit]
    if 0x20 <= unit < 0x7F:
        return chr(unit)
    printable = 0xA0 <= unit < 0xD800 or 0xE000 <= unit <= 0xFFFD
    if printable and unit not in (0x2028, 0x2029, 0xFEFF):
        return chr(unit)
    return "\\u%04x" % unit


def shorten(escaped):
    """Re-escapes a value: printable characters as UTF-8, and a unit
    repeated more than REPEAT times as the unit and `\\{n}`, n more copies."""
    tokens = [token(unit) for unit in unescape(escaped)]
    out = []
    at = 0
    while at < len(tokens):
        end = at
        while end < len(tokens) and tokens[end] == tokens[at]:
            end += 1
        if end - at > REPEAT:
            out.append("%s\\{%d}" % (tokens[at], end - at - 1))
        else:
            out.extend(tokens[at:end])
        at = end
    return "".join(out)


def byte_text(data):
    """Bytes as `bytes` lines write them: printable ASCII as itself, `\\\\`
    and `\\xHH` for the rest."""
    out = []
    for byte in data:
        if byte == 0x5C:
            out.append("\\\\")
        elif 0x20 <= byte < 0x7F:
            out.append(chr(byte))
        else:
            out.append("\\x%02x" % byte)
    return "".join(out)


class Packer:
    """Blobs as `packed` lines: the bytes of every earlier blob of the family
    (in file order) and of the blob itself so far form a history, and a run
    of MINIMUM_COPY or more bytes found in it is written `\\c<distance>,<length>;`
    (copied from `distance` bytes back, overlapping allowed); other bytes as
    byte_text writes them."""

    MINIMUM_COPY = 8
    CANDIDATES = 8

    def __init__(self):
        self.history = bytearray()
        self.positions = {}

    def remember(self, at):
        key = bytes(self.history[at : at + self.MINIMUM_COPY])
        if len(key) == self.MINIMUM_COPY:
            bucket = self.positions.setdefault(key, [])
            bucket.append(at)
            if len(bucket) > self.CANDIDATES:
                del bucket[0]

    def pack(self, data):
        out = []
        start = len(self.history)
        self.history.extend(data)
        # positions become searchable once all their key bytes are known
        indexed = max(0, start - self.MINIMUM_COPY + 1)
        at = start
        end = len(self.history)
        while at < end:
            while indexed < at:
                self.remember(indexed)
                indexed += 1
            key = bytes(self.history[at : at + self.MINIMUM_COPY])
            best_length, best_from = 0, 0
            for candidate in reversed(self.positions.get(key, [])):
                length = 0
                while at + length < end and self.history[candidate + length] == self.history[at + length]:
                    length += 1
                if length > best_length:
                    best_length, best_from = length, candidate
            if best_length >= self.MINIMUM_COPY:
                out.append("\\c%d,%d;" % (at - best_from, best_length))
                at += best_length
            else:
                out.append(byte_text(self.history[at : at + 1]))
                at += 1
        while indexed < end:
            self.remember(indexed)
            indexed += 1
        return "".join(out)


def shorten_line(line, packer):
    """A case line written compactly."""
    fields = line.split("\t")
    if fields[0] == "prop":
        fields[2] = shorten(fields[2])
        fields[4] = shorten(fields[4])
    elif fields[0] == "field":
        fields[1] = shorten(fields[1])
    elif fields[0] == "data":
        fields = ["packed", fields[1], packer.pack(bytes.fromhex(fields[2]))]
    return "\t".join(fields)


def compact_cases(lines):
    """Returns (table lines, case lines, {case: [(field, escaped input)]})."""
    table = {}
    out = []
    inputs = {}
    packer = Packer()
    pending = []
    field = "f"
    identifier = None

    def flush():
        if pending:
            out.append("inputs\t" + ranges(pending))
            pending.clear()

    for line in lines:
        if line.startswith("#") or not line:
            continue
        kind, _, rest = line.partition("\t")
        if kind == "input":
            pending.append(table.setdefault(rest, len(table)))
            inputs[identifier].append((field, rest))
            continue
        flush()
        if kind == "case":
            identifier = rest
            field = "f"
            assert identifier not in inputs, "duplicate case " + identifier
            inputs[identifier] = []
        elif kind == "field":
            field = rest
        out.append(shorten_line(line, packer))
    flush()
    texts = sorted(table, key=table.get)
    return ["text\t" + shorten(text) for text in texts], out, inputs


def compact_vectors(lines, inputs):
    out = []
    identifier = None
    block = None
    seen = []

    def close():
        if block is not None:
            out.append(digest(block))

    for line in lines:
        if line.startswith("case\t"):
            identifier = line[5:]
            block = None
            seen = []
            out.append(line)
        elif line.startswith("input\t"):
            close()
            _, field, text = line.split("\t", 2)
            seen.append((field, text))
            block = []
        elif line == "end":
            close()
            block = None
            expected = inputs.pop(identifier, None)
            assert expected is None or not seen or expected == seen, "inputs differ in " + identifier
            out.append(line)
        elif block is None:
            out.append(line if len(line) <= LONG_LINE else "digest\t" + digest([line]))
        else:
            block.append(line)
    assert not [name for name in inputs], "cases without vectors: %s" % sorted(inputs)[:5]
    return out


def main():
    source, target = sys.argv[1], sys.argv[2]
    for family in sys.argv[3:]:
        def read(suffix):
            with open(os.path.join(source, "%s.%s.txt" % (family, suffix)), encoding="ascii") as handle:
                return handle.read().split("\n")

        table, cases, inputs = compact_cases(read("cases"))
        expected = compact_vectors(read("vectors"), inputs)
        header = "# Written by compact.py from the full files; see README.md."
        with open(os.path.join(target, family + ".inputs.txt"), "w", encoding="utf-8", newline="\n") as handle:
            handle.write("\n".join([header] + table + cases) + "\n")
        with open(os.path.join(target, family + ".expected.txt"), "w", encoding="ascii", newline="\n") as handle:
            handle.write("\n".join([header] + expected) + "\n")
        print("%s: %d distinct inputs" % (family, len(table)))


if __name__ == "__main__":
    main()
