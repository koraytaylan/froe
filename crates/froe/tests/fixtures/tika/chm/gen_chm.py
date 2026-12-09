#!/usr/bin/env python3
"""CHM (ITSF) vectors for Tika 1.28.5's ChmParser.

Usage: gen_chm.py OUT_DIR [COUNT]

Writes NNNN.bin and NNNN.type. Deterministic: random.Random(20261211).

The writer lays a file out as HTML Help Workshop does and as chmlib and
Tika's ChmExtractor read it: an ITSF v3 header, header section 0, the
directory (ITSP header, one or more PMGL listing chunks, optionally a PMGI
index chunk), then content section 0 holding the uncompressed files and the
MSCompressed storage: ControlData (LZXC, version 2), the LZX ResetTable and
the Content stream. Content is an LZX stream of UNCOMPRESSED blocks, one per
0x8000-byte frame, each frame's compressed offset in the reset table (a
valid LZX stream: E8-translation bit at each reset, block type 3, 24-bit
size, realignment, R0-R2, the raw bytes, a pad byte after an odd length).
Files go to section 0 (uncompressed) or section 1 (MSCompressed). About a
third of the inputs are then mutated (truncated, header fields changed,
bytes flipped).
"""

import os
import random
import struct
import sys

TYPES = ["application/vnd.ms-htmlhelp", "application/chm", "application/x-chm"]
FRAME = 0x8000
RESET_TABLE = "::DataSpace/Storage/MSCompressed/Transform/{7FC28940-9D31-11D0-9B27-00A0C91E9C7C}/InstanceData/ResetTable"


def encint(value):
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append(0x80 | (value & 0x7F))
        value >>= 7
    return bytes(reversed(out))


class Bits:
    """LZX bit writer: 16-bit little-endian words, most significant bit first."""

    def __init__(self):
        self.words = bytearray()
        self.acc = 0
        self.n = 0

    def put(self, value, count):
        for i in range(count - 1, -1, -1):
            self.acc = (self.acc << 1) | ((value >> i) & 1)
            self.n += 1
            if self.n == 16:
                self.words += struct.pack("<H", self.acc)
                self.acc = 0
                self.n = 0

    def align(self):
        if self.n:
            self.put(0, 16 - self.n)


def lzx_uncompressed(data, reset_interval):
    """The LZX stream and the compressed offset of each frame."""
    out = bytearray()
    offsets = []
    for frame_no, start in enumerate(range(0, max(len(data), 1), FRAME)):
        frame = data[start:start + FRAME]
        if not frame:
            break
        offsets.append(len(out))
        bits = Bits()
        if frame_no % reset_interval == 0:
            bits.put(0, 1)  # no E8 translation
        bits.put(3, 3)
        bits.put(len(frame) >> 8, 16)
        bits.put(len(frame) & 0xFF, 8)
        bits.align()
        out += bits.words
        out += struct.pack("<III", 1, 1, 1)
        out += frame
        if len(frame) & 1:
            out += b"\x00"
    return bytes(out), offsets


def html_page(rng, title):
    body = " ".join(rng.choice(["Hello", "help", "topic", "<b>bold</b>", "&amp;", "caf\xe9", "line<br>"]) for _ in range(rng.randrange(1, 40)))
    return ("<html><head><title>%s</title></head><body><p>%s</p></body></html>" % (title, body)).encode("latin-1")


