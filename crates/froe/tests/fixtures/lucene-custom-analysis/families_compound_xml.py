"""The hyphenation grammar reader's XML 1.1 and encodings: what the image's JAXP (Xerces) does with a
grammar's version, its line ends, names and control characters, and with every encoding name it meets —
an input source's `encoding`, a declaration's, a byte order mark — down to the reads its errors surface in.

The single-byte charsets are taken from the JVM's tables (charsets.txt and single-byte-charsets.bin,
which JdkCharsets.java writes to gen-xml/out), so each grammar is written in the charset it names."""
import os
import random

from make_cases import Case, analyzer

HERE = os.path.dirname(os.path.abspath(__file__))
DATA_CANDIDATES = [os.path.join(HERE, "..", "..", "..", "src", "index", "lucene", "analysis", "custom", "data", "jdk"),
                   os.path.join(HERE, "..", "gen-xml", "out")]


def jdk_data():
    for directory in DATA_CANDIDATES:
        if os.path.exists(os.path.join(directory, "charsets.txt")):
            return directory
    raise SystemExit("data/jdk not found")


def load_charsets():
    directory = jdk_data()
    tables = open(os.path.join(directory, "single-byte-charsets.bin"), "rb").read()
    charsets = []
    for line in open(os.path.join(directory, "charsets.txt"), encoding="utf-8"):
        if line.startswith("#"):
            continue
        name, aliases, kind = line.rstrip("\n").split("\t")
        table = None
        if kind.startswith("single:"):
            index = int(kind[7:])
            raw = tables[index * 512:(index + 1) * 512]
            table = [raw[2 * b] | (raw[2 * b + 1] << 8) for b in range(256)]
        charsets.append((name, [a for a in aliases.split(",") if a], kind, table))
    encoding_map = {}
    for line in open(os.path.join(directory, "xerces-encoding-map.txt"), encoding="utf-8"):
        if not line.startswith("#"):
            iana, java = line.rstrip("\n").split("\t")
            encoding_map[iana] = java
    return charsets, encoding_map


def body(classes, patterns, exceptions=None):
    out = ["<hyphenation-info>\n<hyphen-min before=\"1\" after=\"1\"/>\n<classes>%s</classes>\n" % classes]
    if exceptions is not None:
        out.append("<exceptions>%s</exceptions>\n" % exceptions)
    out.append("<patterns>%s</patterns>\n</hyphenation-info>\n" % patterns)
    return "".join(out)


SMALL = {"minWordSize": "1", "minSubwordSize": "1"}
BASIC = body("a b c d", "a1b c1d")
BASIC_INPUTS = ["abcd abab cdcd"]


def case(ident, grammar, props=None, inputs=None):
    p = dict(SMALL)
    p.update(props or {})
    p["hyphenator"] = "hyph.xml"
    return analyzer(ident, "whitespace", filters=[("HyphenationCompoundWord", p, {"hyph.xml": grammar})],
                    inputs=inputs or BASIC_INPUTS)


def is_letterlike(unit):
    if unit in (0xFFFD,) or unit < 0xA0 or 0xD800 <= unit <= 0xDFFF:
        return False
    return chr(unit).isalpha()


