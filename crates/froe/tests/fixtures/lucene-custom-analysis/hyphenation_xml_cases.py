"""Writes hyphenation-xml.inputs.txt: grammars for the hyphenation XML
reader, one per line, `name TAB system id TAB encoding (- for none) TAB
grammar`, escaped: `\\\\`, `\\t`, `\\n`, `\\r`, `\\xHH` (a raw byte),
`\\uXXXX` (a UTF-16 unit, UTF-8 encoded; a pair of escapes is one
character), `\\*NNNNN<c>` (the ASCII character c repeated NNNNN times).
HyphenationXmlCases.java answers each in the pinned image."""

import sys

cases = []


def esc(text):
    out = []
    for ch in text:
        o = ord(ch)
        if ch == "\\":
            out.append("\\\\")
        elif ch == "\t":
            out.append("\\t")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif o < 0x20 or o == 0x7F:
            out.append("\\u%04x" % o)
        elif o > 0xFFFF:
            v = o - 0x10000
            out.append("\\u%04x\\u%04x" % (0xD800 + (v >> 10), 0xDC00 + (v & 0x3FF)))
        elif o > 0x7E:
            out.append("\\u%04x" % o)
        else:
            out.append(ch)
    return "".join(out)


def esc_bytes(data):
    return "".join(
        "\\\\" if b == 0x5C else chr(b) if 0x20 <= b < 0x7F else "\\x%02x" % b
        for b in data
    )


def add(name, system, grammar, encoding="-"):
    if isinstance(grammar, bytes):
        body = esc_bytes(grammar)
    else:
        body = esc(grammar)
    cases.append("%s\t%s\t%s\t%s" % (name, esc(system), encoding, body))


BROKEN = "<hyphenation-info><x"
GOOD_TAIL = "<hyphenation-info><classes>a</classes></hyphenation-info>"


def doctype(system):
    return '<!DOCTYPE hyphenation-info SYSTEM "%s">%s' % (system, GOOD_TAIL)


# 1. The document's own system identifier, as the error's systemId shows it.
documents = [
    "hyph.xml", "a b.xml", "\u00e9.xml", "a%zz", "1:x y", "x y\u00e9", "a:x", "a:%zz",
    "//h/x", "//h/\u00e9", "//[::1]/\u00e9", "//1.2.3.4/\u00e9", "//1.2.3.400/\u00e9",
    "//u@h:080/\u00e9", "//h:/\u00e9", "//a_b/\u00e9", "//h:99999999999/\u00e9",
    "//[::1%25eth0]/\u00e9", "//[::1%eth0]/\u00e9", "//[::1%]/\u00e9", "//[zz]/\u00e9",
    "//[::1]:80/a", "//[::1]x/\u00e9", "//[v1.x]/\u00e9", "//[1:2:3:4:5:6:7:8]/\u00e9",
    "//[1:2:3:4:5:6:7]/\u00e9", "//[1::2::3]/\u00e9", "//[::ffff:1.2.3.4]/\u00e9",
    "//[::1.2.3.4]/\u00e9", "//[1:2:3:4:5:6:1.2.3.4]/\u00e9", "//[1:2:3:4:5:1.2.3.4]/\u00e9",
    "//[12345::]/\u00e9", "//[::12345]/\u00e9", "//[1:2:3:4:5:6:7::]/\u00e9",
    "//[1:2:3:4:5:6:7:8:9]/\u00e9", "//[::1.2.3]/\u00e9", "//[::1.2.3.256]/\u00e9",
    "//1.2.3/\u00e9", "//1.2.3.4.5/\u00e9", "//01.002.0003.4/\u00e9", "//a-.b/\u00e9",
    "//-a/\u00e9", "//a.-b/\u00e9", "//a.1b/\u00e9", "//a.b./\u00e9", "//u%41@h/\u00e9",
    "//u%4@h/\u00e9", "//u@@h/\u00e9", "//h:8x/\u00e9", "//@h/\u00e9", "//h@/\u00e9",
    "//%41/\u00e9", "//h%zz/\u00e9", "//:80/\u00e9",
    "file://[::1]/a", "file://[::1]:8/a", "file://[::1]:/a", "file://[::1/a",
    "file://1.2.3.4/a", "file://1.2.3.256/a", "file://1.2.3/a", "file://1.2.3.4./a",
    "file://a.1/a", "file://[::ffff:1.2.3.4]/a", "file://[1:2:3:4:5:6:7:8]/a",
    "file://[1:2:3:4:5:6:7]/a", "file://[1::2::3]/a", "file://[1:2:3:4:5:6:7::]/a",
    "file://[::]/a", "file://[:]/a", "file://[]/a", "file://[x]/a", "file://[::1]x/a",
    "file://h:\u0663/a", "file://h:+5/a", "file://h:-1/a", "file://h:-2/a",
    "file://h:65536/a", "file://h:\uff15/a", "file://u@[::1]:5/a",
    "http://1.2.3/a", "http://[::1]/a", "http://[::1]:99999/a",
]
for index, system in enumerate(documents):
    add("document-%02d" % index, system, BROKEN)

