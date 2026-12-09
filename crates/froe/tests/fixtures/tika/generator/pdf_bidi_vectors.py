"""Compacts PdfBidiVectors.java's vector output into pdf-text/bidi-vectors.txt.

Usage: python3 pdf_bidi_vectors.py <vectors.txt> <bidi-vectors out>

The output keeps the "POOL" lines, then for every 1000 vector lines
"DIGEST <index of the first> <sha256 of the lines, each ending in "\n">",
then "LINE <index> <line>" for the first 300 vector lines and every 500th
one after them. Indexes count vector lines from 0, the pools excluded.
"""
import hashlib
import sys

CHUNK = 1000


def main():
    source, target = sys.argv[1], sys.argv[2]
    pools, lines = [], []
    with open(source, encoding="utf-8") as handle:
        for line in handle:
            line = line.rstrip("\n")
            (pools if line.startswith("POOL ") else lines).append(line)
    with open(target, "w", encoding="utf-8") as out:
        for line in pools:
            out.write(line + "\n")
        for start in range(0, len(lines), CHUNK):
            text = "".join(line + "\n" for line in lines[start:start + CHUNK])
            digest = hashlib.sha256(text.encode("utf-8")).hexdigest()
            out.write(f"DIGEST {start} {digest}\n")
        for index, line in enumerate(lines):
            if index < 300 or index % 500 == 0:
                out.write(f"LINE {index} {line}\n")


if __name__ == "__main__":
    main()