def single_byte_cases(charsets, encoding_map):
    """Each single-byte charset: declared by name and alias, named by the input source, the grammar written in
    it; the letters its high bytes decode to used as classes and patterns."""
    cases = []
    rng = random.Random(7501)
    iana_by_java = {}
    for iana, java in encoding_map.items():
        iana_by_java.setdefault(java.lower(), []).append(iana)
    for name, aliases, kind, table in charsets:
        if table is None:
            continue
        inverse = {}
        for byte, unit in enumerate(table):
            inverse.setdefault(unit, byte)
        if not all(ord(ch) in inverse for ch in "<?xml version=\"1.0\" encoding=-_abcdefghijklmnopqrstuvwxyz/>\n"):
            ascii_markup = False
        else:
            ascii_markup = True
        letters = [b for b in range(256) if is_letterlike(table[b])][:12]
        high = "".join(chr(table[b]) for b in letters)
        if len(high) >= 4:
            classes = "a b c d " + " ".join(high)
            patterns = "a1b c1d %s1%s %s1%s" % (high[0], high[1], high[2], high[3])
            inputs = ["abcd %s %s%s%s%s" % (high, high[0], high[1], high[2], high[3])]
        else:
            classes, patterns, inputs = "a b c d", "a1b c1d", BASIC_INPUTS
        grammar_text = body(classes, patterns)
        ident = "sb-" + name.lower()

        def encode(text):
            return bytes(inverse[ord(ch)] for ch in text)

        if not ascii_markup:
            # The declaration read as UTF-8, the rest in the charset.
            try:
                rest = encode(grammar_text)
            except KeyError:
                rest = None
            if rest is not None:
                for label in {label.lower(): label for label in [name] + aliases[:1]}.values():
                    cases.append(case("%s-decl-%s" % (ident, label.lower()), ('<?xml version="1.0" encoding="%s"?>' % label).encode() + rest,
                                      inputs=inputs))
                cases.append(case("%s-param" % ident, rest, {"encoding": name}, inputs))
            continue
        try:
            for label in {label.lower(): label for label in [name] + aliases[:2]}.values():
                text = '<?xml version="1.0" encoding="%s"?>\n' % label + grammar_text
                cases.append(case("%s-decl-%s" % (ident, label.lower()), encode(text), inputs=inputs))
            param = rng.choice([name] + aliases).lower()
            cases.append(case("%s-param-%s" % (ident, param), encode(grammar_text), {"encoding": param}, inputs))
            for iana in sorted(iana_by_java.get(name.lower(), []) + [a for alias in aliases for a in iana_by_java.get(alias.lower(), [])])[:2]:
                cases.append(case("%s-iana-%s" % (ident, iana.lower()), encode('<?xml version="1.0" encoding="%s"?>' % iana.lower() + grammar_text),
                                  inputs=inputs))
        except KeyError:
            pass
    return cases


def encoding_map_cases(encoding_map, charsets):
    """Every EncodingMap name, declared and named by the input source, over an ASCII grammar."""
    cases = []
    known = {n.lower() for name, aliases, _, _ in charsets for n in [name] + aliases}
    for iana, java in sorted(encoding_map.items()):
        ident = "map-" + iana.lower()
        text = '<?xml version="1.0" encoding="%s"?>' % iana + BASIC
        c = case(ident + "-decl", text.encode())
        if java.lower() in known and multibyte(java, charsets):
            c.unsupported()
        cases.append(c)
        c = case(ident + "-param", BASIC.encode(), {"encoding": iana.lower()})
        if java.lower() in known and multibyte(java, charsets):
            c.unsupported()
        cases.append(c)
    return cases


def multibyte(java, charsets):
    for name, aliases, kind, _ in charsets:
        if java.lower() in [n.lower() for n in [name] + aliases]:
            return kind == "multibyte"
    return False


def unicode_cases():
    cases = []
    grammar_text = body("a b c d é 中 \U0001F600", "a1b c1d é1中")
    inputs = ["abcd é中é中 \U0001F600x"]
    encodings = {
        "UTF-8": lambda t: t.encode("utf-8"),
        "UTF-16": lambda t: t.encode("utf-16-be"),
        "UTF-16BE": lambda t: t.encode("utf-16-be"),
        "UTF-16LE": lambda t: t.encode("utf-16-le"),
        "UTF-32": lambda t: t.encode("utf-32-be"),
        "UTF-32BE": lambda t: t.encode("utf-32-be"),
        "UTF-32LE": lambda t: t.encode("utf-32-le"),
        "x-UTF-16LE-BOM": lambda t: b"\xff\xfe" + t.encode("utf-16-le"),
        "X-UTF-32BE-BOM": lambda t: t.encode("utf-32-be"),
        "X-UTF-32LE-BOM": lambda t: t.encode("utf-32-le"),
        "CESU-8": lambda t: t.encode("utf-16-be").decode("utf-16-be").encode("utf-8", "surrogatepass") if False else cesu8(t),
        "UnicodeBig": lambda t: b"\xfe\xff" + t.encode("utf-16-be"),
        "UnicodeLittle": lambda t: b"\xff\xfe" + t.encode("utf-16-le"),
        "UTF8": lambda t: t.encode("utf-8"),
        "ISO-10646-UCS-4": lambda t: t.encode("utf-32-be"),
        "ISO-10646-UCS-2": lambda t: t.encode("utf-16-le"),
    }
    for name, encoder in encodings.items():
        for label in sorted({name, name.lower()}):
            cases.append(case("uni-param-%s" % label, encoder(grammar_text), {"encoding": label}, inputs))
            cases.append(case("uni-param-decl-%s" % label, encoder('<?xml version="1.0" encoding="%s"?>' % label + grammar_text), {"encoding": label}, inputs))
        cases.append(case("uni-decl-%s" % name, b'<?xml version="1.0" encoding="' + name.encode() + b'"?>' + encoder(grammar_text), inputs=inputs))
    # Malformed input: Xerces' readers fail, the JDK's replace.
    bad = [b"\xc3", b"\xc3\x28", b"\xe2\x82", b"\xe0\x80\x80", b"\xed\xa0\x80", b"\xf0\x80\x80\x80", b"\xf4\x90\x80\x80",
           b"\xf5\x80\x80\x80", b"\xf8\x88\x80\x80\x80", b"\xc0\x80", b"\xc1\xbf", b"\x80", b"\xff", b"\xd8\x00", b"\x00\xd8", b"\xdc\x00a\x00"]
    for index, junk in enumerate(bad):
        doc = b"<hyphenation-info><classes>a b x" + junk + b"</classes><patterns>a1b</patterns></hyphenation-info>"
        for label in ["UTF-8", "UTF8", "CESU-8", "UTF-16", "UTF-16BE", "UTF-16LE", "UTF-32", "US-ASCII", "ISO-10646-UCS-2", "ISO-10646-UCS-4"]:
            cases.append(case("bad-%02d-%s" % (index, label.lower()), doc, {"encoding": label}, ["abab"]))
        cases.append(case("bad-%02d-sniffed" % index, doc, None, ["abab"]))
        cases.append(case("bad-%02d-declared-ascii" % index, b'<?xml version="1.0" encoding="US-ASCII"?>' + doc, None, ["abab"]))
    return cases


