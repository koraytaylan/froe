"""Packs the detection vectors into tests/fixtures/tika/detect.

usage: python3 pack_detect_vectors.py <vector-dir> <detect.jsp output> <out-dir>

<out-dir>/vectors.bin holds each NNNNN.bin as a 4-byte little-endian length
and its bytes, in name order; <out-dir>/expected.txt the type the image's
DefaultDetector gave each, one per line in the same order.
"""

import os
import struct
import sys

vectors, answers, out = sys.argv[1], sys.argv[2], sys.argv[3]
types = {}
for line in open(answers, encoding="utf-8"):
    fields = line.rstrip("\n").split("\t")
    if len(fields) >= 2 and fields[0].endswith(".bin"):
        types[fields[0]] = fields[1]
names = sorted(name for name in os.listdir(vectors) if name.endswith(".bin"))
assert set(names) == set(types), "every vector needs an answer"
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, "vectors.bin"), "wb") as packed:
    for name in names:
        data = open(os.path.join(vectors, name), "rb").read()
        packed.write(struct.pack("<I", len(data)) + data)
with open(os.path.join(out, "expected.txt"), "w", encoding="utf-8") as expected:
    for name in names:
        expected.write(types[name] + "\n")
print(len(names))
