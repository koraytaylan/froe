"""Writes the MSOwnerFileParser corpus: Word/Excel owner (~$) files and
mutations. Usage: python3 gen_msowner.py <out-dir>. Deterministic
(random.Random(20261209))."""
import os
import random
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
        f.write("application/x-ms-owner")
    count += 1


def owner(ascii_name, unicode_name=None, pad=b" ", tail=b"", ulen=None, alen=None):
    if unicode_name is None:
        unicode_name = ascii_name.decode("latin-1")
    a = bytes(ascii_name)
    chunk = bytes([len(a) if alen is None else alen & 0xFF]) + a
    chunk = chunk[:54] + pad * max(0, 54 - len(chunk))
    u = unicode_name.encode("utf-16-le", "surrogatepass")
    n = len(u) // 2 if ulen is None else ulen
    return chunk + bytes([n & 0xFF, 0]) + u + tail


names = [b"", b"a", b"John Smith", b"Koray", b"x" * 53, b"Administrator",
         b"user@example.com", b"\x00\x01\x02", b"caf\xe9", b"\x7f\x80\xff abc"]
for n in names:
    emit(owner(n), "plain")
    emit(owner(n, tail=bytes(rng.randrange(256) for _ in range(rng.randrange(0, 200)))), "tail")
    emit(owner(n, pad=b"\x00"), "nulpad")
for text in ["Jörg", "张三", "\U0001f600x", "\ud800a", "a\udc00", "\ud800", "￾￿", "\u0085 "]:
    raw = text.encode("utf-16-le", "surrogatepass")
    emit(owner(b"y" * (len(raw) // 2), text), "unicode")
# length mismatches, truncations, invalid lengths
for alen in [0, 1, 5, 53, 54, 55, 100, 127, 128, 200, 255]:
    emit(owner(b"abc", alen=alen), "alen%d" % alen)
for k in range(60):
    base = owner(bytes(rng.randrange(32, 127) for _ in range(rng.randrange(0, 54))))
    cut = rng.randrange(1, len(base) + 1)
    emit(base[:cut], "cut")
for k in range(80):
    base = bytearray(owner(bytes(rng.randrange(256) for _ in range(rng.randrange(0, 54)))))
    for _ in range(rng.randrange(1, 4)):
        base[rng.randrange(len(base))] = rng.randrange(256)
    emit(base, "mut")
for k in range(80):
    emit(bytes(rng.randrange(256) for _ in range(rng.randrange(1, 300))), "random")
for k in range(40):
    n = rng.randrange(0, 54)
    nm = bytes(rng.randrange(32, 127) for _ in range(n))
    emit(owner(nm, ulen=n, tail=b"")[:56 + 2 * n - rng.randrange(0, 2 * n + 1)], "short-unicode")
print(count)