def cesu8(text):
    out = bytearray()
    for unit in text.encode("utf-16-be"):
        pass
    units = [int.from_bytes(text.encode("utf-16-be")[i:i + 2], "big") for i in range(0, len(text.encode("utf-16-be")), 2)]
    for unit in units:
        out += chr(unit).encode("utf-8", "surrogatepass")
    return bytes(out)


def sniffing_cases():
    """Byte order marks, the first four bytes, and declarations that disagree with them."""
    cases = []
    g = BASIC
    decl = lambda enc: '<?xml version="1.0" encoding="%s"?>' % enc
    docs = {
        "utf8-bom": b"\xef\xbb\xbf" + g.encode(),
        "utf8-bom-decl-utf16": b"\xef\xbb\xbf" + (decl("UTF-16") + g).encode(),
        "utf8-bom-decl-latin1": b"\xef\xbb\xbf" + (decl("ISO-8859-1") + g).encode(),
        "utf16le-bom": b"\xff\xfe" + g.encode("utf-16-le"),
        "utf16be-bom": b"\xfe\xff" + g.encode("utf-16-be"),
        "utf16le-nobom-decl": (decl("UTF-16") + g).encode("utf-16-le"),
        "utf16be-nobom-decl": (decl("UTF-16") + g).encode("utf-16-be"),
        "utf16le-decl-utf16le": b"\xff\xfe" + (decl("UTF-16LE") + g).encode("utf-16-le"),
        "utf16le-decl-utf16le-lower": b"\xff\xfe" + (decl("utf-16le") + g).encode("utf-16-le"),
        "utf16be-decl-utf16be": b"\xfe\xff" + (decl("UTF-16BE") + g).encode("utf-16-be"),
        "utf16be-decl-utf8": b"\xfe\xff" + (decl("UTF-8") + g).encode("utf-16-be"),
        "utf16le-decl-latin1": b"\xff\xfe" + (decl("ISO-8859-1") + g).encode("utf-16-le"),
        "utf16be-decl-ucs4": b"\xfe\xff" + (decl("ISO-10646-UCS-4") + g).encode("utf-16-be"),
        "utf16le-decl-ucs2": b"\xff\xfe" + (decl("ISO-10646-UCS-2") + g).encode("utf-16-le"),
        "utf16be-decl-ucs2": (decl("iso-10646-ucs-2") + g).encode("utf-16-be"),
        "utf16le-decl-unicodelittle": b"\xff\xfe" + (decl("UnicodeLittle") + g).encode("utf-16-le"),
        "utf8-decl-utf16": (decl("UTF-16") + g).encode(),
        "utf8-decl-utf16le-rest": decl("UTF-16LE").encode() + g.encode("utf-16-le"),
        "utf8-decl-utf16-rest-bom": decl("UTF-16").encode() + b"\xff\xfe" + g.encode("utf-16-le"),
        "utf8-decl-utf32-rest": decl("UTF-32").encode() + g.encode("utf-32-be"),
        "utf8-decl-ucs4": (decl("ISO-10646-UCS-4") + g).encode(),
        "utf8-decl-ucs2": (decl("ISO-10646-UCS-2") + g).encode(),
        "utf8-decl-utf8-lower": (decl("utf-8") + g).encode(),
        "utf8-decl-utf8-java": (decl("UTF8") + g).encode(),
        "ucs4be": g.encode("utf-32-be"),
        "ucs4le": g.encode("utf-32-le"),
        "ucs4be-decl-utf8": (decl("UTF-8") + g).encode("utf-32-be"),
        "ucs4be-decl-ucs4": (decl("ISO-10646-UCS-4") + g).encode("utf-32-be"),
        "ucs4le-high": body("a b \U0001F600 é", "a1b").encode("utf-32-le"),
        "ucs4-2143": b"\x00\x00\x3c\x00" + g.encode("utf-32-be")[4:],
        "ucs4-3412": b"\x00\x3c\x00\x00" + g.encode("utf-32-be")[4:],
        "ucs4-short": b"\x00\x00\x00\x3c\x00\x00",
        "ebcdic": (decl("CP037") + g).encode("cp037"),
        "ebcdic-lower": (decl("cp037") + g).encode("cp037"),
        "ebcdic-alias": (decl("EBCDIC-CP-US") + g).encode("cp037"),
        "ebcdic-cp500": (decl("cp500") + body("a b c d [ ] !", "a1b")).encode("cp500"),
        "ebcdic-utf8": (decl("UTF-8") + g).encode("cp037"),
        "ebcdic-nodecl": ("<?xm" + g).encode("cp037"),
        "short-fe": b"\xfe",
        "short-fffe": b"\xff\xfe",
        "short-efbb": b"\xef\xbb",
        "short-efbbbf": b"\xef\xbb\xbf",
        "short-3c00": b"<\x00",
        "only-bom-16": b"\xfe\xff",
    }
    for name, doc in docs.items():
        cases.append(case("sniff-" + name, doc))
    params = [
        ("utf8-bom", b"\xef\xbb\xbf" + g.encode(), "UTF-8"),
        ("utf8-bom-lower", b"\xef\xbb\xbf" + g.encode(), "utf-8"),
        ("utf16-bom-le", b"\xff\xfe" + g.encode("utf-16-le"), "UTF-16"),
        ("utf16-nobom-be", g.encode("utf-16-be"), "UTF-16"),
        ("utf16-nobom-le", g.encode("utf-16-le"), "utf-16"),
        ("utf16-nobom-other", "<a/>".encode("utf-16-le") + g.encode("utf-16-le"), "UTF-16"),
        ("utf16-one-byte", b"<", "UTF-16"),
        ("utf16be-bom", b"\xfe\xff" + g.encode("utf-16-be"), "UTF-16BE"),
        ("utf16le-odd", g.encode("utf-16-le") + b"\x00", "UTF-16LE"),
        ("utf16-odd", b"\xff\xfe" + g.encode("utf-16-le") + b"\x00", "UTF-16"),
        ("ucs4-be", g.encode("utf-32-be"), "ISO-10646-UCS-4"),
        ("ucs4-le-odd", g.encode("utf-32-le") + b"\x01\x02", "ISO-10646-UCS-4"),
        ("ucs4-unknown", b"\x00" + g.encode("utf-32-be"), "ISO-10646-UCS-4"),
        ("ucs2-le", ('<?xml version="1.0"?>' + g).encode("utf-16-le"), "ISO-10646-UCS-2"),
        ("ucs2-nodecl", g.encode("utf-16-le"), "ISO-10646-UCS-2"),
        ("decl-ignored", (decl("no-such") + g).encode(), "UTF-8"),
        ("decl-ignored-bad", (decl("x y") + g).encode(), "ISO-8859-1"),
        ("invalid-space", g.encode(), " UTF-8"),
        ("invalid-empty", g.encode(), ""),
        ("invalid-digit", g.encode(), "8859"),
        ("invalid-plus", g.encode(), "utf+8"),
        ("invalid-colon", g.encode(), "ISO_646.IRV:1991"),
        ("missing", g.encode(), "no-such-charset"),
        ("missing-java", g.encode(), "EBCDIC-CP-AR1"),
        ("java-name", g.encode(), "ISO8859_1"),
        ("java-name-cp", b"<hyphenation-info><classes>a b \x80</classes><patterns>a1b</patterns></hyphenation-info>", "Cp1252"),
        ("ascii-replaced", b"<hyphenation-info><classes>a b \xe9</classes><patterns>a1b</patterns></hyphenation-info>", "US-ASCII"),
        ("multibyte-sjis", g.encode(), "Shift_JIS"),
        ("multibyte-big5", g.encode(), "Big5"),
        ("dotless", g.encode(), "ıso-8859-1"),
        ("sharp-s", g.encode(), "utf-8ß"),
    ]
    for name, doc, encoding in params:
        c = case("param-" + name, doc, {"encoding": encoding})
        if name.startswith("multibyte"):
            c.unsupported()
        cases.append(c)
    decls = ["no-such", "x y", "", "1abc", " UTF-8", "UTF-8 ", "utf_8", "Shift_JIS", "EBCDIC-CP-AR1", "ISO8859_1", "ascii", "US-ASCII", "us-ascii",
             "ISO_646.irv:1991", "latin1", "l1", "cp1252", "UTF-32", "x-UTF-16LE-BOM", "ucs-2", "ISO-10646-UCS-4", "iso-10646-ucs-2", "JIS_Encoding", "ANSI_X3.4-1968"]
    for index, name in enumerate(decls):
        doc = (decl(name) + body("a b é x", "a1b é1x")).encode("latin-1")
        c = case("decl-%02d" % index, doc, inputs=["abab éxéx"])
        if name in ("Shift_JIS", "JIS_Encoding"):
            c.unsupported()
        cases.append(c)
    return cases


