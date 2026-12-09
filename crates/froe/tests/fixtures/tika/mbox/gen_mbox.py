"""Writes the MboxParser corpus: mailboxes of many messages, the From_
line quirks, line-ending styles, continuation headers, HTML bodies (some
with a <meta charset>, which froe refuses: the embedded text parse it
triggers is the text-detection port's) and mutations. Usage:
python3 gen_mbox.py <out-dir>. Deterministic (random.Random(20261209))."""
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
        f.write("application/mbox")
    count += 1


HEADERS = [b"Subject: hello", b"From: Alice <alice@example.com>", b"To: bob@example.com",
           b"Cc: Carol <carol@example.com>", b"Bcc: x", b"Date: Mon, 1 Jan 2024 10:00:00 +0000",
           b"Date: garbage", b"Message-Id: <1@x>", b"In-Reply-To: <0@x>",
           b"Content-Type: text/plain; charset=utf-8", b"Content-Type: text/html",
           b"X-Mailer: test", b" continued", b"\tcontinued tab", b"NoColon", b"resourceName: r.txt",
           b"Subject: caf\xe9 \x81\x8d", b"Subject:"]
BODIES = [b"hello", b"", b">From the start", b"From the middle (no space after From? yes)",
          b"Fromage", b"<html><head><meta charset=\"utf-8\"></head><body>hi</body></html>",
          b"<META http-equiv=\"Content-Type\" content=\"text/html; charset=ISO-8859-1\">",
          b"<meta name=x>", b"charset=utf-8 but no tag", b"\x00\x01\x7f\x80\xff", b"line\twith\ttabs",
          b"<meta charset=utf8 charset=latin1>", b"<meta/charset='x-user-defined'>", b"<meta charset=windows-1252>",
          b"<meta charset=\"utf-16le\">", b"<!-- <meta charset=koi8-r> --> <meta charset=us-ascii>",
          b"<!-- unterminated <meta charset=l1>", b"<META  >charset=utf-8", b"<meta charset=cp1252>",
          b"<meta charset=nosuch charset=utf-8>", b"\xef\xbb\xbf<meta charset=utf-8>", b"na\xc3\xafve caf\xc3\xa9",
          b"<meta charset = ' UTF-8'>", b"<meta\tcontent=\"text/html;charset=iso-8859-15\">"]


def message():
    lines = [b"From " + rng.choice([b"a@b Mon Jan  1 00:00:00 2024", b"", b"MAILER-DAEMON", b"x"])]
    for _ in range(rng.randrange(0, 6)):
        lines.append(rng.choice(HEADERS))
    lines.append(b"")
    for _ in range(rng.randrange(0, 5)):
        lines.append(rng.choice(BODIES) if rng.random() < 0.9 else bytes(rng.randrange(256) for _ in range(20)))
    return lines


def mailbox(n, sep=None):
    sep = sep or rng.choice([b"\n", b"\r\n", b"\r", b"\n"])
    lines = []
    if rng.random() < 0.2:
        lines.append(rng.choice([b"preamble", b"", b"From:not a separator", b"FROM upper"]))
    for _ in range(n):
        lines += message()
    data = sep.join(lines)
    if rng.random() < 0.7:
        data += sep
    return data


for i in range(250):
    emit(mailbox(rng.randrange(1, 8)), "mbox")
for i in range(40):
    emit(mailbox(rng.randrange(10, 40)), "many")
for i in range(80):
    data = bytearray(mailbox(rng.randrange(1, 5)))
    for _ in range(rng.randrange(1, 4)):
        pos = rng.randrange(len(data))
        data[pos] = rng.choice([0x0A, 0x0D, 0x46, 0x20, 0x00, rng.randrange(256)])
    emit(data, "mut")
for i in range(40):
    data = mailbox(rng.randrange(1, 5))
    emit(data[: rng.randrange(1, len(data) + 1)], "cut")
emit(b"From x", "from-only")
emit(b"From x\n", "from-only-nl")
emit(b"From x\nFrom y\nFrom z", "froms")
emit(b"\n\n\n", "blank")
emit(b"From a\n" + b"<p>" * 3000 + b"<meta charset=utf-8>\n", "meta-late")
emit(b"From a\n" + b"x" * 8200 + b"\n<meta charset=utf-8>\n", "meta-past-8k")
emit(b"From a\nbody\r\n" * 3, "crlf")
for body in BODIES:
    emit(b"From a\nSubject: x\n\n" + body + b"\n", "body")
print(count)
