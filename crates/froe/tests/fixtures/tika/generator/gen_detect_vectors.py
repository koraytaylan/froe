"""Byte prefixes for the default-detection vectors (tests/fixtures/tika/detect).

usage: python3 gen_detect_vectors.py <magic.txt> <out-dir>

Writes <out-dir>/NNNNN.bin: for every magic in the table (GenDetectTables'
output) data built to satisfy it, plus truncated and mutated copies, then
random binary, text in several encodings, XML with every root the table
knows (well-formed, malformed, with prologs), HTML and other edge cases.
Deterministic (seeded). The image's DefaultDetector answers each file
through detect.jsp; pack_detect_vectors.py stores both in the fixtures.
"""

import os
import random
import sys

RANDOM = random.Random(20261209)

SPACES = b" \t\r\n\x0b\x0c"


def parse_clause(tokens, index):
    """One clause in prefix form, from tokens[index]: (clause, next index)."""
    kind = tokens[index]
    if kind in ("and", "or"):
        count = int(tokens[index + 1])
        index += 2
        children = []
        for _ in range(count):
            child, index = parse_clause(tokens, index)
            children.append(child)
        return (kind, children), index
    if kind == "min":
        minimum, count = int(tokens[index + 1]), int(tokens[index + 2])
        index += 3
        children = []
        for _ in range(count):
            child, index = parse_clause(tokens, index)
            children.append(child)
        return ("min", minimum, children), index
    begin, end, flags, pattern, mask = tokens[index + 1:index + 6]
    pattern = b"" if pattern == "~" else bytes.fromhex(pattern)
    mask = None if mask == "-" else bytes.fromhex(mask)
    return ("m", int(begin), int(end), flags, pattern, mask), index + 6


def regex_sample(source):
    """Bytes matching (most of the time) one of the table's regexes."""
    if source.startswith("(?s)^[\\x02"):
        head = bytes([RANDOM.choice([0x02, 0x03, 0x30, 0x83, 0x8B, 0xF5]),
                      RANDOM.randrange(256), RANDOM.randrange(1, 13), RANDOM.randrange(1, 32)])
        body = bytes(RANDOM.randrange(256) for _ in range(28))
        name = bytes(RANDOM.randrange(1, 256) for _ in range(RANDOM.randrange(0, 12)))
        tail = b"\x00" * (11 - min(len(name), 11)) + name[:11]
        return head + body + tail[-11:] + RANDOM.choice([b"A", b"@", b"Z", b"+", b"a"])
    if source.startswith(".*["):
        filler = bytes(RANDOM.choice(b"abcdz\n\r\x85") for _ in range(RANDOM.randrange(0, 30)))
        return filler + RANDOM.choice([b"T", b".", b"\x00", b"q"])
    if source.startswith("(?s)^([\\x05"):
        first = RANDOM.randrange(5, 16)
        return (bytes([first]) + bytes(RANDOM.choice(b"\x00 aZ~\x7f") for _ in range(10))
                + bytes(RANDOM.randrange(256) for _ in range(43))
                + bytes([RANDOM.choice([first, first + 1]), RANDOM.choice([0, 0, 1])]))
    if source.startswith("(?s)^\\x0D"):
        return (b"\x0d" + bytes(RANDOM.randrange(256) for _ in range(51))
                + RANDOM.choice([b"\x0c\x00\x0d\x00\x0e", b"\x0c\x00\x0d\x00\x0f"]))
    if source.startswith("(?s)^\\x44"):
        return b"DC" + bytes([RANDOM.randrange(256), RANDOM.choice([1, 1, 2])])
    if "graph" in source:
        return graphviz()
    if source.startswith("(X|"):
        return RANDOM.choice([b"X-", b"DKIM-", b"ARC-", b"ARC", b"x-", b"DKIM"]) + b"Header: v\r\n"
    if source.startswith("JAVA"):
        version = bytes(RANDOM.choice(b"0123456789a") for _ in range(3))
        return (b"JAVA PROFILE " + version[:1] + b"." + version[1:2] + b"." + version[2:]
                + RANDOM.choice([b"\x00", b",", b"", b" "]))
    if source.startswith("function"):
        return b"function " + RANDOM.choice([b"a", b"Z", b"_", b"1", b"foo_bar1"]) + b"(x)\n"
    raise ValueError(source)