def boundary_cases():
    """Where a reader's error surfaces: the first reads before the declaration is read, the byte-by-byte reads
    inside it, the first full read after it; line ends across Xerces' 8192-character buffer."""
    cases = []
    surrogate_bits = b"\xf5\x80\x80\x80"
    for at in [0, 1, 3, 4, 5, 20, 27, 28, 31, 32, 33, 60, 8000]:
        doc = b"x" * at
        cases.append(case("bits-nodecl-%d" % at, b"<hyphenation-info><classes>" + doc + surrogate_bits + b"</classes></hyphenation-info>"))
        cases.append(case("bits-decl-%d" % at, b'<?xml version="1.0"?>\n<hyphenation-info><classes>' + doc + surrogate_bits + b"</classes></hyphenation-info>"))
        cases.append(case("bits-longdecl-%d" % at, b'<?xml version="1.0" encoding="UTF-8" standalone="no"?><hyphenation-info><classes>' + doc + surrogate_bits + b"</classes></hyphenation-info>"))
        cases.append(case("bits-param-%d" % at, b"<hyphenation-info><classes>" + doc + surrogate_bits + b"</classes></hyphenation-info>", {"encoding": "UTF-8"}))
    cases.append(case("bits-in-decl", b'<?xml version="1.0" encoding="UTF-8" standalone="' + surrogate_bits + b'"?><a/>'))
    cases.append(case("bits-in-decl-early", b'<?xml version="1.' + surrogate_bits + b'"?><a/>'))
    for at in [0, 1, 50, 8100, 8148, 8149, 8150, 8200]:
        prefix = b'<?xml version="1.0" encoding="US-ASCII"?>'
        cases.append(case("ascii-%d" % at, prefix + b"<hyphenation-info><classes>a b" + b" " * at + b"\xe9</classes></hyphenation-info>"))
    g = BASIC.encode("utf-16-le")
    for pad in [0, 1, 7, 13, 14, 15, 40, 4000, 4090, 4100]:
        cases.append(case("odd16-sniffed-%d" % pad, b"\xff\xfe" + ("<!--" + "x" * pad + "-->").encode("utf-16-le") + g + b"\x00"))
        cases.append(case("odd16-decl-%d" % pad, b"\xff\xfe" + ('<?xml version="1.0"?><!--' + "x" * pad + "-->").encode("utf-16-le") + g + b"\x00"))
        cases.append(case("odd16-param-%d" % pad, ("<!--" + "x" * pad + "-->").encode("utf-16-le") + g + b"\x00", {"encoding": "UTF-16LE"}))
    # UCS-2's odd last byte, paired with the byte the read buffer holds there from an earlier read.
    for pad in [0, 3, 4000, 4080, 4100, 5000, 8200, 9000, 12000, 20000]:
        for tail in [b"\x00", b"\x20", b"\x61"]:
            doc = ("<!--" + "x" * pad + "-->").encode("utf-16-le") + g + b" \x00" * (pad % 7) + tail
            c = case("ucs2-odd-param-%d-%s" % (pad, tail.hex()), doc, {"encoding": "ISO-10646-UCS-2"})
            cases.append(c)
            decl_doc = ('<?xml version="1.0" encoding="ISO-10646-UCS-2"?><!--' + "x" * pad + "-->").encode("utf-16-le") + g + tail
            # Sniffed as UTF-16 until the declaration: the odd byte meets the first full read (a recycled
            # buffer's byte, refused) or a UTF16Reader error past it.
            c = case("ucs2-odd-decl-%d-%s" % (pad, tail.hex()), decl_doc)
            cases.append(c.unsupported() if pad < 4000 else c)
    for small in [b"\xff\xfe<", b"\xff\xfe<\x00a", b"\xfe\xff\x00", b"\x00<\x00?\x00"]:
        cases.append(case("odd16-tiny-%s" % small.hex(), small))
    # Line ends meeting the buffer's end, and an error after them.
    for at in [8180, 8189, 8190, 8191, 8192, 8193]:
        for ends in ["\r\n", "\r", "\n\r", "\r\r\n"]:
            text = "<hyphenation-info><classes>a b" + " " * (at - 29) + ends + "c</classes><patterns>a1b</patterns>\n<x></y></hyphenation-info>"
            cases.append(case("buffer-%d-%s" % (at, ends.encode().hex()), text.encode()))
    long_name = "<hyphenation-info><classes>a b</classes>" + " " * 8150 + "<patterns" + "x" * 100 + ">a1b</patterns" + "x" * 100 + "></hyphenation-info>"
    cases.append(case("buffer-long-name", long_name.encode()))
    return cases