# 2. An external subset named relative to such a document: where the
# expansion puts it, as the open or the subset's first error shows it.
nested = [
    ("1:x y", "/opt/java/openjdk/rel ease"),
    ("1:x y", "../opt/java/openjdk/release"),
    ("1:x y", "release"),
    ("1:x y", "rel ease"),
    ("x y\u00e9", "/opt/java/openjdk/rel ease"),
    ("x y\u00e9", "/opt/java/openjdk/release"),
    ("x y\u00e9", "rel ease"),
    ("a%zz", "/opt/java/openjdk/rel ease"),
    ("a%zz", "release"),
    ("/x:y z/q", "/opt/java/openjdk/rel ease"),
    ("/x:y z/q", "../../opt/java/openjdk/rel ease"),
    ("a:%zz", "/opt/java/openjdk/rel ease"),
    ("\u00e9:x", "/opt/java/openjdk/rel ease"),
    ("\u00e9:x", "../opt/java/openjdk/rel ease"),
    ("\u00e9", "/opt/java/openjdk/rel ease"),
    ("\u00e9", "/opt/java/openjdk/release"),
    ("x/\u00e9 y", "/opt/java/openjdk/rel ease"),
    ("//[::1]/\u00e9", "/opt/java/openjdk/rel ease"),
    ("//[::1]/\u00e9", "/opt/java/openjdk/release"),
    ("//1.2.3.4/\u00e9", "/opt/java/openjdk/release"),
    ("//1.2.3.4/x", "/opt/java/openjdk/release"),
    ("file://[::1]/x", "/opt/java/openjdk/release"),
    ("file://[::1]/x", "/opt/java/openjdk/rel ease"),
    ("hyph.xml", "//[::1]/opt/java/openjdk/release"),
    ("hyph.xml", "//1.2.3.4/opt/java/openjdk/release"),
    ("hyph.xml", "//localhost/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//localhost:5/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//u@localhost/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//localhost:0005/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//localhost:/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//[::1]/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//a_b/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "//\u00e9/opt/java/openjdk/\u00e9"),
    ("hyph.xml", "../java/openjdk/rel ease"),
    ("hyph.xml", "../java/openjdk/\u00e9"),
]
for index, (document, system) in enumerate(nested):
    add("nested-%02d" % index, document, doctype(system))

# 3. Declared entities, whose two-argument expansion the resolver matches
# against hyphenation.dtd.
declared = [
    ("/x/hyphenation.dtd/hyph.xml", "a b"),
    ("/x/hyphenation.dtd/hyph.xml", "a"),
    ("hyph.xml", "a b"),
    ("1:x y", "1:x y"),
    ("1:hyphenation.dtd y", "a b"),
    ("x y\u00e9/hyphenation.dtd/z", "a b"),
    ("a:hyphenation.dtd y", "a b"),
    ("\u00e9/hyphenation.dtd/", "a b"),
]
for index, (document, system) in enumerate(declared):
    add(
        "declared-%02d" % index,
        document,
        '<!DOCTYPE hyphenation-info [<!ENTITY %% e SYSTEM "%s">%%e;]>%s' % (system, GOOD_TAIL),
    )

# 4. jrt: URLs, read from the image JDK's module image.
jrt = [
    "jrt:/java.base/java/lang/Object.class",
    "jrt:/java.base",
    "jrt:/",
    "jrt:x",
    "jrt:",
    "jrt://h/java.base/java/lang/Object.class",
    "jrt:/java.base/nope",
    "jrt:/java.base/java/lang",
    "jrt:/java.base/java/lang/",
    "jrt:/nope/x",
    "jrt:/java.base/%zz",
    "jrt:/java.base/META-INF/services/java.nio.file.spi.FileSystemProvider",
    "jrt:/java.xml.crypto/com/sun/org/apache/xml/internal/security/resource/config.dtd",
    "jrt:/java.xml.crypto/com/sun/org/apache/xml/internal/security/resource/config.xml",
    "jrt:/jdk.jfr/jdk/jfr/internal/jfc/jfc.xsd",
    "jrt:/java.base/java/lang/Object.class?q#f",
    "jrt:/java.base/java%2Flang/Object.class",
    "JRT:/java.base/java/lang/Object.class",
]
# 5. jar: URLs: the inner URL's file opened as a zip file.
jar = [
    "jar:file:/opt/java/openjdk/nope.jar!/a",
    "jar:file:/opt/java/openjdk/lib!/a",
    "jar:file:/opt/java/openjdk/release!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/nope",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/META-INF/MANIFEST.MF",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/",
    "jar:file:/opt/java/openjdk/nope/x.jar!/a",
    "jar:file:/opt/java/openjdk/release/x.jar!/a",
    "jar:file:/nope/x.jar!/a",
    "jar:file:/opt/java/openjdk/lib/modules!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/META-INF",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/META-INF/",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/%4DETA-INF/MANIFEST.MF",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/a!/b",
    "jar:file:/opt/java/openjdk/conf/security/java.security!/a",
    "jar:file:/opt/java/openjdk/legal!/a",
    "jar:file:/opt/java/openjdk/lib/src.zip!/a",
    "jar:file:/opt/java/openjdk/lib/ct.sym!/a",
    "jar:file:/opt/java/openjdk/lib/security/cacerts!/a",
    "jar:file://host/x.jar!/a",
    "jar:http://localhost/x.jar!/a",
    "jar:file:/opt/java/openjdk/%zz!/a",
    "jar:file:!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar?q!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar#f!/a",
    "jar:file:/opt/java/openjdk/nope.jar!/%zz",
    "jar:mailto:x!/a",
    "jar:jrt:/java.base/nope!/a",
    "jar:jrt:/java.base!/a",
    "jar:jmod:x!/a",
    "jar:file:/opt/java/openjdk/lib/../release!/a",
    "jar:file:/opt/java/openjdk/legal/java.compiler/LICENSE!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar/x!/a",
    "jar:file:/opt/sling/x.jar!/a",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/%",
    "jar:file:/opt/java/openjdk//lib/./jrt-fs.jar!/",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar/!/",
    "jar:file://localhost/opt/java/openjdk/lib/jrt-fs.jar!/",
    "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!//",
    "jar:file:/opt/java/openjdk/l%69b/jrt-fs.jar!/",
    "jar:FILE:/opt/java/openjdk/lib/jrt-fs.jar!/",
    "url:jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/a",
    "url:jar:/x",
    "url:jar:x",
    "URL:jar:",
    "url:jar:/x!/a",
    "url:jar:#x",
    "URL:JAR:#",
    "url:jar:jar:x",
    "url:jar:x#y",
]
for index, system in enumerate(jar):
    add("jar-subset-%02d" % index, "hyph.xml", doctype(system))

for index, system in enumerate(jrt):
    add("jrt-subset-%02d" % index, "hyph.xml", doctype(system))
    add(
        "jrt-entity-%02d" % index,
        "hyph.xml",
        '<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM "%s">]><hyphenation-info><classes>&e;</classes></hyphenation-info>' % system,
    )
    add(
        "jrt-pe-%02d" % index,
        "hyph.xml",
        '<!DOCTYPE hyphenation-info [<!ENTITY %% e SYSTEM "%s">%%e;]>%s' % (system, GOOD_TAIL),
    )

# 6. An entity's loads, XML 1.1's above all: a malformed UTF-8 byte at the
# start, and around the ends of the first two reads, in each construct.
DECLS = {
    "10": b'<?xml version="1.0"?>',
    "11": b'<?xml version="1.1"?>',
    "11e": b'<?xml version="1.1" encoding="UTF-8"?>',
}
TEMPLATES = {
    "content": (b"<hyphenation-info><classes>", "a", b"</classes></hyphenation-info>"),
    "comment": (b"<hyphenation-info><!--", "a", b"--></hyphenation-info>"),
    "attr": (b'<hyphenation-info a="', "a", b'"/>'),
    "pi": (b"<hyphenation-info><?pi ", "a", b"?></hyphenation-info>"),
    "cdata": (b"<hyphenation-info><classes><![CDATA[", "a", b"]]></classes></hyphenation-info>"),
    "entity": (b'<!DOCTYPE hyphenation-info [<!ENTITY e "', "a", b'">]><hyphenation-info/>'),
    "space": (b"<hyphenation-info>", " ", b"</hyphenation-info>"),
    "name": (b"<hyphenation-info><a", "b", b"/></hyphenation-info>"),
    "dtdspace": (b"<!DOCTYPE hyphenation-info [", " ", b"]><hyphenation-info/>"),
    "prolog": (b"", " ", b"<hyphenation-info/>"),
}
BAD = b"\x80"


def repeated(head, unit, count, tail):
    """A grammar whose run of `count` units is written as one repeat escape."""
    run = ("\\*%05d%s" % (count, unit)) if count else ""
    return esc_bytes(head) + run + esc_bytes(BAD + tail)


for version, decl in DECLS.items():
    counts = list(range(0, 13))
    if version != "10":
        counts += list(range(8150, 8200)) + list(range(16360, 16390))
    for template, (head, unit, tail) in TEMPLATES.items():
        for count in counts:
            cases.append(
                "load%s-%s-%05d\thyph.xml\t-\t%s"
                % (version, template, count, repeated(decl + head, unit, count, tail))
            )
    for count in range(0, 13):
        add(
            "load%s-nl-%05d" % (version, count),
            "hyph.xml",
            decl + b"<hyphenation-info><classes>" + b"\r\n" * count + BAD
            + b"</classes></hyphenation-info>",
        )
    delimiters = [
        b"<![CDATA[]]]>", b"<![CDATA[x]]]]>", b"<![CDATA[]]x]]>", b"<!--x--->",
        b"<?pi ??>", b"<?pi x??>", b"<![CDATA[]]]]]>",
    ]
    for index, body in enumerate(delimiters):
        add(
            "load%s-delim-%02d" % (version, index),
            "hyph.xml",
            decl + b"<hyphenation-info><classes>" + body + b"</classes></hyphenation-info>",
        )

out = open(sys.argv[1], "w", encoding="utf-8")
out.write("# Written by hyphenation_xml_cases.py; answered by HyphenationXmlCases.java.\n")
for line in cases:
    out.write(line + "\n")
