#!/usr/bin/env python3
"""Extracts the packed JFlex 1.5 scanner tables from Lucene 4.7.2's generated
scanner sources into the binary files froe's JFlex runtime reads.

Usage: jflex_tables.py <lucene-analyzers-common-4.7.2 source root> <output dir>

For each scanner the output <name>.bin is, little-endian:
  "JFLX", u32 ZZ_BUFFERSIZE, u32 n, i32 x n ZZ_LEXSTATE,
  then five sections -- CMAP, ACTION, ROWMAP, TRANS, ATTRIBUTE -- each
  u32 declared size (the unpack loop bound for CMAP, the result array length
  for the others), u32 packed length in UTF-16 units, u16 x length packed units
  (the concatenation of the _PACKED_0.._PACKED_n string constants).
The packed strings are decoded exactly as javac reads the Java literals.
"""
import os
import re
import struct
import sys

SCANNERS = {
    "classic": "org/apache/lucene/analysis/standard/ClassicTokenizerImpl.java",
    "standard": "org/apache/lucene/analysis/standard/StandardTokenizerImpl.java",
    "standard31": "org/apache/lucene/analysis/standard/std31/StandardTokenizerImpl31.java",
    "standard34": "org/apache/lucene/analysis/standard/std34/StandardTokenizerImpl34.java",
    "standard40": "org/apache/lucene/analysis/standard/std40/StandardTokenizerImpl40.java",
    "uax29": "org/apache/lucene/analysis/standard/UAX29URLEmailTokenizerImpl.java",
    "uax29_31": "org/apache/lucene/analysis/standard/std31/UAX29URLEmailTokenizerImpl31.java",
    "uax29_34": "org/apache/lucene/analysis/standard/std34/UAX29URLEmailTokenizerImpl34.java",
    "uax29_36": "org/apache/lucene/analysis/standard/std36/UAX29URLEmailTokenizerImpl36.java",
    "uax29_40": "org/apache/lucene/analysis/standard/std40/UAX29URLEmailTokenizerImpl40.java",
    "wikipedia": "org/apache/lucene/analysis/wikipedia/WikipediaTokenizerImpl.java",
    "html_strip": "org/apache/lucene/analysis/charfilter/HTMLStripCharFilter.java",
}


def java_unicode_escapes(text):
    """javac's first pass: \\uXXXX (with an odd number of preceding backslashes)."""
    out = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == "\\":
            run = 0
            j = i
            while j < len(text) and text[j] == "\\":
                run += 1
                j += 1
            if run % 2 == 1 and j < len(text) and text[j] == "u":
                out.append("\\" * (run - 1))
                k = j
                while text[k] == "u":
                    k += 1
                out.append(chr(int(text[k:k + 4], 16)))
                i = k + 4
                continue
            out.append("\\" * run)
            i = j
            continue
        out.append(c)
        i += 1
    return "".join(out)


def literal_units(body):
    """The UTF-16 units of a Java string literal's body (after unicode escapes)."""
    units = []
    i = 0
    simple = {"b": 8, "t": 9, "n": 10, "f": 12, "r": 13, '"': 34, "'": 39, "\\": 92}
    while i < len(body):
        c = body[i]
        if c != "\\":
            units.extend(struct.unpack("<%dH" % (len(c.encode("utf-16-le", "surrogatepass")) // 2),
                                       c.encode("utf-16-le", "surrogatepass")))
            i += 1
            continue
        n = body[i + 1]
        if n in simple:
            units.append(simple[n])
            i += 2
            continue
        m = re.match(r"[0-3][0-7]{0,2}|[4-7][0-7]?", body[i + 1:])
        units.append(int(m.group(0), 8))
        i += 1 + len(m.group(0))
    return units


def string_constant(source, name):
    m = re.search(r"private static final String %s\s*=\s*((?:\"(?:[^\"\\]|\\.)*\"\s*\+?\s*)+);" % name, source, re.S)
    if not m:
        return None
    units = []
    for part in re.finditer(r"\"((?:[^\"\\]|\\.)*)\"", m.group(1), re.S):
        units.extend(literal_units(part.group(1)))
    return units


def packed(source, base):
    units = []
    index = 0
    while True:
        part = string_constant(source, "%s_%d" % (base, index))
        if part is None:
            break
        units.extend(part)
        index += 1
    assert index > 0, base
    return units


def array_size(source, function):
    m = re.search(r"int \[\] %s\(\) \{\s*int \[\] result = new int\[(\d+)\];" % function, source)
    return int(m.group(1))


def convert(source):
    source = java_unicode_escapes(source)
    buffer_size = int(re.search(r"ZZ_BUFFERSIZE = (\d+);", source).group(1))
    lexstate = [int(x) for x in re.search(r"ZZ_LEXSTATE\[\] = \{([^}]*)\}", source).group(1).replace(",", " ").split()]
    cmap = string_constant(source, "ZZ_CMAP_PACKED")
    cmap_bound = int(re.search(r"zzUnpackCMap\(String packed\) \{.*?while \(i < (\d+)\)", source, re.S).group(1))
    sections = [(cmap_bound, cmap)]
    for base, function in (("ZZ_ACTION_PACKED", "zzUnpackAction"), ("ZZ_ROWMAP_PACKED", "zzUnpackRowMap"),
                           ("ZZ_TRANS_PACKED", "zzUnpackTrans"), ("ZZ_ATTRIBUTE_PACKED", "zzUnpackAttribute")):
        sections.append((array_size(source, function), packed(source, base)))
    out = bytearray(b"JFLX")
    out += struct.pack("<II", buffer_size, len(lexstate))
    out += struct.pack("<%di" % len(lexstate), *lexstate)
    for declared, units in sections:
        out += struct.pack("<II", declared, len(units))
        out += struct.pack("<%dH" % len(units), *units)
    return bytes(out)


def main():
    root, out_dir = sys.argv[1], sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)
    for name, path in SCANNERS.items():
        with open(os.path.join(root, path), encoding="utf-8") as handle:
            data = convert(handle.read())
        with open(os.path.join(out_dir, name + ".bin"), "wb") as handle:
            handle.write(data)
        print(name, len(data))


if __name__ == "__main__":
    main()