def spaces(limit=4):
    return bytes(RANDOM.choice(SPACES) for _ in range(RANDOM.randrange(0, limit)))


def graphviz():
    """Graphviz-like text, sometimes with comments and near misses."""
    head = b""
    form = RANDOM.randrange(4)
    if form == 1:
        for _ in range(RANDOM.randrange(1, 13)):
            head += spaces() + b"// comment " + bytes(RANDOM.choice(b"ab/*\r") for _ in range(5)) + b"\n"
    elif form == 2:
        inner = bytes(RANDOM.choice(b"ab \n*/") for _ in range(RANDOM.choice([0, 5, 1020, 1030])))
        head = spaces() + b"/*" + inner + b"*/"
    keyword = RANDOM.choice([b"graph", b"digraph", b"strict graph", b"strict\tdigraph",
                             b"strictgraph", b"graphs", b"Graph", b"di graph"])
    return head + spaces() + keyword + RANDOM.choice([b" {", b"{", b"_x", b"", b"\xe9"]) + b" a -> b }\n"


def place(buffer, offset, data):
    if len(buffer) < offset + len(data):
        buffer.extend(b"\x00" * (offset + len(data) - len(buffer)))
    buffer[offset:offset + len(data)] = data


def satisfy(clause, buffer):
    """Writes bytes into buffer that make clause true (when they do not clash)."""
    kind = clause[0]
    if kind == "and":
        for child in clause[1]:
            satisfy(child, buffer)
    elif kind == "or":
        satisfy(RANDOM.choice(clause[1]), buffer)
    elif kind == "min":
        for child in RANDOM.sample(clause[2], clause[1]):
            satisfy(child, buffer)
    else:
        _, begin, end, flags, pattern, mask = clause
        offset = RANDOM.randint(begin, end) if RANDOM.random() < 0.7 else RANDOM.choice([begin, end])
        if "r" in flags:
            place(buffer, offset, regex_sample(pattern.decode("utf-8")))
            return
        data = bytearray(pattern)
        if mask is not None:
            for index, bits in enumerate(mask):
                data[index] = (data[index] & bits) | (RANDOM.randrange(256) & ~bits & 0xFF)
        if "i" in flags:
            data = bytearray(byte - 32 if 97 <= byte <= 122 and RANDOM.random() < 0.5 else byte
                             for byte in data)
        place(buffer, offset, bytes(data))


def filler(length):
    choice = RANDOM.randrange(3)
    if choice == 0:
        return bytearray(RANDOM.randrange(256) for _ in range(length))
    if choice == 1:
        return bytearray(RANDOM.choice(b"abc def\n\t") for _ in range(length))
    return bytearray(length)


def magic_vectors(lines, out):
    for line in lines:
        fields = line.rstrip("\n").split("\t")
        clause, _ = parse_clause(fields[3].split(" "), 0)
        for variant in range(3):
            buffer = filler(RANDOM.choice([0, 0, 4, 16, 64]))
            satisfy(clause, buffer)
            buffer.extend(filler(RANDOM.choice([0, 0, 3, 40])))
            if variant == 1 and len(buffer) > 1:
                del buffer[RANDOM.randrange(1, len(buffer)):]
            elif variant == 2 and buffer:
                buffer[RANDOM.randrange(len(buffer))] ^= 1 << RANDOM.randrange(8)
            out.append(bytes(buffer))