def version_cases():
    """XML 1.1: the version detector, line ends, spaces, names, control characters, namespaces."""
    cases = []
    v11 = '<?xml version="1.1"?>'
    v10 = '<?xml version="1.0"?>'
    nel_body = body("a\u0085b c d\r\u0085e", "a1b\u0085c1d e1a")
    nel_inputs = ["abcde a\u0085b eab ab c d"]
    for label, decl in (("11", v11), ("10", v10)):
        cases.append(case("nel-%s" % label, (decl + nel_body).encode(), inputs=nel_inputs))
        cases.append(case("nel-%s-latin1" % label, (decl.replace('?>', ' encoding="ISO-8859-1"?>') + body("a\x85b c d", "a1b c1d")).encode("latin-1"), inputs=["ab a\x85bcd"]))
        cases.append(case("ctlref-%s" % label, (decl + body("a b &#1; c", "a1b &#x7f;1c &#x85;1a")).encode(), inputs=["abc \x01c \x7fc \x85a"]))
        cases.append(case("ctl-literal-%s" % label, (decl + body("a b \x01", "a1b")).encode()))
        cases.append(case("del-literal-%s" % label, (decl + body("a b \x7f", "a1b")).encode()))
        cases.append(case("c1-literal-%s" % label, (decl + body("a b \x80", "a1b")).encode()))
        cases.append(case("nel-literal-%s" % label, (decl + body("a b \x85x", "a1b")).encode(), inputs=["ab \x85x"]))
        cases.append(case("names-%s" % label, (decl + "<hyphenation-info><él̀Ⰰ aͿ=\"1\"/><\U00010000x/><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>").encode()))
        cases.append(case("name-bad-start-%s" % label, (decl + "<hyphenation-info><̀x/></hyphenation-info>").encode()))
        cases.append(case("name-1-1-only-%s" % label, (decl + "<hyphenation-info><xͿ/><Ⰰ/><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>").encode()))
        cases.append(case("surrogate-name-%s" % label, (decl + "<hyphenation-info><x\U000F0000/></hyphenation-info>").encode()))
        cases.append(case("attr-nel-%s" % label, (decl + '<hyphenation-info><hyphen-char value="\u0085"/><classes>a b</classes><exceptions>a\u0085b</exceptions><patterns>a1b</patterns></hyphenation-info>').encode(), inputs=["ab a\u0085b"]))
        cases.append(case("attr-sep-%s" % label, (decl + '<hyphenation-info\u0085x="1" y="2"><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>').encode()))
        cases.append(case("unbind-%s" % label, (decl + '<h:hyphenation-info xmlns:h="u"><h:classes xmlns:h="">a b</h:classes></h:hyphenation-info>').encode()))
        cases.append(case("unbind-ok-%s" % label, (decl + '<hyphenation-info xmlns:h="u"><classes xmlns:h="">a b</classes><patterns>a1b</patterns></hyphenation-info>').encode()))
        cases.append(case("entity-%s" % label, (decl + '<!DOCTYPE hyphenation-info [\u0085<!ENTITY e "a&#1;b c\u0085d&#x85;"> ]><hyphenation-info><classes>&e;</classes><patterns>a1b</patterns></hyphenation-info>').encode(), inputs=["ab \x01 c\x85d"]))
        cases.append(case("pi-nel-%s" % label, (decl + "<hyphenation-info><?p x\u0085y?>\u0085<x> </y></hyphenation-info>").encode()))
        cases.append(case("comment-nel-%s" % label, (decl + "<hyphenation-info><!--\u0085\r\u0085 --><x></y></hyphenation-info>").encode()))
        cases.append(case("cdata-nel-%s" % label, (decl + "<hyphenation-info><classes><![CDATA[a\u0085b c]]></classes><patterns>a1b</patterns></hyphenation-info>").encode(), inputs=["abc a\x85b"]))
        cases.append(case("crnel-error-%s" % label, (decl + "\r\u0085<hyphenation-info>\r\u0085 \r\r\u0085\n<x></y></hyphenation-info>").encode()))
    detector = [
        '<?xml version="1.1"?><a/>', "<?xml version='1.1'?><a/>", '<?xml  version="1.1"?><a>\u0085</b></a>',
        '<?xml\nversion\n=\n"1.1"\n?>\n<a>\u0085</b></a>', '<?xml\r\n\tversion = "1.0"?>\n\n<a></b>', '<?xml version="1.10"?><a/>',
        '<?xml version="1.1 "?><a/>', '<?xml version="1.2"?><a/>', '<?xml version="1.0"?><a></b>',
        '<?xml version= "1.1" encoding="UTF-8"?>\u0085<a></b>', '<?xml version="1.1" standalone="yes"?><a></b>',
        '<?xml', '<?xml ', '<?xml vers', '<?xml version', '<?xml version=', '<?xml version="1', '<?xml version="1.1', '<?xml version="1.1"',
        '<?xmlversion="1.1"?><a/>', '<?xml-stylesheet x?><a/>', '<?xml encoding="UTF-8"?><a/>', '<?xml version x="1.1"?><a/>',
        '<?xml version="1.1"\u0085encoding="UTF-8"?><a/>', '<?xml version="1.1"?>\u0085<?xml version="1.1"?><a/>',
        '﻿<?xml version="1.1"?>\u0085<a></b>', '<?xml version="1.1"?><!DOCTYPE a SYSTEM "hyphenation.dtd"\u0085><a>\u0085</b></a>',
    ]
    detector += ['<?xml?><a/>', '<?xml-stylesheet x?><a></b>', '<?xmlfoo\n?><a></b>', '<?xml\t version="1.0"?><a></b>',
                 '<?xml\rversion="1.0"?><a></b>', '<?xml\u0085version="1.0"?><a/>']
    for index, text in enumerate(detector):
        cases.append(case("detect-%02d" % index, text.encode()))
    cases.append(case("detect-utf16-11", ('﻿<?xml version="1.1"?>' + nel_body).encode("utf-16-le"), inputs=nel_inputs))
    cases.append(case("detect-param-11", ('<?xml version="1.1"?>' + nel_body).encode("utf-16-be"), {"encoding": "UTF-16BE"}, nel_inputs))
    cases.append(case("detect-switch-11", ('<?xml version="1.1" encoding="ISO-8859-1"?>' + body("a\x85b c d", "a1b c1d")).encode("latin-1"), inputs=["ab a\x85b cd"]))
    return cases


