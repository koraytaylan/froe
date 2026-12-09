"""Writes the DBFParser corpus: dBASE / FoxPro tables of every version byte
and column type Tika's DBFReader knows, and mutations. Usage:
python3 gen_dbf.py <out-dir>. Deterministic (random.Random(20261209)).
Most tables keep at most 20 bytes of character data in their first ten
rows: above that the parser runs the ICU4J-derived encoding detector,
which froe leaves to the text-detection port (those inputs are refused)."""
import os
import random
import struct
import sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
rng = random.Random(20261209)
count = 0
VERSIONS = [0x02, 0x03, 0x30, 0x31, 0x32, 0x43, 0x63, 0x83, 0x8B, 0xCB, 0xF5, 0xE5, 0xFB]
TYPES = "CYDTBIGPFLMN+@O0"


def emit(data, kind):
    global count
    name = "%04d-%s" % (count, kind)
    with open(os.path.join(out, name + ".bin"), "wb") as f:
        f.write(bytes(data))
    with open(os.path.join(out, name + ".type"), "w") as f:
        f.write("application/x-dbf")
    count += 1


def value(t, length, budget):
    if t == "C":
        n = min(length, budget[0], rng.randrange(0, length + 1))
        budget[0] -= n
        text = bytes(rng.choice(b"abcXYZ 019\xe9\xfc\x00\x7f\x85") for _ in range(n))
        return text + b" " * (length - n)
    if t == "D":
        v = rng.choice([b"20240131", b"19991231", b"00000000", b"        ", b"2024-1-1", b"+1231231",
                        b"-0010101", b"abcdefgh", b"2024013", b"99999999"])
        return (v + b" " * length)[:length]
    if t == "T":
        if length >= 8:
            d = rng.choice([2451545, 0, 1, -1, 2299160, 2299161, 2440588, 5373484, 2147483647,
                            -2147483648, rng.randrange(-2**31, 2**31)])
            return struct.pack("<ii", d, rng.randrange(0, 86400000)) + b"\x00" * (length - 8)
        return bytes(rng.randrange(256) for _ in range(length))
    if t in "NF":
        v = rng.choice([b"1", b"-12.5", b"  3.14", b"", b"*****", b"1e5"])
        return (b" " * length + v)[-length:] if length else b""
    if t == "L":
        return (rng.choice([b"T", b"F", b"?", b"Y", b"n", b" "]) + b" " * length)[:length]
    return bytes(rng.randrange(256) for _ in range(length))


def table(version=None, cols=None, rows=None, budget=20, eof=True, extra_header=0):
    version = rng.choice(VERSIONS) if version is None else version
    if cols is None:
        cols = []
        for i in range(rng.randrange(1, 7)):
            t = rng.choice(TYPES)
            length = {"D": 8, "T": 8, "L": 1, "I": 4, "B": 8, "Y": 8, "@": 8, "O": 8, "+": 4}.get(t, rng.randrange(1, 12))
            if rng.random() < 0.1:
                length = rng.randrange(0, 20)
            name = bytes(rng.choice(b"ABCDEFGHIJKLMNOP_0123456789") for _ in range(rng.randrange(1, 11)))
            if rng.random() < 0.1:
                name = rng.choice([b"caf\xe9", b"  pad  ", b"\x00\x00", b"\x01ctl", b"\xff"])
            cols.append((name, t, length, rng.randrange(0, 4)))
    nrows = rng.randrange(0, 15) if rows is None else rows
    reclen = 1 + sum(c[2] for c in cols)
    hdrlen = 32 + 32 * len(cols) + 1 + extra_header
    yy, mm, dd = rng.randrange(0, 256), rng.randrange(0, 14), rng.randrange(0, 33)
    head = struct.pack("<BBBBihh", version, yy, mm, dd, nrows, hdrlen, reclen)
    head += bytes(17) + bytes([rng.choice([0, 1, 3, 0x57, 0xC8])]) + bytes(2)
    for name, t, length, dec in cols:
        head += name[:11].ljust(11, b"\x00") + t.encode() + bytes(4) + bytes([length, dec]) + bytes(14)
    head += b"\x0d" + bytes(rng.randrange(256) for _ in range(extra_header))
    body = b""
    b = [budget]
    for r in range(nrows):
        body += rng.choice([b" ", b" ", b"*"])
        for name, t, length, dec in cols:
            body += value(t, length, b)
    if eof:
        body += b"\x1a"
    return head + body


for i in range(220):
    emit(table(extra_header=rng.choice([0, 0, 0, 263])), "table")
for v in VERSIONS:
    for t in TYPES:
        length = {"D": 8, "T": 8, "L": 1}.get(t, 6)
        emit(table(version=v, cols=[(b"F_" + t.encode(), t, length, 2)], rows=4), "v%02x-%s" % (v, "plus" if t == "+" else "at" if t == "@" else t))
for i in range(30):
    emit(table(budget=200, rows=rng.randrange(1, 12)), "detect")
for i in range(120):
    data = bytearray(table())
    for _ in range(rng.randrange(1, 4)):
        pos = rng.randrange(len(data))
        data[pos] = rng.choice([0x20, 0x2A, 0x1A, 0x0D, 0x00, 0xFF, rng.randrange(256)])
    emit(data, "mut")
for i in range(60):
    data = table()
    emit(data[: rng.randrange(1, len(data) + 1)], "cut")
emit(table(eof=False), "no-eof")
emit(table(rows=25), "many-rows")
emit(bytes([0x03]) + bytes(31) + b"\x0d", "no-cols")
emit(bytes([0x04]) + bytes(40), "bad-version")
print(count)
