"""Writes the AppleSingleFileParser corpus: AppleSingle v2 files with
data/resource forks, real names, comments, dates and finder info in
every order, plus header mutations and truncations. Usage:
python3 gen_applefile.py <out-dir>. Deterministic (random.Random(20261209))."""
import os
import random
import struct
import sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
rng = random.Random(20261209)
count = 0


def emit(data, kind):
    global count
    name = "%04d-%s" % (count, kind)
    with open(os.path.join(out, name + ".bin"), "wb") as f:
        f.write(bytes(data))
    with open(os.path.join(out, name + ".type"), "w") as f:
        f.write("application/applefile")
    count += 1


PAYLOADS = {
    1: [b"hello world\n", b"%PDF-1.4\n", b"PK\x03\x04", b"<html><body>x</body></html>", b"", b"\x00" * 40],
    2: [b"resource fork", b""],
    3: [b"report.txt", b"caf\xe9.doc", b"", b"a" * 64],
    4: [b"a comment"],
    8: [struct.pack(">iiii", 1, 2, 3, 4)],
    9: [bytes(32)],
    10: [bytes(4)],
    7: [b"unknown"],
}


def applesingle(ids=None, shuffle=True, gap=0, version=0x00020000, magic=0x00051600):
    ids = ids if ids is not None else rng.sample(list(PAYLOADS), rng.randrange(1, 6))
    n = len(ids)
    header = struct.pack(">II", magic, version) + bytes(16) + struct.pack(">h", n)
    offset = 26 + 12 * n
    bodies = []
    for i in ids:
        data = rng.choice(PAYLOADS[i])
        offset += rng.choice([0, 0, gap])
        bodies.append((i, offset, data))
        offset += len(data)
    order = bodies[:]
    if shuffle:
        rng.shuffle(order)
    entries = b"".join(struct.pack(">III", i, o, len(d)) for i, o, d in order)
    blob = bytearray(header + entries)
    for i, o, d in bodies:
        if len(blob) < o:
            blob += bytes(o - len(blob))
        blob[o:o + len(d)] = d
    return bytes(blob)


for i in range(200):
    emit(applesingle(gap=rng.choice([0, 3, 100])), "file")
for i in range(20):
    emit(applesingle(version=rng.choice([0x00010000, 0, 0xFFFFFFFF])), "version")
for i in range(60):
    data = bytearray(applesingle())
    for _ in range(rng.randrange(1, 4)):
        pos = rng.randrange(min(len(data), 26 + 12 * 3))
        data[pos] = rng.choice([0x00, 0xFF, 0x01, 0x80, rng.randrange(256)])
    emit(data, "mut")
for i in range(50):
    data = applesingle()
    emit(data[: rng.randrange(1, len(data) + 1)], "cut")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", 0), "no-entries")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", -1), "negative")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", 1)
     + struct.pack(">III", 3, 38, 0x50000000), "huge-name")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", 1)
     + struct.pack(">III", 3, 38, 0x3FFFFFFF), "big-name")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", 2)
     + struct.pack(">III", 1, 62, 5) + struct.pack(">III", 3, 64, 2) + b"hello", "overlap")
emit(struct.pack(">II", 0x00051600, 0x00020000) + bytes(16) + struct.pack(">h", 2)
     + struct.pack(">III", 1, 50, 1) + struct.pack(">III", 1, 50, 1) + b"xyz", "two-forks")
print(count)