# Reader errors past the first chunk: a malformed or odd byte at 8192·k ± a few bytes from where the
# chunked reads start, in every construct the scanner reads, under every Xerces reader.
CHUNK_CONSTRUCTS = [
    # (name, before, filler unit, after)
    ("content", "<hyphenation-info><classes>a b ", "x", "</classes><patterns>a1b</patterns></hyphenation-info>"),
    ("lines", "<hyphenation-info><classes>a b ", "\n", "</classes><patterns>a1b</patterns></hyphenation-info>"),
    ("name", "<hyphenation-info><classes>a b</classes><n", "n", "/></hyphenation-info>"),
    ("attribute", '<hyphenation-info x="', "v", '"><classes>a b</classes></hyphenation-info>'),
    ("comment", "<hyphenation-info><!--", "c", "--><classes>a b</classes></hyphenation-info>"),
    ("pi", "<hyphenation-info><?p ", "d", "?><classes>a b</classes></hyphenation-info>"),
    ("cdata", "<hyphenation-info><classes><![CDATA[a b ", "x", "]]></classes></hyphenation-info>"),
    ("subset", "<!DOCTYPE hyphenation-info [", " ", "]><hyphenation-info/>"),
    ("entity", '<!DOCTYPE hyphenation-info [<!ENTITY e "', "v", '">]><hyphenation-info/>'),
]
CHUNK_DELTAS = [-4, -2, -1, 0, 1, 2, 4]