def build(rng):
    files = []
    for i in range(rng.randrange(0, 6)):
        name = "/" + rng.choice(["index", "page%d" % i, "topic_%d" % i, "a/b%d" % i]) + rng.choice([".html", ".htm", ".css", ".txt", ".HTM"])
        files.append((name, html_page(rng, name), rng.random() < 0.7))
    if rng.random() < 0.1:
        files.append(("/big.html", html_page(rng, "big") * 150, True))  # several frames
    files.append(("/#SYSTEM", bytes(rng.randrange(256) for _ in range(20)), False))
    files.append(("/$FIftiMain", b"", False))
    reset_interval = rng.choice([1, 2, 4])
    window = rng.choice([1, 2, 4])  # x 0x8000
    # compressed section stream
    stream = bytearray()
    entries = {}
    for name, data, compressed in files:
        if compressed:
            entries[name] = (1, len(stream), len(data))
            stream += data
    content, offsets = lzx_uncompressed(bytes(stream), reset_interval)
    control = struct.pack("<I", 6) + b"LZXC" + struct.pack("<IIIII", 2, reset_interval, window, 1, 0)
    reset = struct.pack("<IIII", 2, len(offsets), 8, 0x28)
    reset += struct.pack("<QQQ", len(stream), len(content), FRAME)
    reset += b"".join(struct.pack("<Q", o) for o in offsets)
    # section 0 layout
    sec0 = bytearray()
    for name, data, compressed in files:
        if not compressed:
            entries[name] = (0, len(sec0), len(data))
            sec0 += data
    for name, data in (("::DataSpace/Storage/MSCompressed/ControlData", control),
                       (RESET_TABLE, reset),
                       ("::DataSpace/Storage/MSCompressed/Content", content),
                       ("::DataSpace/NameList", b"\x00" * 8)):
        entries[name] = (0, len(sec0), len(data))
        sec0 += data
    entries["/"] = (0, 0, 0)
    # directory chunks
    block_len = rng.choice([0x1000, 0x1000, 0x400, 0x200])
    names = sorted(entries, key=lambda n: n.lower())
    listings = []
    chunk = bytearray()
    for name in names:
        section, offset, length = entries[name]
        raw = name.encode("utf-8")
        entry = encint(len(raw)) + raw + encint(section) + encint(offset) + encint(length)
        if 0x14 + len(chunk) + len(entry) > block_len - 4:
            listings.append(chunk)
            chunk = bytearray()
        chunk += entry
    listings.append(chunk)
    with_index = len(listings) > 1 and rng.random() < 0.5
    chunks = []
    for i, body in enumerate(listings):
        prev = i - 1 if i > 0 else -1
        nxt = i + 1 if i + 1 < len(listings) else -1
        free = block_len - 0x14 - len(body)
        head = b"PMGL" + struct.pack("<IIii", free, 0, prev, nxt)
        chunks.append(head + body + b"\x00" * free)
    if with_index:
        body = b"".join(encint(1) + b"/" + encint(i) for i in range(len(listings)))
        chunks.append(b"PMGI" + struct.pack("<I", block_len - 8 - len(body)) + body + b"\x00" * (block_len - 8 - len(body)))
    itsp = b"ITSP" + struct.pack("<iiiIiiiiiiIi", 1, 0x54, 0x0A, block_len, 2, 2 if with_index else 1,
                                  len(listings) if with_index else -1, 0, len(listings) - 1, -1, len(chunks), 0x409)
    itsp += bytes.fromhex("6A92025D2E21D0119DF900A0C922E6EC") + struct.pack("<iiii", 0x54, -1, -1, -1)
    directory = itsp + b"".join(chunks)
    dir_offset = 0x60 + 0x18
    data_offset = dir_offset + len(directory)
    total = data_offset + len(sec0)
    itsf = b"ITSF" + struct.pack("<iiiII", 3, 0x60, 1, rng.randrange(1 << 32), 0x409)
    itsf += bytes.fromhex("10FDFC7C9F7BD011903300AA004E6E6E") + bytes.fromhex("11FDFC7C9F7BD011903300AA004E6E6E")
    itsf += struct.pack("<QQQQQ", 0x60, 0x18, dir_offset, len(directory), data_offset)
    sect0 = struct.pack("<IIQII", 0x1FE, 0, total, 0, 0)
    return bytearray(itsf + sect0 + directory + sec0)


def mutate(rng, data):
    kind = rng.randrange(8)
    if kind == 0:
        return data[: rng.randrange(1, len(data))]
    if kind == 1:  # header fields
        field = rng.choice([4, 8, 0x48, 0x50, 0x58, 0x78 + 4, 0x78 + 16, 0x78 + 32])
        data[field:field + 4] = struct.pack("<I", rng.choice([0, 1, 2, 0xFFFFFFFF, 0x7FFFFFFF, rng.randrange(1 << 16)]))
        return data
    if kind == 2:
        for _ in range(rng.randrange(1, 10)):
            i = rng.randrange(len(data))
            data[i] = rng.randrange(256)
        return data
    if kind == 3:  # break the LZXC signature or the reset table version
        i = data.find(b"LZXC")
        if i >= 0:
            data[i + rng.choice([0, 4, 8, 12])] ^= rng.choice([1, 0x80, 0xFF])
        return data
    if kind == 4:  # PMGL free space / next block
        i = data.find(b"PMGL")
        if i >= 0:
            off = rng.choice([4, 16])
            data[i + off:i + off + 4] = struct.pack("<i", rng.choice([0, 1, -2, 5, 100000]))
        return data
    if kind == 5:
        return bytearray(b"ITSF" + bytes(rng.randrange(256) for _ in range(rng.randrange(0, 200))))
    if kind == 6:
        return bytearray(bytes(rng.randrange(256) for _ in range(rng.randrange(1, 300))))
    return data + bytes(rng.randrange(256) for _ in range(rng.randrange(1, 100)))


def main():
    out = sys.argv[1]
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 300
    os.makedirs(out, exist_ok=True)
    rng = random.Random(20261211)
    for n in range(count):
        data = build(rng)
        if rng.random() < 0.35:
            data = mutate(rng, data)
        name = os.path.join(out, "%04d" % n)
        with open(name + ".bin", "wb") as f:
            f.write(bytes(data))
        with open(name + ".type", "w") as f:
            f.write(TYPES[n % 3])


if __name__ == "__main__":
    main()
