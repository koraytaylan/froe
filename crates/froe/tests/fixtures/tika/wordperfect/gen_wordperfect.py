#!/usr/bin/env python3
"""WordPerfect 5.x / 6+ vectors for Tika 1.28.5's WordPerfectParser.

Usage: gen_wordperfect.py OUT_DIR [COUNT]

Writes NNNN.bin and NNNN.type. Deterministic: random.Random(20261209).
Documents follow the layout WPPrefixAreaExtractor and the WP5/WP6
document-area extractors read: a 16-byte prefix ("\\xffWPC", document-area
pointer, product type, file type, major/minor version, encryption, index
pointer), for 6+ an index header carrying the file size at bytes 20-23,
then the document area as a stream of character and function codes.
About a third of the inputs are mutated (truncated, bytes flipped,
spliced, header fields changed).
"""

import os
import random
import struct
import sys

TYPES = [
    "application/vnd.wordperfect; version=5.0",
    "application/vnd.wordperfect; version=5.1",
    "application/vnd.wordperfect; version=6.x",
]

WORDS = [b"Hello", b"world", b"WordPerfect", b"text", b"Tika", b"paragraph",
         b"a", b"of", b"the", b"document", b"x" * 37, b"0123456789",
         b"<&>\"'", b"tab\there"]


def header(rng, major, minor, file_type, doc_ptr, encrypted, file_size):
    head = b"\xffWPC" + struct.pack("<I", doc_ptr & 0xFFFFFFFF)
    head += bytes([1, file_type, major, minor])
    head += struct.pack("<H", encrypted) + struct.pack("<H", rng.randrange(0, 0x10000))
    if major == 2:
        # index header: 4 reserved bytes, file size, 6 more bytes
        head += bytes(rng.randrange(256) for _ in range(4))
        head += struct.pack("<I", file_size & 0xFFFFFFFF)
        head += bytes(rng.randrange(256) for _ in range(6))
    return head


def text(rng):
    out = bytearray()
    for _ in range(rng.randrange(1, 8)):
        out += rng.choice(WORDS) + b" "
    return bytes(out)


def wp5_token(rng):
    k = rng.randrange(20)
    if k < 6:
        return text(rng)
    if k == 6:
        return bytes([rng.choice([10, 11, 12, 13, 140, 153, 160, 169, 170, 171])])
    if k == 7:
        return bytes([rng.randrange(144, 150)])
    if k == 8:  # extended character: 192 charval charset 192
        charset = rng.choice([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 200])
        charval = rng.randrange(0, 260 if rng.random() < 0.3 else 100)
        return bytes([192, charval & 0xFF, charset, 192])
    if k == 9:  # fixed-length functions 193..207
        code = rng.randrange(193, 208)
        size = {193: 9, 194: 11, 195: 3, 196: 3, 197: 5, 198: 6, 199: 7,
                200: 4, 201: 5, 202: 6, 203: 6, 204: 8, 205: 10, 206: 10,
                207: 12}[code]
        return bytes([code]) + bytes(rng.randrange(256) for _ in range(size - 2)) + bytes([code])
    if k == 10:  # variable-length functions 208..255
        code = rng.randrange(208, 256)
        body = bytes(rng.randrange(256) for _ in range(rng.randrange(0, 12)))
        return bytes([code, rng.randrange(256)]) + struct.pack("<H", len(body)) + body
    if k == 11:  # other single bytes: controls and ignored codes
        return bytes([rng.choice(list(range(0, 10)) + list(range(14, 32)) + [127]
                             + list(range(128, 144)) + list(range(150, 192)))])
    if k == 12:
        return bytes([10])
    return text(rng)


