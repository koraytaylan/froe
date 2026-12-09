"""Writes the AdobeFontMetricParser corpus: the 14 standard AFM files the
image's pdfbox 2.0.35 jar ships, synthetic AFM files exercising every
keyword fontbox's AFMParser knows, and mutations. Usage:
python3 gen_afm.py <pdfbox-2.0.35.jar> <out-dir>. Deterministic
(random.Random(20261209))."""
import os
import random
import sys
import zipfile

jar, out = sys.argv[1], sys.argv[2]
os.makedirs(out, exist_ok=True)
rng = random.Random(20261209)
count = 0


def emit(data, kind):
    global count
    name = "%04d-%s" % (count, kind)
    with open(os.path.join(out, name + ".bin"), "wb") as f:
        f.write(bytes(data))
    with open(os.path.join(out, name + ".type"), "w") as f:
        f.write("application/x-font-adobe-metric")
    count += 1


real = []
with zipfile.ZipFile(jar) as z:
    for entry in sorted(z.namelist()):
        if entry.startswith("org/apache/pdfbox/resources/afm/") and entry.endswith(".afm"):
            real.append(z.read(entry))
for data in real:
    emit(data, "std")

NUMS = [b"0", b"250", b"-12", b"1.5", b"+3", b"1e3", b"1E-2", b".5", b"5.", b"0x1p3", b"0x1.8P-1f",
        b"NaN", b"-Infinity", b"1f", b"2d", b"1e", b"abc", b"--1", b"1.2.3", b"\x0b7", b"2147483647",
        b"2147483648", b"-2147483648", b"99999999999", b"0.000001", b"3.4028236e38", b"1e-46"]
TEXT = [b"Probe", b"Probe Font", b"Times Roman", b"caf\xe9 \x85 \x9f", b"\x00\x7f", b"a\tb", b"x;y",
        b"Copyright (c) 1985 Adobe", b"Creation Date: Thu May  1 12:43:36 1997", b"Creation\tDate:x",
        b"Creation Date:", b"Creation Date: ", b"xCreation Date:yz", b"no colon Creation Date here",
        b"\xff\xfe"]


def num():
    return rng.choice(NUMS) if rng.random() < 0.06 else str(rng.choice([0, 250, 500, 600, 722, -100, 1000])).encode()


SAFE = [b"Probe", b"Probe Font", b"Times Roman", b"caf\xe9 \x85 \x9f", b"a\tb", b"x;y",
        b"Copyright (c) 1985 Adobe", b"Creation Date: Thu May  1 12:43:36 1997", b"Bold", b"001.007"]


def text():
    return rng.choice(TEXT) if rng.random() < 0.15 else rng.choice(SAFE)


def charmetric():
    parts = []
    for cmd in rng.sample(["C", "WX", "N", "B", "L", "CH", "W0X", "W1X", "WY", "W0Y", "W1Y", "W", "W0", "W1", "VV"],
                          rng.randrange(1, 5)):
        if cmd == "C":
            parts.append(b"C " + rng.choice([b"32", b"-1", b"65", b"x"]) + b" ;")
        elif cmd == "CH":
            parts.append(b"CH " + rng.choice([b"20", b"FF", b"7f", b"<20>" if rng.random() < 0.2 else b"41"]) + b" ;")
        elif cmd == "N":
            parts.append(b"N " + rng.choice([b"space", b"A", b"a"]) + b" ;")
        elif cmd == "B":
            parts.append(b"B " + b" ".join(num() for _ in range(4)) + b" ;")
        elif cmd == "L":
            parts.append(b"L i fi ;")
        elif cmd in ("W", "W0", "W1", "VV"):
            parts.append(cmd.encode() + b" " + num() + b" " + num() + b" ;")
        else:
            parts.append(cmd.encode() + b" " + num() + b" ;")
    line = b" ".join(parts)
    if rng.random() < 0.02:
        line = line.replace(b" ;", b"", 1)
    return line