def chunk_encodings():
    """(label, python codec, unit bytes, header bytes, props, bad bytes, whether the bytes end there)."""
    ascii_decl = b'<?xml version="1.0" encoding="US-ASCII"?>'
    return [
        ("utf8-ff", "utf-8", 1, b"", None, b"\xff", False),
        ("utf8-bits", "utf-8", 1, b"", None, b"\xf5\x80\x80\x80", False),
        ("utf8-cut", "utf-8", 1, b"", None, b"\xe3\x81", False),
        ("utf8-pair", "utf-8", 1, b"", None, "\U0001F600".encode("utf-8") + b"\x01", False),
        ("utf8-ctl", "utf-8", 1, b"", None, b"\x01", False),
        ("ascii", "ascii", 1, ascii_decl, None, b"\xe9", False),
        ("utf16le-odd", "utf-16-le", 2, b"\xff\xfe", None, b"a", True),
        ("utf16be-odd", "utf-16-be", 2, b"", {"encoding": "UTF-16BE"}, b"\x00", True),
        ("ucs2-odd", "utf-16-le", 2, b"", {"encoding": "ISO-10646-UCS-2"}, b"\x20", True),
        ("ucs4-cut", "utf-32-be", 4, b"", {"encoding": "ISO-10646-UCS-4"}, b"\x00\x00", True),
        ("ucs4-big", "utf-32-be", 4, b"", {"encoding": "ISO-10646-UCS-4"}, b"\x00\x11\x00\x00", False),
    ]