def wp6_token(rng):
    k = rng.randrange(22)
    if k < 6:
        return text(rng)
    if k == 6:
        return bytes([rng.choice([128, 129, 132, 135, 137, 198])])
    if k == 7:  # page number pair
        return bytes([138]) + text(rng)[:5] + bytes([139])
    if k == 8:  # extended character: 240 charval charset 240
        charset = rng.choice(list(range(15)) + [15, 99])
        charval = rng.randrange(0, 260 if rng.random() < 0.3 else 120)
        return bytes([240, charval & 0xFF, charset, 240])
    if k == 9:  # undo / insert
        return bytes([241, rng.choice([0, 1, 3, 4, 7]), rng.randrange(256), rng.randrange(256), 241])
    if k == 10:  # fixed-length functions 242..254
        code = rng.randrange(242, 255)
        size = {242: 3, 243: 3, 244: 3, 245: 3, 246: 4, 247: 4, 248: 4,
                249: 5, 250: 5, 251: 6, 252: 6, 253: 8, 254: 8}[code]
        return bytes([code]) + bytes(rng.randrange(256) for _ in range(size - 2)) + bytes([code])
    if k in (11, 12):  # variable-length functions 208..239; size counts the 4-byte head
        code = rng.choice([208, 208, 208, 213, 224] + list(range(209, 240)))
        sub = rng.randrange(0, 32) if code == 208 else rng.randrange(256)
        body = bytes(rng.randrange(256) for _ in range(rng.randrange(0, 10)))
        size = len(body) + 4 if rng.random() < 0.9 else rng.randrange(0, 4)
        return bytes([code, sub]) + struct.pack("<H", size) + body
    if k == 13:  # controls 1..32 map to the international characters
        return bytes([rng.randrange(0, 33)])
    if k == 14:  # ignored and paragraph-ending codes
        return bytes([rng.choice([127, 130, 131, 133, 134, 136] + list(range(140, 198)) + list(range(199, 208)))])
    if k == 15 and rng.random() < 0.2:
        return bytes([255]) + text(rng) + bytes([255])
    return text(rng)


def document(rng, major):
    area = bytearray()
    if rng.random() < 0.03:
        # one long paragraph: past the 4096-character flush
        for _ in range(rng.randrange(120, 300)):
            area += text(rng)
        return bytes(area)
    for _ in range(rng.randrange(0, 40)):
        area += wp6_token(rng) if major == 2 else wp5_token(rng)
    return bytes(area)


def build(rng):
    major = rng.choice([0, 0, 2, 2, 2])
    minor = rng.choice([0, 1, 2]) if major == 0 else rng.choice([0, 1, 2])
    file_type = 10 if major == 0 else 36
    area = document(rng, major)
    prefix_len = 16 if major == 0 else 30
    pad = bytes(rng.randrange(256) for _ in range(rng.choice([0, 0, 4, 20])))
    doc_ptr = prefix_len + len(pad)
    size = prefix_len + len(pad) + len(area)
    data = header(rng, major, minor, file_type, doc_ptr, 0, size) + pad + area
    return bytearray(data)


def mutate(rng, data):
    kind = rng.randrange(10)
    if kind == 0 and len(data) > 1:  # truncate
        return data[: rng.randrange(1, len(data))]
    if kind == 1:  # flip bytes in the document area
        for _ in range(rng.randrange(1, 6)):
            i = rng.randrange(len(data))
            data[i] = rng.randrange(256)
        return data
    if kind == 2:  # major version
        data[10] = rng.choice([1, 3, 5, 0xFF])
        return data
    if kind == 3:  # encrypted
        data[12:14] = struct.pack("<H", rng.randrange(1, 0x10000))
        return data
    if kind == 4:  # document-area pointer beyond the end, or negative
        data[4:8] = struct.pack("<I", rng.choice([len(data) + rng.randrange(1, 50), 0x80000000 | rng.randrange(1 << 31), 0]))
        return data
    if kind == 5:  # header only, or shorter
        return data[: rng.choice([1, 4, 8, 15, 16, 17, 20, 23, 24, 29, 30])]
    if kind == 6:  # random tail
        return data + bytes(rng.randrange(256) for _ in range(rng.randrange(1, 200)))
    if kind == 7:  # file size with the top bit set (6+), or garbage file id
        if len(data) >= 24:
            data[20:24] = struct.pack("<I", 0x80000000 | rng.randrange(1 << 31))
        data[0:4] = bytes(rng.randrange(256) for _ in range(4))
        return data
    if kind == 8:  # cut inside the last function
        return data[: max(1, len(data) - rng.randrange(1, 4))]
    return bytearray(bytes(rng.randrange(256) for _ in range(rng.randrange(1, 300))))


def main():
    out = sys.argv[1]
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 800
    os.makedirs(out, exist_ok=True)
    rng = random.Random(20261209)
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