def text_vectors(out):
    words = ["alpha", "beta", "ğüşiöç", "日本語", "Ωμέγα", "été", "tab\there", "x"]
    for index in range(400):
        text = " ".join(RANDOM.choice(words) for _ in range(RANDOM.randrange(1, 60)))
        encoding = RANDOM.choice(["utf-8", "latin-1", "utf-16-le", "utf-16-be", "utf-16", "cp1254"])
        data = text.encode(encoding, errors="replace")
        if index % 5 == 0:
            data += bytes(RANDOM.randrange(32) for _ in range(RANDOM.randrange(1, 4)))
        if index % 7 == 0:
            data = RANDOM.choice([b"\xef\xbb\xbf", b"\xff\xfe", b"\xfe\xff"]) + data
        out.append(data)
    for _ in range(300):
        length = RANDOM.choice([1, 2, 3, 7, 16, 100, 600])
        out.append(bytes(RANDOM.randrange(256) for _ in range(length)))
        out.append(bytes(RANDOM.choice(b"\x00\x01\x1b\n\r\t\x0c abc\x80\xc3\xa9\xff")
                         for _ in range(length)))


def xml_vectors(lines, out):
    roots = []
    for line in lines:
        _, _, namespace, local = line.rstrip("\n").split("\t")
        roots.append(("" if namespace == "-" else namespace, "" if local == "-" else local))
    roots += [("", "html"), ("http://www.w3.org/1999/xhtml", "html"), ("", "root"), ("urn:x", "a")]
    for namespace, local in roots * 3:
        local = local or "e"
        prefix = RANDOM.choice(["", "p:"])
        declaration = ""
        if namespace:
            declaration = ' xmlns%s="%s"' % (":" + prefix[:-1] if prefix else "", namespace)
        elif prefix:
            prefix = ""
        prolog = RANDOM.choice(["", '<?xml version="1.0"?>', '<?xml version="1.0" encoding="UTF-8"?>\n',
                                "<!-- c -->", "<!DOCTYPE %s>" % local, '<?xml version="1.0"?><!-- x -->\n',
                                '<?xml version="1.0" encoding="ISO-8859-1"?>', "  "])
        body = RANDOM.choice(["text", "<x/>", "", "&amp;", "&undefined;", "é"])
        document = "%s<%s%s%s>%s</%s%s>" % (prolog, prefix, local, declaration, body, prefix, local)
        data = document.encode("utf-8")
        mutation = RANDOM.randrange(6)
        if mutation == 1:
            data = data[:RANDOM.randrange(1, len(data))]
        elif mutation == 2:
            data = data.replace(b">", b"", 1)
        elif mutation == 3:
            data = data.replace(b"\xc3\xa9", b"\xe9")
        elif mutation == 4:
            data = document.encode("utf-16")
        out.append(data)
    for data in [b"<html><body>x</body></html>", b"<!DOCTYPE html><html>", b"<HTML><p>a<p>b",
                 b"<?xml version='1.0'?><html xmlns='http://www.w3.org/1999/xhtml'/>",
                 b"<?xml version='1.0'?><a><b></a>", b"<?xml version='1.0'?>",
                 b"<?xml version=\"1.0\"?>\n<!DOCTYPE x [<!ENTITY e 'v'>]><svg/>",
                 b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\xff\xfe<a/>",
                 b"<?xml version=\"1.0\"?>" + b"\xc3" * 3 + b"<a/>",
                 b"<?xml version=\"1.0\"?>" + b" " * 40000 + b"<a/>" + b"\xe9" * 30000]:
        out.append(data)


def main():
    table, directory = sys.argv[1], sys.argv[2]
    os.makedirs(directory, exist_ok=True)
    lines = open(table, encoding="utf-8").readlines()
    out = [b""]
    magic_vectors([line for line in lines if line.startswith("m\t")], out)
    text_vectors(out)
    xml_vectors([line for line in lines if line.startswith("x\t")], out)
    for index, data in enumerate(out):
        with open(os.path.join(directory, "%05d.bin" % index), "wb") as handle:
            handle.write(data)
    print(len(out))


main()