def chunk_document(construct, encoding, target):
    """The document with its bad bytes at about byte `target`, or None when the construct's start is past it."""
    _, before, filler, after = construct
    _, codec, width, header, _, bad, ends = encoding
    if codec == "utf-8" and construct[0] == "lines" and target % 7 == 0:
        filler = "\r\n"
    head = header + before.encode(codec)
    room = target - len(head)
    if room < 0:
        return None
    count = room // (width * len(filler))
    text = head + (filler * count).encode(codec)
    return text + bad + (b"" if ends else after.encode(codec))


def chunk_cases(constructs, make_case):
    cases = []
    seen = set()
    for construct in constructs:
        for encoding in chunk_encodings():
            for anchor in (8192 + 32, 2 * 8192 + 32):
                for delta in CHUNK_DELTAS:
                    doc = chunk_document(construct, encoding, anchor + delta)
                    if doc is None or doc in seen:
                        continue
                    seen.add(doc)
                    ident = "chunk-%s-%s-%d%+d" % (construct[0], encoding[0], anchor, delta)
                    cases.append(make_case(ident, doc, encoding[4]))
    return cases


def all_cases():
    charsets, encoding_map = load_charsets()
    return (version_cases() + sniffing_cases() + boundary_cases() + unicode_cases()
            + chunk_cases([c for c in CHUNK_CONSTRUCTS if c[0] not in ("subset", "entity")], case)
            + single_byte_cases(charsets, encoding_map) + encoding_map_cases(encoding_map, charsets))


FAMILIES = {
    "compound-xml": all_cases,
}