def afm():
    lines = [b"StartFontMetrics " + rng.choice([b"4.1", b"2.0", b"3", b"x"] if rng.random() < 0.1 else [b"4.1"])]
    keys = [b"FontName", b"FullName", b"FamilyName", b"Weight", b"Version", b"Notice", b"EncodingScheme",
            b"CharacterSet", b"Comment", b"Comment", b"Comment"]
    for _ in range(rng.randrange(0, 12)):
        r = rng.random()
        if r < 0.55:
            lines.append(rng.choice(keys) + b" " + text())
        elif r < 0.75:
            k = rng.choice([b"CapHeight", b"XHeight", b"Ascender", b"Descender", b"StdHW", b"StdVW",
                            b"UnderlinePosition", b"UnderlineThickness", b"ItalicAngle"])
            lines.append(k + b" " + num())
        elif r < 0.82:
            k = rng.choice([b"FontBBox", b"VVector", b"CharWidth"])
            n = 4 if k == b"FontBBox" else 2
            lines.append(k + b" " + b" ".join(num() for _ in range(n)))
        elif r < 0.88:
            k = rng.choice([b"MappingScheme", b"EscChar", b"Characters"])
            lines.append(k + b" " + rng.choice([b"1", b"-5", b"x", b"2147483648"]))
        elif r < 0.92:
            k = rng.choice([b"IsBaseFont", b"IsFixedV", b"IsFixedPitch"])
            lines.append(k + b" " + rng.choice([b"true", b"false", b"TRUE", b"yes"]))
        elif r < 0.97:
            lines.append(b"Comment " + text())
        else:
            lines.append(rng.choice([b"Comment", b"FullName", b"Unknown"]))
    n = rng.randrange(0, 6)
    if rng.random() < 0.85:
        lines.append(b"StartCharMetrics " + str(n + (1 if rng.random() < 0.05 else 0)).encode())
        lines += [charmetric() for _ in range(n)]
        lines.append(b"EndCharMetrics")
    if rng.random() < 0.15:
        lines.append(b"StartKernData")
        kind = rng.choice([b"StartKernPairs", b"StartKernPairs0", b"StartKernPairs1", b"StartTrackKern"])
        if kind == b"StartTrackKern":
            lines += [b"StartTrackKern 1", b"TrackKern -1 7 0 15 -0.5", b"EndTrackKern"]
        else:
            lines.append(kind + b" 3")
            lines += [b"KPX A V -80", b"KP A V 1 2", rng.choice([b"KPH <41> <56> -5 0", b"KPY A V 3", b"KPH <4> <56> 1 1",
                                                                 b"KPH 41 56 1 1", b"KPH <zz> <56> 1 1"])]
            lines.append(b"EndKernPairs")
        lines.append(b"EndKernData")
    if rng.random() < 0.1:
        lines += [b"StartComposites 1", rng.choice([b"CC Aacute 2 ; PCC A 0 0 ; PCC acute 194 214 ;",
                                                    b"CC Aacute 1 ; PCC A x 0 ;", b"CC Aacute", b"XX a 0"]),
                  b"EndComposites"]
    if rng.random() < 0.97:
        lines.append(b"EndFontMetrics")
    sep = rng.choice([b"\n", b"\r\n", b"\r", b"\n\n \t"])
    return sep.join(lines) + rng.choice([sep, b""])


for i in range(330):
    emit(afm(), "synth")
for i in range(120):
    data = bytearray(afm())
    for _ in range(rng.randrange(1, 4)):
        if not data:
            break
        r = rng.random()
        pos = rng.randrange(len(data))
        if r < 0.4:
            data[pos] = rng.choice([0x20, 0x0A, 0x0D, 0x09, 0x3B, 0x00, rng.randrange(256)])
        elif r < 0.7:
            del data[pos]
        else:
            data[pos:pos] = bytes([rng.randrange(256)])
    emit(data, "mut")
for i, data in enumerate(real):
    cut = data[: rng.randrange(200, 3000)]
    emit(cut, "cut")
    emit(cut + b"\nEndCharMetrics\nEndFontMetrics\n", "cut-closed")
emit(b"StartFontMetrics", "bare")
emit(b"StartFontMetrics 4.1\nEndFontMetrics", "minimal")
emit(b"  \r\n\tStartFontMetrics\n4.1\nComment\nEndFontMetrics\n", "comment-nl")
emit(b"StartFontMetrics 4.1\nStartCharMetrics -1\nEndCharMetrics\nEndFontMetrics\n", "negative-count")
emit(b"StartFontMetrics 4.1\nStartCharMetrics 2147483647\nEndFontMetrics\n", "huge-count")
emit(b"StartFontMetrics 4.1\nComment Creation Date: x\nComment Creation Date: y\nEndFontMetrics\n", "two-dates")
emit(b"StartFontMetrics 4.1\nComment a Creation Date:\nEndFontMetrics\n", "date-colon-last")
emit(b"StartFontMetrics 4.1\nComment Creation\x0bDate: z\nComment \x85Creation Date: q\nEndFontMetrics\n", "date-vt")
print(count)
