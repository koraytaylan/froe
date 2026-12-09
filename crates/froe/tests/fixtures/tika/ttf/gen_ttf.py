"""Writes the TrueTypeParser corpus. Usage:
  python3 gen_ttf.py <dejavu-dir> <out-dir>
<dejavu-dir> holds the image's /usr/share/fonts/truetype/dejavu/*.ttf.
Two DejaVu fonts whole; every DejaVu font with its glyph outlines dropped
(empty glyf, zero loca) and with fewer glyphs; synthetic fonts covering
each table fontbox 2.0.35 reads (name encodings, post formats, cmap
formats 0-14, kern, GSUB, vertical tables, CFF, unknown tags); then seeded
mutations and truncations. Deterministic (random.Random(20261209))."""
import os
import random
import struct
import sys

rng = random.Random(20261209)
src, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
count = 0


def emit(data, kind):
    global count
    name = "%04d-%s" % (count, kind)
    with open(os.path.join(out, name + ".bin"), "wb") as f:
        f.write(bytes(data))
    with open(os.path.join(out, name + ".type"), "w") as f:
        f.write("application/x-font-ttf")
    count += 1


def tables_of(data):
    n = struct.unpack(">H", data[4:6])[0]
    result = []
    for i in range(n):
        tag, _, off, ln = struct.unpack(">4sIII", data[12 + 16 * i:28 + 16 * i])
        result.append((tag, data[off:off + ln]))
    return result


def build(tables, version=0x00010000, fix=None):
    """tables: list of (tag, bytes); fix(tag, offset, length) may alter the entry."""
    n = len(tables)
    head = struct.pack(">IHHHH", version, n, 16, 0, 0)
    offset = 12 + 16 * n
    directory, body = b"", b""
    for tag, data in tables:
        o, ln = offset + len(body), len(data)
        if fix:
            o, ln = fix(tag, o, ln)
        directory += struct.pack(">4sIII", tag, 0, o, ln)
        body += data + b"\0" * (-len(data) % 4)
    return head + directory + body


def head(created=3000000000, modified=3100000000, locfmt=0, version=0x00010000):
    return struct.pack(">IIIIHHqqhhhhHHhhh", version, 0x00010000, 0, 0x5F0F3CF5, 0, 2048,
                       created, modified, 0, -100, 1000, 900, 0, 8, 2, locfmt, 0)


def hhea(nh):
    return struct.pack(">I15hH", 0x00010000, 800, -200, 0, 1000, 0, 0, 900, 1, 0, 0, 0, 0, 0, 0, 0, nh)


def maxp(n, version=0x00010000):
    return struct.pack(">IH", version, n) + (bytes(26) if version >= 0x00010000 else b"")


def hmtx(nh, n, extra=None):
    data = b"".join(struct.pack(">Hh", 500, 10) for _ in range(nh))
    k = max(n - nh, 0) if extra is None else extra
    return data + b"".join(struct.pack(">h", 5) for _ in range(k))


def loca(n, fmt=0, zero=False):
    if fmt == 0:
        return b"".join(struct.pack(">H", 0 if zero else i) for i in range(n + 1))
    return b"".join(struct.pack(">I", 0 if zero else 2 * i) for i in range(n + 1))


def os2(length=96, version=4):
    data = struct.pack(">HhHHh", version, 500, 400, 5, 0) + bytes(22) + bytes(10) + bytes(16) + b"PfEd" + bytes(6)
    data += bytes(10) + bytes(8) + bytes(10)
    return data[:length]


def post(fmt=0x00030000, extra=b""):
    return struct.pack(">IIhhIIIII", fmt, 0, -100, 50, 0, 0, 0, 0, 0) + extra


def post2(indexes, names):
    data = struct.pack(">H", len(indexes)) + b"".join(struct.pack(">H", i) for i in indexes)
    return post(0x00020000, data + b"".join(bytes([len(s)]) + s for s in names))


STRINGS = ["Probe", "Probe Sans", "Bold Italic", "café ™", "\U0001F600 emoji", "  spaced  ", "", "x" * 40]


