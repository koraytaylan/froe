"""Writes the IptcAnpaParser corpus: ANPA-1312 / IPTC 7901 wire messages in
the AP, Reuters, New York Times and Bloomberg shapes, fragments, and
mutations. Usage: python3 gen_anpa.py <out-dir>. Deterministic
(random.Random(20261209)). Vector 0000 names Reuters, so the parser's
format state, which survives from one parse to the next, is known for
every later vector (see README.md)."""
import os
import random
import sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
rng = random.Random(20261209)
count = 0
SYN, SOH, STX, ETX, EOT = b"\x16", b"\x01", b"\x02", b"\x03", b"\x04"


def emit(data, kind):
    global count
    name = "%04d-%s" % (count, kind)
    with open(os.path.join(out, name + ".bin"), "wb") as f:
        f.write(bytes(data))
    with open(os.path.join(out, name + ".type"), "w") as f:
        f.write("text/vnd.iptc.anpa")
    count += 1


WORDS = [b"the", b"president", b"said", b"on", b"Monday", b"market", b"shares", b"rose",
         b"``quoted''", b"\x91single\x92", b"\x93double\x94", b"caf\xe9", b"na\xefve", b"=",
         b"<", b"^", b"by", b"By", b"eds", b"Eds:", b"(note)", b"c.2011", b"\t", b"  ",
         b"123", b"4-5", b"\x7f", b"\x85", b"\xa0", b"\x00", b"\x1f", b"\x13\x11", b"\r\n", b"\n"]


def words(n, extra=()):
    pool = WORDS + list(extra)
    return b" ".join(rng.choice(pool) for _ in range(n))


def header():
    choices = [
        b"a0123 r BC-Markets-Close 01-02 0456",
        b"a0123\x1fr bx\x13\x11BC-Markets  01-02 0456",
        b"svc\x1fcat\x13\x11SUBJ  12-31  2359",
        b"\x1f\x13\x11",
        b"",
        b"x\x1fy\x13",
        words(rng.randrange(0, 6)),
    ]
    return rng.choice(choices)


def body(fmt):
    heading = words(rng.randrange(0, 4))
    title = words(rng.randrange(0, 6))
    lines = []
    if fmt == "ap":
        lines.append(b"^" + heading + b"<\r\n")
        lines.append(b"^" + title + b"<\r\n")
        if rng.random() < 0.7:
            lines.append(b"^By " + words(2) + b"=\r\n")
        if rng.random() < 0.5:
            lines.append(b"^Eds: " + words(3) + b"<\r\n")
        if rng.random() < 0.3:
            lines.append(b"^" + words(2) + b"<\r\n")
    elif fmt == "rtr":
        lines.append(heading + b"\r\n")
        lines.append(title + b"\r\n")
        if rng.random() < 0.5:
            lines.append(b" By " + words(2) + b"\r\n")
    elif fmt == "blm":
        lines.append(b"^" + heading + b"<\r\n")
        lines.append(b"\t" + title + b"\r\n")
        lines.append(b"^c.2011 Bloomberg News<\r\n")
        if rng.random() < 0.5:
            lines.append(b"\t(" + words(2) + b")\r\n")
        lines.append(b"^   By " + words(2) + b"=\r\n")
    else:
        lines.append(b"^" + heading + b"<\r\n")
        lines.append(b"^" + title + b"<\r\n")
    lines.append(b"   " + words(rng.randrange(0, 40)) + b"\r\n")
    if rng.random() < 0.3:
        lines.append(b"^" + words(3) + b"<\r\n")
        lines.append(words(10) + b"\r\n")
    return b"".join(lines)


def footer(fmt):
    choices = [b"AP-WF-01-02-11 1234GMT<", b"01-02-11 1234GMT<", b"12:34 01-02-11\r\n",
               b"Reuters 12:34 01-02-11", b"NYT-01-02-11 1234EST", b"", b"x", b"ab",
               b"abc", b"\x00\x01", words(3), b"Bloomberg News 13-45-99 9999XYZ<\r\n"]
    return rng.choice(choices)


KEYWORDS = {"ap": b"AP-WF", "rtr": b"Reuters", "nyt": b"New York Times", "blm": b"Bloomberg News"}


def message(fmt, keyword=True):
    head = header()
    if keyword:
        head = head + b" " + KEYWORDS[fmt]
    parts = [rng.choice([b"", b"\x16", b"\x16\x16", b"junk\x16\x16"]), SOH, head, STX, body(fmt),
             ETX, footer(fmt), rng.choice([EOT, b"", EOT + b"\r\n"])]
    return b"".join(parts)


emit(message("rtr"), "rtr")
fmts = ["ap", "rtr", "nyt", "blm"]
for i in range(160):
    fmt = fmts[i % 4]
    emit(message(fmt), fmt)
for i in range(60):
    fmt = fmts[i % 4]
    emit(message(fmt, keyword=False) + b" " + KEYWORDS[fmts[(i + 1) % 4]], fmt + "-other")
for i in range(80):
    fmt = fmts[i % 4]
    data = bytearray(message(fmt))
    for _ in range(rng.randrange(1, 6)):
        pos = rng.randrange(len(data))
        data[pos] = rng.choice([0x01, 0x02, 0x03, 0x04, 0x16, 0x5E, 0x3C, 0x0D, 0x0A, 0x20, 0x09,
                                0x1F, 0x13, 0x11, 0x00, rng.randrange(256)])
    emit(bytes(data) + b" " + KEYWORDS[fmt], fmt + "-mut")
for i in range(40):
    fmt = fmts[i % 4]
    data = message(fmt)
    emit(data[: rng.randrange(1, len(data) + 1)] + b"\x00 " + KEYWORDS[fmt], fmt + "-cut")
for i in range(40):
    fmt = fmts[i % 4]
    emit(message(fmt, keyword=False), fmt + "-nokw")
for i in range(30):
    emit(bytes(rng.randrange(256) for _ in range(rng.randrange(1, 200))), "random")
# a long body and a message past the 8K section limits
emit(SOH + b"hdr Reuters" + STX + b"^h<\r\n^t<\r\n" + words(3000) + ETX + b"x" + EOT, "long")
emit(b"\x16" * 9000 + SOH + b"Reuters" + STX + b"^h<\r\n" + ETX, "late-soh")
emit(SOH + b"x" * 9000 + STX + b"^AP-WF<\r\nbody" + ETX, "long-header")
# Binaries of 16512 bytes or more: Oak's segment store keeps them as block
# lists, whose stream answers available() with 0, so every section is empty.
for i in range(16):
    fmt = fmts[i % 4]
    data = message(fmt)
    pad = rng.choice([b" ", b"\x00", b"x", words(1)])
    size = rng.choice([16511, 16512, 16513, 20000, 70000])
    if rng.random() < 0.5:
        data = data + pad * ((size - len(data)) // len(pad) + 1)
    else:
        data = SOH + b"hdr " + KEYWORDS[fmt] + STX + b"^h<\r\n" + words(4000) + ETX + footer(fmt) + EOT
    emit(data[:max(size, 16511)] if i % 3 else data, fmt + "-big")
print(count)