def encode(platform, encoding, text):
    if platform == 0 or (platform == 3 and encoding in (0, 1)):
        choice = rng.random()
        if choice < 0.1:
            return b"\xff\xfe" + text.encode("utf-16-le")
        if choice < 0.2:
            return b"\xfe\xff" + text.encode("utf-16-be")
        if choice < 0.25:
            return text.encode("utf-16-be") + b"\x00"
        if choice < 0.3:
            return b"\xd8\x00\x00A"
        return text.encode("utf-16-be")
    if platform == 2 and encoding == 1:
        return text.encode("utf-16-be")
    return text.encode("latin-1", "replace") if rng.random() < 0.8 else bytes(rng.randrange(256) for _ in range(6))


def name(records=None, bad_offset=False):
    if records is None:
        records = []
        for _ in range(rng.randrange(1, 12)):
            platform = rng.choice([0, 1, 2, 3, 3, 3, 4])
            encoding = rng.choice([0, 1, 1, 2, 10])
            records.append((platform, encoding, rng.choice([0x409, 0, 1]), rng.choice([0, 1, 2, 3, 4, 4, 5, 6, 7, 8]),
                            encode(platform, encoding, rng.choice(STRINGS))))
    storage, entries = b"", b""
    for platform, encoding, language, nid, data in records:
        off = len(storage)
        if bad_offset and rng.random() < 0.3:
            off = rng.choice([60000, 65535])
        entries += struct.pack(">HHHHHH", platform, encoding, language, nid, len(data), off)
        storage += data
    return struct.pack(">HHH", 0, len(records), 6 + 12 * len(records)) + entries + storage


def cmap_sub(fmt, n):
    if fmt == 0:
        return struct.pack(">HHH", 0, 262, 0) + bytes(range(256))
    if fmt == 2:
        keys = [0] * 256
        keys[0x81] = 8
        sub = struct.pack(">HHhH", 0, 256, 0, 0) + struct.pack(">HHhH", 0x40, 4, 0, 2)
        return struct.pack(">HHH", 2, 0, 0) + b"".join(struct.pack(">H", k) for k in keys) + sub + bytes(8) + struct.pack(">4H", 1, 2, 3, 4)
    if fmt == 4:
        segs = [(32, 126, 0, 0), (0x100, 0x105, 0, 1), (0xFFFF, 0xFFFF, 1, 0)]
        sc = len(segs)
        data = struct.pack(">HHHH", sc * 2, 2, 0, 0)
        data += b"".join(struct.pack(">H", s[1]) for s in segs) + b"\0\0"
        data += b"".join(struct.pack(">H", s[0]) for s in segs)
        data += b"".join(struct.pack(">h", s[2]) for s in segs)
        data += b"".join(struct.pack(">H", (sc - i) * 2 if s[3] else 0) for i, s in enumerate(segs))
        data += b"".join(struct.pack(">H", g % max(n, 1)) for g in range(6))
        return struct.pack(">HHH", 4, len(data) + 6, 0) + data
    if fmt == 6:
        return struct.pack(">HHHHH", 6, 0, 0, 65, 3) + struct.pack(">3H", 1, 2, 3)
    if fmt == 8:
        groups = [(0x41, 0x43, 1)] if rng.random() < 0.7 else [(0x41, 0x10000, 1)]
        return struct.pack(">HHII", 8, 0, 0, 0) + bytes(8192) + struct.pack(">I", len(groups)) + b"".join(struct.pack(">III", *g) for g in groups)
    if fmt == 10:
        return struct.pack(">HHIIII", 10, 0, 0, 0, rng.choice([0x20, 0x10FFFF, 0xD7FF]), rng.choice([2, 1, 5]))
    if fmt in (12, 13):
        groups = [(0x20, 0x7E, 1), (rng.choice([0x1F600, 0xD800, 0x110000, 0x100]), rng.choice([0x1F64F, 0, 0x50, 0xDFFF]), rng.choice([1, n, n + 1]))]
        return struct.pack(">HHIII", fmt, 0, 0, 0, len(groups)) + b"".join(struct.pack(">III", *g) for g in groups)
    if fmt == 14:
        return struct.pack(">HII", 14, 10, 0)
    return struct.pack(">HHH", fmt, 6, 0)


def cmap(n, formats):
    subs = [cmap_sub(f, n) for f in formats]
    offset = 4 + 8 * len(subs)
    data = struct.pack(">HH", 0, len(subs))
    body = b""
    for i, s in enumerate(subs):
        data += struct.pack(">HHI", 3, 1, offset + len(body))
        body += s
    return data + body


def kern():
    pairs = [(1, 2, -50), (3, 4, 20)]
    sub = struct.pack(">HHHHHHH", 0, 14 + 6 * len(pairs), rng.choice([1, 0x0101, 0x0201]), len(pairs), 6, 0, 0)
    sub += b"".join(struct.pack(">HHh", *p) for p in pairs)
    lead = rng.choice([b"", struct.pack(">HH", 1, 4)])
    return struct.pack(">HH", rng.choice([0, 0, 1]), 2) + lead + sub + sub


def gsub():
    tags = rng.choice([[b"DFLT", b"latn"], [b"latn", b"DFLT"], [b"latn"]])
    langs = rng.choice([[], [b"DEU ", b"TRK "], [b"TRK ", b"DEU "]])
    feats = rng.choice([[b"liga", b"smcp"], [b"smcp", b"liga"], [b"zz\xff ", b"aaaa"]])
    # script list
    script = struct.pack(">HH", 4 + 6 * len(langs), len(langs)) + b"".join(struct.pack(">4sH", l, 4 + 6 * len(langs)) for l in langs)
    langsys = struct.pack(">HHHH", 0, 0xFFFF, 1, 0)
    script += langsys
    slist = struct.pack(">H", len(tags)) + b"".join(struct.pack(">4sH", t, 2 + 6 * len(tags)) for t in tags) + script
    flist = struct.pack(">H", len(feats)) + b"".join(struct.pack(">4sH", t, 2 + 6 * len(feats)) for t in feats) + struct.pack(">HHH", 0, 1, 0)
    cov = rng.choice([struct.pack(">HHH", 1, 1, 5), struct.pack(">HHHHH", 2, 1, 5, 9, 0), struct.pack(">HH", 3, 0)])
    sub = rng.choice([struct.pack(">HHh", 1, 6, 1), struct.pack(">HHHH", 2, 8, 1, 7)]) + cov
    lookup = struct.pack(">HHHH", rng.choice([1, 1, 4]), 0, 1, 8) + sub
    llist = struct.pack(">HH", 1, 4) + lookup
    so = 10
    fo = so + len(slist)
    lo = fo + len(flist)
    return struct.pack(">HHHHH", 1, 0, so, fo, lo) + slist + flist + llist


def synthetic(n=8, **opts):
    nh = opts.get("nh", n)
    fmt = opts.get("locfmt", 0)
    tables = [(b"head", head(locfmt=fmt, created=opts.get("created", 3000000000))), (b"hhea", hhea(nh)),
              (b"maxp", maxp(n, opts.get("maxpv", 0x00010000))), (b"OS/2", os2(opts.get("os2", 96))),
              (b"hmtx", hmtx(nh, n)), (b"loca", loca(n, fmt)), (b"glyf", b""),
              (b"post", opts.get("post", post())), (b"name", opts.get("name", name())),
              (b"cmap", cmap(n, opts.get("cmaps", [4])))]
    for extra in opts.get("extra", []):
        tables.append(extra)
    for tag in opts.get("drop", []):
        tables = [t for t in tables if t[0] != tag]
    rng.shuffle(tables)
    return build(tables)


# Two real fonts whole.
fonts = sorted(f for f in os.listdir(src) if f.endswith(".ttf"))
small = sorted(fonts, key=lambda f: os.path.getsize(os.path.join(src, f)))[:2]
for f in small:
    emit(open(os.path.join(src, f), "rb").read(), "dejavu")
# Every font without outlines, and with fewer glyphs.
reduced = []
for f in fonts:
    tabs = dict(tables_of(open(os.path.join(src, f), "rb").read()))
    n = struct.unpack(">H", tabs[b"maxp"][4:6])[0]
    for keep in (n, 300):
        t = dict(tabs)
        nh = min(struct.unpack(">H", t[b"hhea"][34:36])[0], keep)
        t[b"maxp"] = t[b"maxp"][:4] + struct.pack(">H", keep) + t[b"maxp"][6:]
        t[b"hhea"] = t[b"hhea"][:34] + struct.pack(">H", nh)
        t[b"hmtx"] = t[b"hmtx"][:4 * nh] + bytes(2 * (keep - nh))
        fmt = struct.unpack(">h", t[b"head"][50:52])[0]
        t[b"loca"] = loca(keep, fmt, zero=True)
        t[b"glyf"] = b""
        if keep == 300:
            for tag in (b"GPOS", b"GDEF", b"kern", b"post"):
                t.pop(tag, None)
            t[b"post"] = post()
        data = build(sorted(t.items()))
        reduced.append(data)
        emit(data, "reduced")
for i in range(160):
    opts = {}
    r = rng.random()
    opts["cmaps"] = [4, rng.choice([0, 2, 4, 6, 14, 12])] if rng.random() < 0.6 else rng.sample([0, 2, 4, 6, 8, 10, 12, 13, 14, 4, 4, 7], rng.randrange(1, 4))
    if r < 0.2:
        opts["post"] = rng.choice([post(0x00010000), post(0x00020000, b""), post2([0, 1, 258, 259, 40000], [b"alpha", b"beta"]),
                                   post2([0, 300], [b"a"]), post(0x00028000, bytes([1, 0xFF, 3])), post(0x00040000, b"xx")])
    if rng.random() < 0.3:
        opts["name"] = name(bad_offset=True)
    if rng.random() < 0.2:
        opts["os2"] = rng.choice([68, 67, 78, 86, 90, 0])
    if rng.random() < 0.2:
        opts["locfmt"] = rng.choice([1, 2])
    if rng.random() < 0.1:
        opts["maxpv"] = 0x00005000
    if rng.random() < 0.2:
        opts["nh"] = rng.choice([1, 20, 0])
    extra = []
    for tag, maker in [(b"kern", kern), (b"GSUB", gsub), (b"vhea", lambda: hhea(4)), (b"vmtx", lambda: hmtx(4, 8, 2)),
                       (b"VORG", lambda: struct.pack(">IhHHh", 0x00010000, 800, 1, 3, 700)), (b"DSIG", lambda: b"\0\0\0\1"),
                       (b"CFF ", lambda: b"\1\0\4\2"), (b"zzzz", lambda: b"junk")]:
        if rng.random() < (0.05 if tag == b"CFF " else 0.35):
            extra.append((tag, maker()))
    opts["extra"] = extra
    if rng.random() < 0.1:
        opts["drop"] = [rng.choice([b"head", b"hhea", b"maxp", b"post", b"loca", b"glyf", b"name", b"hmtx", b"cmap"])]
    n = rng.choice([1, 8, 8, 40])
    emit(synthetic(n, **opts), "synth")
synth = []
for i in range(40):
    synth.append(synthetic(8, cmaps=[4], extra=[(b"kern", kern()), (b"GSUB", gsub())]))
for i in range(220):
    data = bytearray(rng.choice(synth))
    for _ in range(rng.choice([1, 1, 2, 4])):
        pos = rng.randrange(len(data))
        data[pos] = rng.choice([0, 0xFF, 1, rng.randrange(256), data[pos] ^ (1 << rng.randrange(8))])
    emit(data, "mut")
for i in range(40):
    data = rng.choice(synth)
    emit(data[: rng.randrange(1, len(data))], "cut")
for i in range(12):
    data = bytearray(rng.choice(reduced[1::2]))
    pos = rng.randrange(12, 12 + 16 * struct.unpack(">H", data[4:6])[0])
    data[pos] ^= 1 << rng.randrange(8)
    emit(data, "dir")
emit(build([(b"head", head()), (b"head", head(created=-1))]), "dup")
emit(b"\0\1\0\0\0\0", "tiny")
print(count)
