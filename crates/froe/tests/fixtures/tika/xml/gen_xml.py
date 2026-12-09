#!/usr/bin/env python3
"""Generates the `xml` (application/xml, DcXMLParser) Xerces conformance corpus.

usage: python3 -I gen_xml.py <outdir>   (writes <outdir>/xml-NN/NAME.bin + NAME.type,
250 vectors per subdirectory). Deterministic: random.Random(20261209) for the fuzz part.
"""
import os, random, re, sys, zlib

OUT = sys.argv[1]
VECS = []

# Families thinned out (keep 1 in N, chosen by CRC-32 of the name) so the
# committed fixtures stay near 5 MB; the data of every vector, and the
# random stream, are the same as without the thinning.
TRIM = [
    (r'k\d+-runat', 4), (r'k\d+-runmix', 4), (r'k\d+-run', 2), (r'h\d+-eolbuf', 3),
    (r'n\d+-wide-long', 4), (r'z\d+-fuzzbig', 4), (r'k\d+-runat-full', 3),
    (r'n\d+-utf\d+bad-buf', 2), (r'd\d+-cdata(-ws)?', 2), (r'j\d+-supp-(name|pad|attr|text|noDecl)', 3),
    (r'h\d+-eolbuf-text\d?', 2), (r'k\d+-run-decl', 3), (r'f99999-many-attrs', 1000),
]

def thinned(name):
    for pattern, keep in TRIM:
        if re.fullmatch(pattern, name):
            return zlib.crc32(name.encode()) % keep != 0
    return False

def V(name, data, ctype="application/xml", encoding=None):
    if isinstance(data, str):
        data = data.encode("utf-8")
    if not thinned(name):
        VECS.append((name, data, ctype, encoding))

def u8(s):
    return s.encode("utf-8")

DECL = '<?xml version="1.0"?>'

# ---------------------------------------------------------------- a: XML declarations
decls = [
    '', '<?xml version="1.0"?>', "<?xml version='1.0'?>", '<?xml version="1.1"?>',
    '<?xml version="1.0" encoding="UTF-8"?>', '<?xml version="1.0" encoding="utf-8"?>',
    '<?xml version="1.0" standalone="yes"?>', '<?xml version="1.0" standalone="no"?>',
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>', '<?xml version="1.0"  encoding = "UTF-8"  ?>',
    '<?xml version = "1.0"?>', '<?xml version="1.0"\n encoding="UTF-8"\r\n?>', '<?xml version="2.0"?>',
    '<?xml version="1.0" standalone="maybe"?>', '<?xml version="1.0" encoding=""?>', '<?xml version="1.0" encoding="UTF-8" version="1.0"?>',
    '<?xml encoding="UTF-8"?>', '<?xml?>', '<?xml ?>', '<?xml version="1.0" ?>', '<?xml version="1.0" foo="bar"?>',
    '<?xml version="1.0" standalone="yes" encoding="UTF-8"?>', '<?xml version="1.0"encoding="UTF-8"?>',
    '<?xml version="1.0', '<?xml version="1.0"', '<?xml version=1.0?>', ' <?xml version="1.0"?>', '\n<?xml version="1.0"?>',
    '<?XML version="1.0"?>', '<?xml version="1.0"?><?xml version="1.0"?>', '<?xml version="1.0" encoding="UTF-8\'?>',
    '<?xml version="1.0"?>\n\n', '<?xml version="1.0"?>\r\n', '<?xml version="1.0"?>\r', '<?xml-stylesheet href="a.xsl"?>',
    '<?xml version="1.1" encoding="UTF-8"?>', '<?xml version="1.10"?>', '<?xml version="1.0" encoding="UTF-8"?   >',
    '<?xmlfoo version="1.0"?>', '<?xml\tversion="1.0"?>', '<?xml version="1.0"\t?>',
]
for i, d in enumerate(decls):
    V(f"a{i:03d}-decl", d + "<root><p>hello decl</p></root>")
    V(f"a{i:03d}-declnl", d + "\n<root>\n  <p>a\r\nb\rc\x85d e</p>\n</root>\n")
V("a100-decl-only", DECL)
V("a101-decl-ws", DECL + "\n  \n")
V("a102-bom-only", b"\xef\xbb\xbf")
V("a103-bom-decl", b"\xef\xbb\xbf" + u8(DECL))
V("a104-bom-root", b"\xef\xbb\xbf<r>bom</r>")
V("a105-bom-bom", b"\xef\xbb\xbf\xef\xbb\xbf<r>bom</r>")
V("a106-space", " ")
V("a107-text-only", "hello")
V("a108-lt", "<")
V("a109-nl", "\n")
V("a110-x", "<r")
V("a111-x", "<r>")
V("a112-x", "<r/>")
V("a113-x", "<r></r>")
V("a114-x", "<r></s>")
V("a115-v11-nel", '<?xml version="1.1"?><r>a\x85b c\r\x85d\r\ne</r>'.encode("utf-8"))
V("a116-v11-ctrl", '<?xml version="1.1"?><r>a&#1;b&#x7f;c&#x85;d</r>')
V("a117-v11-ctrl-lit", '<?xml version="1.1"?><r>a\x01b</r>')
V("a118-v11-c1-lit", '<?xml version="1.1"?><r>a\x7fb\x80c</r>')
V("a119-v10-c1-lit", '<?xml version="1.0"?><r>a\x7fb\x80c\x9fd</r>')
V("a120-v11-names", '<?xml version="1.1"?><r̀x à="1">t</r̀x>')
V("a121-v11-nel-in-decl", '<?xml version="1.1"\x85?><r>t</r>'.encode("utf-8"))

# ---------------------------------------------------------------- b: DOCTYPE / internal subset
subsets = [
    '<!DOCTYPE r>',
    '<!DOCTYPE r []>',
    '<!DOCTYPE r [ ]>',
    '<!DOCTYPE r SYSTEM "r.dtd">',
    '<!DOCTYPE r PUBLIC "-//X//DTD R//EN" "http://example.com/r.dtd">',
    '<!DOCTYPE r SYSTEM "r.dtd" [<!ELEMENT r ANY>]>',
    '<!DOCTYPE r [<!ELEMENT r (#PCDATA|p)*><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p+)><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p|q)*><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r EMPTY>]>',
    '<!DOCTYPE r [<!ELEMENT r ANY>]>',
    '<!DOCTYPE r [<!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA "def">]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA #FIXED "fix">]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA #IMPLIED>]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA #REQUIRED>]>',
    '<!DOCTYPE r [<!ATTLIST p a ID #IMPLIED b IDREF #IMPLIED c IDREFS "x  y" d NMTOKEN " t " e NMTOKENS "  a   b  " f ENTITY #IMPLIED g ENTITIES #IMPLIED>]>',
    '<!DOCTYPE r [<!ATTLIST p a (x|y|z) "y">]>',
    '<!DOCTYPE r [<!NOTATION n SYSTEM "n"><!ATTLIST p a NOTATION (n) #IMPLIED>]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA "1"><!ATTLIST p a CDATA "2" b CDATA "3">]>',
    '<!DOCTYPE r [<!ATTLIST p xmlns CDATA "urn:d">]>',
    '<!DOCTYPE r [<!ATTLIST p xmlns:z CDATA "urn:z" z:a CDATA "za">]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA "x&#10;y&#9;z&#13;w">]>',
    '<!DOCTYPE r [<!ATTLIST p a NMTOKENS "x&#10;y">]>',
    '<!DOCTYPE r [<!ENTITY e "ent"><!ATTLIST p a CDATA "&e;">]>',
    '<!DOCTYPE r [<!-- comment --><?pi data?>]>',
    '<!DOCTYPE r [<!NOTATION n PUBLIC "pub"><!NOTATION m PUBLIC "pub" "sys"><!NOTATION o SYSTEM "s">]>',
    '<!DOCTYPE r [<!ENTITY u SYSTEM "u.bin" NDATA n><!NOTATION n SYSTEM "n">]>',
    '<!DOCTYPE r [<!ENTITY % p "<!ELEMENT r ANY>">%p;]>',
    '<!DOCTYPE r [<!ENTITY % p "<!ENTITY e \'from pe\'>">%p;]>',
    '<!DOCTYPE r [<!ENTITY % p "x">]>',
    '<!DOCTYPE r [<!ENTITY % ext SYSTEM "ext.dtd">%ext;]>',
    '<!DOCTYPE r [<!ENTITY % ext PUBLIC "-//X//Y" "ext.dtd">%ext;<!ENTITY e "after">]>',
    '<!DOCTYPE r [<![INCLUDE[<!ELEMENT r ANY>]]>]>',
    '<!DOCTYPE r [<!ENTITY % i "INCLUDE"><![%i;[<!ENTITY e "inc">]]>]>',
    '<!DOCTYPE r [<![IGNORE[<!ELEMENT r ANY>]]>]>',
    '<!DOCTYPE r [<!ELEMENT r ANY]>',
    '<!DOCTYPE r [<!ELEMENT>]>',
    '<!DOCTYPE r [<!ATTLIST>]>',
    '<!DOCTYPE r [<!ENTITY>]>',
    '<!DOCTYPE r [<!ENTITY e>]>',
    '<!DOCTYPE r [<!ENTITY e "unterminated>]>',
    '<!DOCTYPE r [<!FOO>]>',
    '<!DOCTYPE r [ junk ]>',
    '<!DOCTYPE r [',
    '<!DOCTYPE r',
    '<!DOCTYPE',
    '<!DOCTYPE r [<!ELEMENT r ANY>] >',
    '<!DOCTYPE r [<!ELEMENT r ANY>]',
    '<!DOCTYPE r [<!ELEMENT r ANY>]><!DOCTYPE r>',
    '<!doctype r>',
    '<!DOCTYPE r [<!ENTITY e "a"><!ENTITY e "b">]>',
    '<!DOCTYPE r [<!ENTITY lt "<">]>',
    '<!DOCTYPE r [<!ENTITY lt "&#60;">]>',
    '<!DOCTYPE r [<!ENTITY lt "&#38;#60;">]>',
    '<!DOCTYPE r [<!ENTITY amp "&#38;#38;">]>',
    '<!DOCTYPE r [<!ENTITY e "x" >  <!ELEMENT p (#PCDATA) >\n\r\n\t]>',
    '<!DOCTYPE r [%undefined;]>',
    '<!DOCTYPE r [<!ENTITY % p "<!ELEMENT r ANY>"> %p; %p;]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA #FIXED "fix">]>',
    '<!DOCTYPE r [<!ATTLIST p a (x|y) #IMPLIED>]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA "<">]>',
    '<!DOCTYPE r [<!ATTLIST p a CDATA "&lt;&amp;">]>',
    '<!DOCTYPE r [<!ELEMENT r (#PCDATA)><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p)><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p,p?)><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r ((p|q)*,s?)><!ELEMENT p (#PCDATA)>]>',
    '<!DOCTYPE r [<!ELEMENT r (p)*>]>',
    '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT r ANY>]>',
    '<!DOCTYPE r [<!ELEMENT r (p)*><!ATTLIST r xml:space (default|preserve) "preserve">]>',
]
bodies = [
    '<r><p>hello</p></r>',
    '<r>\n  <p a="v">text</p>\n  <p>more</p>\n</r>',
    '<r>\n\t<p>x</p>  <p b="1"> y </p>\n<!-- c -->\n<?pi d?>\n</r>',
    '<r>&e;</r>',
]
for i, s in enumerate(subsets):
    for j, b in enumerate(bodies):
        V(f"b{i:03d}{j}-doctype", DECL + s + b)
V("b900-doctype-nl", DECL + '\n<!DOCTYPE r [\n<!ELEMENT r (p)*>\n<!ELEMENT p (#PCDATA)>\n]>\n<r>\n<p>a</p>\r\n<p>b</p>\r</r>\n')
V("b901-doctype-after-root", '<r>x</r><!DOCTYPE r>')
V("b902-doctype-in-root", '<r><!DOCTYPE r>x</r>')
V("b903-elemonly-ref", '<!DOCTYPE r [<!ELEMENT r (p)*><!ENTITY w "  \n "><!ELEMENT p (#PCDATA)>]><r> &w; <p>t</p>&#32;<p>u</p>\n</r>')
V("b904-elemonly-cdata", '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT p (#PCDATA)>]><r> <![CDATA[ ]]> <p>t</p>  x </r>')
V("b905-elemonly-nested", '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT p (q)*><!ELEMENT q ANY>]><r>  <p>  <q>  <z> </z> </q> </p></r>')
V("b906-elemonly-ns", '<!DOCTYPE x:r [<!ELEMENT x:r (x:p)*><!ELEMENT x:p (#PCDATA)>]><x:r xmlns:x="urn:x">  <x:p>t</x:p>  </x:r>')
V("b907-elemonly-long", '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT p (#PCDATA)>]><r>' + ' ' * 9000 + '<p>t</p>' + '\n' * 9000 + '</r>')
V("b908-elemonly-mixed-ws-cr", '<!DOCTYPE r [<!ELEMENT r (p)*><!ELEMENT p (#PCDATA)>]><r>\r\n \r \t<p>t</p>\r</r>')
V("b909-empty-elem-content", '<!DOCTYPE r [<!ELEMENT r EMPTY>]><r>  </r>')

# ---------------------------------------------------------------- c: entities and limits
for n in list(range(15, 26)) + [40, 64, 100]:
    V(f"c0{n:03d}-gerefs", '<!DOCTYPE r [<!ENTITY e "x">]><r>' + '&e;' * n + '</r>')
    V(f"c1{n:03d}-amprefs", '<r>' + '&amp;' * n + '</r>')
    V(f"c2{n:03d}-attrrefs", '<!DOCTYPE r [<!ENTITY e "x">]><r a="' + '&e;' * n + '">t</r>')
    V(f"c3{n:03d}-charrefs", '<r>' + '&#65;' * n + '</r>')
    V(f"c4{n:03d}-split", '<!DOCTYPE r [<!ENTITY e "x">]><r>' + '<p>&e;</p>' * n + '</r>')
    V(f"c5{n:03d}-attrsplit", '<!DOCTYPE r [<!ENTITY e "x">]><r>' + '<p a="&e;"/>' * n + 'end</r>')
for n in range(1, 12):
    # nested: f refers to e n times; one ref to f
    V(f"c6{n:03d}-nested", '<!DOCTYPE r [<!ENTITY e "x"><!ENTITY f "' + '&e;' * n + '">]><r>&f;&f;</r>')
    V(f"c7{n:03d}-nested3", '<!DOCTYPE r [<!ENTITY e "y"><!ENTITY f "&e;&e;"><!ENTITY g "' + '&f;' * n + '">]><r>&g;</r>')
    V(f"c8{n:03d}-pe", '<!DOCTYPE r [<!ENTITY % p "<!-- -->">' + '%p;' * (n * 2) + ']><r>t</r>')
ents = [
    ('plain', '<!ENTITY e "entity text">', '<r>a&e;b</r>'),
    ('markup', '<!ENTITY e "<p>in &amp; p</p>">', '<r>a&e;b</r>'),
    ('markup-ws', '<!ENTITY e "  <p> x </p>  ">', '<r>&e;</r>'),
    ('unbalanced', '<!ENTITY e "<p>">', '<r>&e;</p></r>'),
    ('unbalanced2', '<!ENTITY e "</r>">', '<r>&e;'),
    ('recursive', '<!ENTITY e "&e;">', '<r>&e;</r>'),
    ('mutual', '<!ENTITY e "&f;"><!ENTITY f "&e;">', '<r>&e;</r>'),
    ('charref', '<!ENTITY e "&#60;p&#62;x&#60;/p&#62;">', '<r>&e;</r>'),
    ('charref-amp', '<!ENTITY e "&#38;amp;">', '<r>&e;</r>'),
    ('charref-lt', '<!ENTITY e "&#38;#60;">', '<r>&e;</r>'),
    ('undefined', '', '<r>a&nope;b</r>'),
    ('undefined-sa', '', '<r>a&nope;b</r>'),
    ('undefined-attr', '', '<r a="&nope;">t</r>'),
    ('ext', '<!ENTITY e SYSTEM "e.xml">', '<r>a&e;b</r>'),
    ('ext-pub', '<!ENTITY e PUBLIC "-//X" "e.xml">', '<r>a&e;b</r>'),
    ('ext-attr', '<!ENTITY e SYSTEM "e.xml">', '<r a="&e;">t</r>'),
    ('unparsed', '<!NOTATION n SYSTEM "n"><!ENTITY e SYSTEM "e" NDATA n>', '<r>a&e;b</r>'),
    ('newlines', '<!ENTITY e "a\nb\r\nc\rd">', '<r>&e;</r>'),
    ('newlines-attr', '<!ENTITY e "a\nb\r\nc\rd\te">', '<r x="&e;">t</r>'),
    ('charref-nl', '<!ENTITY e "a&#13;b&#10;c&#13;&#10;d&#9;e">', '<r x="&e;">&e;</r>'),
    ('cdata', '<!ENTITY e "<![CDATA[<x>]]>">', '<r>&e;</r>'),
    ('comment', '<!ENTITY e "a<!--c-->b">', '<r>&e;</r>'),
    ('pi', '<!ENTITY e "a<?p d?>b">', '<r>&e;</r>'),
    ('empty', '<!ENTITY e "">', '<r>a&e;b</r>'),
    ('lt-in-attr', '<!ENTITY e "&#60;">', '<r a="&e;">t</r>'),
    ('lt-literal-attr', '<!ENTITY e "<">', '<r a="&e;">t</r>'),
    ('quote', "<!ENTITY e 'a\"b'>", '<r a="&e;">&e;</r>'),
    ('pe-in-value', '<!ENTITY % p "pv"><!ENTITY e "a%p;b">', '<r>&e;</r>'),
    ('ws-only', '<!ENTITY e "   ">', '<r>&e;</r>'),
    ('supp', '<!ENTITY e "\U0001F600x\U00010000">', '<r>&e;&e;</r>'),
    ('in-root-name', '<!ENTITY e "r">', '<&e;>t</r>'),
    ('bad-ref', '', '<r>a&b</r>'),
    ('bad-ref2', '', '<r>a& b;</r>'),
    ('bad-ref3', '', '<r>a&;</r>'),
    ('amp-end', '', '<r>a&'),
    ('decl-after', '<!ENTITY e "x">', '<r>&f;</r>'),
    ('long', '<!ENTITY e "' + 'L' * 10000 + '">', '<r>&e;-&e;</r>'),
    ('long-lines', '<!ENTITY e "' + ('line\n' * 3000) + '">', '<r>&e;</r>'),
    ('huge', '<!ENTITY e "' + 'H' * 30000 + '">', '<r>&e;</r>'),
    ('ent-ref-in-ent-markup', '<!ENTITY a "<p>"><!ENTITY b "&a;</p>">', '<r>&b;</r>'),
]
for i, (name, decl, body) in enumerate(ents):
    sa = ' standalone="yes"' if name.endswith('-sa') else ''
    V(f"c9{i:03d}-ent-{name}", f'<?xml version="1.0"{sa}?><!DOCTYPE r [{decl}]>{body}')
    if name not in ('huge', 'long', 'long-lines'):
        V(f"c9{i:03d}-ext-{name}", f'<?xml version="1.0"{sa}?><!DOCTYPE r SYSTEM "x.dtd" [{decl}]>{body}')
V("c9900-ext-dtd-undefined", '<!DOCTYPE r SYSTEM "x.dtd"><r>a&nope;b</r>')
V("c9901-pe-ext-undefined", '<!DOCTYPE r [<!ENTITY % x SYSTEM "x.dtd">%x;]><r>a&nope;b</r>')
V("c9902-sa-ext-undefined", '<?xml version="1.0" standalone="yes"?><!DOCTYPE r SYSTEM "x.dtd"><r>a&nope;b</r>')
V("c9903-amp-mix", '<!DOCTYPE r [<!ENTITY e "x">]><r>' + ('&e;&amp;&lt;&gt;&quot;&apos;' * 5) + '</r>')
V("c9904-mixed-limit", '<!DOCTYPE r [<!ENTITY e "x">]><r a="&e;&e;&e;&e;&e;">' + '&e;' * 16 + '</r>')
V("c9905-default-attr-ent", '<!DOCTYPE r [<!ENTITY e "x"><!ATTLIST p a CDATA "&e;&e;">]><r>' + '<p/>' * 15 + 'end</r>')
V("c9906-default-attr-ent2", '<!DOCTYPE r [<!ENTITY e "x"><!ATTLIST p a CDATA "&e;">]><r>' + '<p/>' * 25 + 'end</r>')

# ---------------------------------------------------------------- d: CDATA
cds = ['<![CDATA[x]]>', '<![CDATA[]]>', '<![CDATA[<p>&amp;</p>]]>', '<![CDATA[]]]]>', '<![CDATA[]]]>', '<![CDATA[a]b]]c]]]>',
       '<![CDATA[\r\n\r\n]]>', '<![CDATA[a\rb\r\nc\nd]]>', '<![CDATA[x', '<![CDATA[x]]', '<![CDATA[x]', '<![cdata[x]]>', '<![CDATA [x]]>',
       '<![CDATA[' + 'C' * 9000 + ']]>', '<![CDATA[' + ('cd\n' * 4000) + ']]>', '<![CDATA[' + ']' * 50 + ']]>', '<![CDATA[\U0001F600]]>',
       '<![CDATA[a]]><![CDATA[b]]>', 'pre<![CDATA[mid]]>post', '<![CDATA[\x01]]>', '<![CDATA[\x85 ]]>', ']]>', 'a]]>b', 'a]]b', 'a]b', ']]]>',
       '<![CDATA[' + ']' * 8300 + ']]>', '<![CDATA[' + 'x' * 8190 + ']]]]>', '<![CDATA[]]>]]>']
for i, c in enumerate(cds):
    V(f"d{i:03d}-cdata", '<r>' + c + '</r>')
    V(f"d{i:03d}-cdata-ws", '<r>\n ' + c + ' \n</r>')
V("d900-cdata-outside", '<![CDATA[x]]><r/>')
V("d901-cdata-after", '<r/><![CDATA[x]]>')

# ---------------------------------------------------------------- e: char refs
refs = ['&#65;', '&#x41;', '&#X41;', '&#x0041;', '&#0;', '&#x0;', '&#1;', '&#8;', '&#9;', '&#10;', '&#13;', '&#x1F;', '&#32;', '&#x7F;', '&#x80;', '&#x85;',
        '&#x9F;', '&#xA0;', '&#xD7FF;', '&#xD800;', '&#xDBFF;', '&#xDC00;', '&#xDFFF;', '&#xE000;', '&#xFFFD;', '&#xFFFE;', '&#xFFFF;', '&#x10000;',
        '&#x1F600;', '&#x10FFFF;', '&#x110000;', '&#xFFFFFFFF;', '&#99999999999;', '&#;', '&#x;', '&#a;', '&#x4G;', '&#65', '&#x41', '&# 65;',
        '&#-1;', '&#00000000065;', '&#x0000000000000041;', '&#55357;&#56832;', '&#13;&#10;', '&#2147483648;', '&#x80000000;', '&#4294967361;']
for i, r in enumerate(refs):
    V(f"e{i:03d}-charref", '<r>a' + r + 'b</r>')
    V(f"e{i:03d}-charref-attr", '<r x="a' + r + 'b">t</r>')
V("e900-refs-run", '<r>' + ''.join(f'&#{c};' for c in range(32, 300)) + '</r>')
V("e901-refs-supp-run", '<r>' + ''.join(f'&#x{c:x};' for c in range(0x1F600, 0x1F650)) + '</r>')
V("e902-pre", '<r>&lt;&gt;&amp;&quot;&apos;</r>')
V("e903-pre-attr", '<r a="&lt;&gt;&amp;&quot;&apos;">t</r>')
V("e904-pre-case", '<r>&LT;</r>')

# ---------------------------------------------------------------- f: attributes
atts = ['a="v"', "a='v'", 'a = "v"', 'a="v\tw\nx\ry\r\nz"', 'a="  lead  trail  "', 'a="&#9;&#10;&#13;&#32;"', 'a="<"', 'a="a>b"', 'a=v',
        'a="v', 'a="v" a="w"', 'a="v"b="w"', 'a', 'a=', '="v"', 'a="v" /', 'a="&amp;&lt;"', 'a="\U0001F600"', 'a="x\x01"', 'a="x\x85 "',
        'a="' + 'v' * 9000 + '"', 'a="' + ('w\n' * 5000) + '"', 'a="' + '&#x1F600;' * 100 + '"', 'xml:lang="en"', 'xml:space="preserve"',
        'xml:foo="1"', 'xmlns="urn:a"', 'xmlns:p="urn:p" p:a="1"', 'p:a="1"', 'xmlns:p="urn:p" p:a="1" a="2"', 'xmlns:p="urn:x" xmlns:q="urn:x" p:a="1" q:a="2"',
        'a="1" b="2" c="3" d="4" e="5"', ':a="1"', 'a:="1"', 'a:b:c="1"', 'xmlns:="x"', 'xmlns:p=""', 'xmlns:xml="http://www.w3.org/XML/1998/namespace"',
        'xmlns:xml="urn:other"', 'xmlns:xmlns="urn:x"', 'xmlns:p="http://www.w3.org/2000/xmlns/"', 'xmlns="http://www.w3.org/XML/1998/namespace"',
        'xmlns="http://www.w3.org/2000/xmlns/"', 'a="\'"', "a='\"'", 'a="\x00"', 'a="]]>"']
for i, a in enumerate(atts):
    V(f"f{i:03d}-attr", '<r ' + a + '>t<p ' + a + '/></r>')
for n in [9999, 10000, 10001]:
    V(f"f9{n}-many-attrs", '<r ' + ' '.join(f'a{k}="1"' for k in range(n)) + '>t</r>')
V("f9100-many-attrs-ns", '<r xmlns:p="urn:p" ' + ' '.join(f'p:a{k}="1"' for k in range(300)) + '>t</r>')

# ---------------------------------------------------------------- g: namespaces
nss = [
    '<r xmlns="urn:d"><p>t</p></r>', '<x:r xmlns:x="urn:x"><x:p>t</x:p></x:r>', '<x:r><x:p>t</x:p></x:r>', '<r><x:p xmlns:x="urn:x">t</x:p><x:q>u</x:q></r>',
    '<r xmlns:x="urn:x"><p xmlns:x="urn:y"><x:q>t</x:q></p></r>', '<r xmlns="urn:d"><p xmlns="">t</p></r>', '<xml:r>t</xml:r>', '<xmlns:r>t</xmlns:r>',
    '<x:r xmlns:x="">t</x:r>', '<r:>t</r:>', '<:r>t</:r>', '<a:b:c xmlns:a="u">t</a:b:c>', '<x:r xmlns:x="urn:x">t</y:r>', '<x:r xmlns:x="urn:x">t</r>',
    '<r xmlns:a="u" xmlns:b="u"><p a:x="1" b:x="2">t</p></r>', '<r xmlns:a="u"><p a:x="1" a:x="2">t</p></r>', '<r xmlns="urn:d" xmlns="urn:e">t</r>',
    '<dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">T</dc:title>', '<r xmlns:p="urn:p"><p:a/><p:a></p:a></r>', '<r xmlns:p="urn:p" xmlns:p="urn:q">t</r>',
    '<r xmlns:p="urn:p">' + '<p:q xmlns:p="urn:z">' * 30 + 'deep' + '</p:q>' * 30 + '</r>', '<r xmlns:é="urn:e"><é:p>t</é:p></r>',
    '<r xmlns:x="urn:x" x:="1">t</r>', '<r xmlns:1x="urn:x">t</r>', '<r xmlns:x="urn:x"><x:1p>t</x:1p></r>',
]
for i, n in enumerate(nss):
    V(f"g{i:03d}-ns", n)

# ---------------------------------------------------------------- h: line endings
texts = ['a\nb', 'a\rb', 'a\r\nb', 'a\n\rb', 'a\r\r\nb', '\n\nab', '\r\rab', '\r\n\r\nab', 'ab\n\n', 'ab\r\r', 'ab\r\n\r\n', '\r', '\n', '\r\n',
         'a \n b \r c \r\n d', 'x' + '\r\n' * 100, '\n' * 300 + 'y', '\r' * 300 + 'y', ('ab\r' * 200), ('\r\n' + ' ' * 3) * 100]
for i, t in enumerate(texts):
    V(f"h{i:03d}-eol", '<r>' + t + '</r>')
    V(f"h{i:03d}-eol-attr", '<r a="' + t + '">t</r>')
    V(f"h{i:03d}-eol-pi", '<r><?pi ' + t + '?>' + t + '</r>')
# CR/LF at buffer boundaries, padding with a comment so the output stays small
for off in range(8186, 8198):
    for k, t in enumerate(['\r\n', '\r', '\n\n', '\r\r\n']):
        pre = '<r><!--'
        pad = 'c' * (off - len(pre) - 3)
        V(f"h9{off}{k}-eolbuf", pre + pad + '-->' + 'ab' + t + 'cd' + t + '</r>')
for off in range(8190, 8194):
    V(f"h8{off}-eolbuf-text", '<r>' + 'x' * (off - 3) + '\r\nend</r>')
    V(f"h8{off}-eolbuf-text2", '<r>' + 'x' * (off - 3) + '\r\r\n\nend</r>')

# ---------------------------------------------------------------- i: document structure
structs = ['<r/>', '<r>  </r>', ' <r/> ', '\n\n<r>t</r>\n\n', 'text<r/>', '<r/>text', '<r/><r/>', '<r/>  <!-- c --> <?pi?> ', '<!-- c --><r>t</r>',
           '<?pi before?><r>t</r><?pi after?>', '<r><!-- a -- b --></r>', '<r><!-- a ---></r>', '<r><!----></r>', '<r><!-</r>', '<r><!--x</r>', '<r><?xml x?></r>',
           '<r><?XmL x?></r>', '<r><?p?></r>', '<r><? p?></r>', '<r><?p x</r>', '<r><?p x?</r>', '<r><?pi \x01?></r>', '<r><!-- \x01 --></r>', '<r></r >',
           '<r ></r>', '< r></r>', '<r></ r>', '<r>t</R>', '<r><p></r></p>', '<r><p>', '<r>t', '</r>', '<r/></r>', '<r><p/><p/><p/></r>',
           '<r>a<b>c</b>d<e/>f</r>', '<r>\x00</r>', '<r>\x0b</r>', '<r>\x01</r>', '<r>\x1f</r>', '<r>￾</r>', '<r>￿</r>', '<r>�</r>',
           '<1r/>', '<r-1.x_y/>', '<-r/>', '<.r/>', '<·r/>', '<r·/>', '<̀r/>', '<\U00010000/>', '<r\U00010000/>', '<中文>t</中文>']
for i, s in enumerate(structs):
    V(f"i{i:03d}-struct", s.encode("utf-8", "surrogatepass"))
for d in [97, 98, 99, 100, 101, 150]:
    V(f"i9{d:03d}-depth", '<r>' + '<p>' * d + 'deep' + '</p>' * d + '</r>')
V("i9900-many-elems", '<r>' + '<p>e</p>' * 5000 + '</r>')
V("i9901-many-empty", '<r>' + '<p/>' * 20000 + 'end</r>')

# ---------------------------------------------------------------- j: supplementary characters at boundaries
S = '\U0001F600'
for off in list(range(55, 75)) + list(range(8184, 8198)) + [16383, 16384, 16385]:
    # literal surrogate pair at UTF-16 offset `off` in the document, in content
    pre = DECL + '<r>'
    n = off - len(pre)
    if off < 100 or off in (8190, 8191, 8192):
        V(f"j0{off:05d}-supp-text", pre + 'x' * n + S + 'y' + S + '</r>')
    # same, the text run before comes after a comment pad (small output)
    pre2 = DECL + '<r><!--'
    m = off - len(pre2) - 4
    if m > 0:
        V(f"j1{off:05d}-supp-pad", pre2 + 'c' * m + '-->' + 'a' + S + S + 'b</r>')
        V(f"j2{off:05d}-supp-attr", DECL + '<r a="' + 'v' * (off - len(DECL) - 6) + S + '">t</r>')
        V(f"j3{off:05d}-supp-name", DECL + '<r><!--' + 'c' * m + '--><' + 'n' + '\U00010000' * 3 + '>t</n' + '\U00010000' * 3 + '></r>')
for off in range(8186, 8196):
    pad = '<r><!--' + 'c' * (off - 8 - 10) + '-->'
    if off in (8190, 8191, 8192):
        V(f"j4{off:05d}-supp-noDecl", '<r>' + 'x' * (off - 3) + S + '</r>')
    V(f"j7{off:05d}-supp-noDecl-pad", pad + 'xxxxxxxx' + S + '</r>')
    V(f"j5{off:05d}-supp-cdata", pad + '<![CDATA[' + 'x' + S + ']]></r>')
    V(f"j6{off:05d}-supp-ref", pad + 'xxxxxxxx' + '&#x1F600;' + '</r>')
V("j9000-supp-many", '<r>' + S * 9000 + '</r>')
V("j9001-supp-many-mixed", '<r>' + ('a' + S) * 6000 + '</r>')

# ---------------------------------------------------------------- k: long text runs
def run(n, seed, chars):
    rr = random.Random(seed)
    return ''.join(rr.choice(chars) for _ in range(n))
for i, n in enumerate([8191, 8192, 8193, 16384, 40000]):
    V(f"k0{i:02d}-run", '<r>' + 'L' * n + '</r>')
    if n < 9000:
        V(f"k1{i:02d}-run-decl", DECL + '<r>' + 'L' * n + '</r>')
for i, (n, chars) in enumerate([(9000, 'abc \n'), (9000, 'ab\r\n'), (9000, 'ab]'), (9000, 'ab&'), (9000, 'ab<>'), (8500, 'aé€\U0001F600'),
                                 (8500, 'a]]>'), (8500, 'a\r'), (8500, ' \t\n')]):
    t = run(n, 100 + i, chars)
    t = t.replace('&', '&amp;').replace('<', '&lt;').replace(']]>', ']]&gt;')
    V(f"k2{i:02d}-runmix", '<r>' + t + '</r>')
for off in range(8186, 8198):
    for k, c in enumerate(['&amp;', '<b/>', ']]&gt;', '\n', ']', '&#65;', '<![CDATA[c]]>', '<!--c-->', '\r\n', ']]', '&e;']):
        dt = '<!DOCTYPE r [<!ENTITY e "ent">]>' if c == '&e;' else ''
        pad = dt + '<r><!--' + 'c' * (off - len(dt) - 16 - 10) + '-->'
        V(f"k3{off}{k:02d}-runat", pad + 'x' * 16 + c + 'tail</r>')
        if off == 8191 and k < 6:
            V(f"k4{off}{k:02d}-runat-full", '<r>' + 'x' * (off - 3) + c + 'tail</r>')
V("k9000-run-30k", '<r>' + run(30000, 7, 'abcdefgh ') + '</r>')

# ---------------------------------------------------------------- l: long names
for n in [999, 1000, 1001, 8200]:
    V(f"l0{n:05d}-name", '<r><' + 'n' * n + '>t</' + 'n' * n + '></r>')
    V(f"l1{n:05d}-attrname", '<r ' + 'a' * n + '="v">t</r>')
    V(f"l2{n:05d}-prefix", '<r xmlns:' + 'p' * n + '="u"><' + 'p' * n + ':q>t</' + 'p' * n + ':q></r>')
    V(f"l3{n:05d}-entname", '<!DOCTYPE r [<!ENTITY ' + 'e' * n + ' "x">]><r>&' + 'e' * n + ';</r>')
    V(f"l4{n:05d}-piname", '<r><?' + 'p' * n + ' d?>t</r>')
for off in range(8186, 8196):
    pre = '<r><!--'
    m = off - len(pre) - 3
    V(f"l5{off}-name-at-buf", pre + 'c' * m + '--><elem attr="v">t</elem></r>')
    V(f"l6{off}-qname-at-buf", '<r xmlns:pp="u"><!--' + 'c' * (off - 20 - 3) + '--><pp:elem pp:at="v">t</pp:elem></r>')
    V(f"l7{off}-endtag-at-buf", '<root><!--' + 'c' * (off - 10 - 3 - 6) + '-->t</root>')

# ---------------------------------------------------------------- m: control characters
for c in list(range(0, 32)) + list(range(0x7f, 0xa1)):
    ch = chr(c)
    V(f"m{c:03d}-ctrl", ('<r>a' + ch + 'b</r>').encode("utf-8"))
for c in [0xD7FF, 0xE000, 0xFFFD, 0xFDD0, 0xFFFE, 0xFFFF]:
    V(f"m9{c:05x}-bmp", ('<r>a' + chr(c) + 'b</r>').encode("utf-8"))

# ---------------------------------------------------------------- n: encodings
SAMPLES = {
    'latin': 'héllo wörld ©',
    'euro': 'price € 5 “quoted”',
    'cyr': 'привет мир',
    'jp': '日本語テキスト',
    'zh': '中文文本',
    'tw': '繁體中文',
    'ce': 'žščř Łódź',
}
encs = [
    ('ISO-8859-1', 'latin1', 'latin'), ('iso-8859-1', 'latin1', 'latin'), ('Latin1', 'latin1', 'latin'), ('ISO_8859-1', 'latin1', 'latin'),
    ('ISO-8859-2', 'iso8859_2', 'ce'), ('ISO-8859-15', 'iso8859_15', 'euro'), ('windows-1252', 'cp1252', 'euro'), ('Cp1252', 'cp1252', 'euro'),
    ('windows-1251', 'cp1251', 'cyr'), ('KOI8-R', 'koi8_r', 'cyr'), ('Shift_JIS', 'shift_jis', 'jp'), ('SJIS', 'shift_jis', 'jp'),
    ('EUC-JP', 'euc_jp', 'jp'), ('GBK', 'gbk', 'zh'), ('GB2312', 'gb2312', 'zh'), ('Big5', 'big5', 'tw'), ('US-ASCII', 'ascii', None),
    ('ASCII', 'ascii', None), ('utf8', 'utf-8', 'jp'), ('UTF8', 'utf-8', 'jp'), ('ISO-2022-JP', 'iso2022_jp', 'jp'), ('x-unknown', 'utf-8', 'latin'),
    ('bogus enc', 'utf-8', 'latin'), ('IBM037', 'cp037', None), ('EBCDIC-CP-US', 'cp037', None), ('cp1250', 'cp1250', 'ce'), ('windows-1250', 'cp1250', 'ce'),
    ('UTF-16', 'utf-8', 'latin'), ('UTF-16BE', 'utf-8', 'latin'), ('ISO-10646-UCS-2', 'utf-8', 'latin'), ('UTF-32', 'utf-8', 'latin'),
    ('Windows-31J', 'cp932', 'jp'), ('EUC-KR', 'euc_kr', None), ('TIS-620', 'tis_620', None), ('ISO-8859-5', 'iso8859_5', 'cyr'),
    ('ISO-8859-7', 'iso8859_7', None), ('MacRoman', 'mac_roman', 'latin'), ('x-MacRoman', 'mac_roman', 'latin'), ('IBM437', 'cp437', 'latin'),
    ('CP850', 'cp850', 'latin'), ('ISO8859_1', 'latin1', 'latin'), ('8859_1', 'latin1', 'latin'), ('UTF_8', 'utf-8', 'latin'), ('ascii7', 'ascii', None),
]
for i, (label, codec, sample) in enumerate(encs):
    text = SAMPLES.get(sample, 'plain ascii text') if sample else 'plain ascii text'
    doc = f'<?xml version="1.0" encoding="{label}"?><r a="{text}">{text}</r>'
    try:
        data = doc.encode(codec)
    except Exception:
        data = doc.encode('utf-8')
    V(f"n0{i:03d}-enc", data)
    # high bytes in a declared single-byte/ascii doc
    V(f"n1{i:03d}-enc-high", f'<?xml version="1.0" encoding="{label}"?><r>'.encode('ascii') + bytes(range(0x80, 0x100)) + b'</r>')
# raw ascii decl with high bytes, malformed UTF-8
bad8 = [b'\x80', b'\xbf', b'\xc0\x80', b'\xc1\xbf', b'\xc2', b'\xc2\x41', b'\xe0\x80\x80', b'\xe0\xa0', b'\xed\xa0\x80', b'\xed\xbf\xbf', b'\xef\xbf\xbe',
        b'\xef\xbf\xbf', b'\xf0\x80\x80\x80', b'\xf0\x90\x80', b'\xf0\x9f\x98\x80', b'\xf4\x8f\xbf\xbf', b'\xf4\x90\x80\x80', b'\xf5\x80\x80\x80',
        b'\xf8\x88\x80\x80\x80', b'\xfe', b'\xff', b'\xe2\x82', b'\xe2\x28\xa1', b'\xf0\x28\x8c\xbc', b'\xc3\xa9\xc3', b'\xf0\x9f\x98']
for i, b in enumerate(bad8):
    V(f"n2{i:03d}-utf8bad", b'<r>a' + b + b'b</r>')
    V(f"n3{i:03d}-utf8bad-end", b'<r>a</r>' + b)
    V(f"n4{i:03d}-utf8bad-eof", b'<r>a' + b)
    V(f"n5{i:03d}-utf8bad-attr", b'<r x="' + b + b'">t</r>')
    V(f"n6{i:03d}-utf8bad-decl", b'<?xml version="1.0" encoding="UTF-8"?><r>a' + b + b'b</r>')
    V(f"n7{i:03d}-utf8bad-buf", b'<r><!--' + b'c' * 8180 + b'-->' + b'x' * 3 + b + b'</r>')
# UTF-16 / UCS-4
body16 = '<r a="é">héllo \U0001F600 中</r>'
for i, (bom, codec, decl) in enumerate([
        (b'\xfe\xff', 'utf-16-be', ''), (b'\xff\xfe', 'utf-16-le', ''), (b'', 'utf-16-be', '<?xml version="1.0" encoding="UTF-16"?>'),
        (b'', 'utf-16-le', '<?xml version="1.0" encoding="UTF-16"?>'), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="UTF-16"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="UTF-16"?>'), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="UTF-16BE"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="UTF-16LE"?>'), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="UTF-16LE"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="UTF-16BE"?>'), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="UTF-8"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="ISO-8859-1"?>'), (b'', 'utf-16-be', '<?xml version="1.0" encoding="UTF-16BE"?>'),
        (b'', 'utf-16-le', '<?xml version="1.0" encoding="UTF-16LE"?>'), (b'', 'utf-16-be', '<?xml version="1.0"?>'), (b'', 'utf-16-le', '<?xml version="1.0"?>'),
        (b'', 'utf-16-be', ''), (b'', 'utf-16-le', ''), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="ISO-10646-UCS-2"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="ISO-10646-UCS-4"?>'), (b'\xfe\xff', 'utf-16-be', '<?xml version="1.0" encoding="utf-16"?>'),
        (b'\xff\xfe', 'utf-16-le', '<?xml version="1.0" encoding="UTF-32"?>'),
        (b'', 'utf-32-be', '<?xml version="1.0" encoding="UCS-4"?>'), (b'', 'utf-32-le', '<?xml version="1.0" encoding="UCS-4"?>'),
        (b'\x00\x00\xfe\xff', 'utf-32-be', ''), (b'\xff\xfe\x00\x00', 'utf-32-le', ''), (b'', 'utf-32-be', '<?xml version="1.0" encoding="ISO-10646-UCS-4"?>'),
        (b'', 'utf-32-le', '<?xml version="1.0" encoding="ISO-10646-UCS-4"?>'), (b'', 'utf-32-be', '<?xml version="1.0" encoding="UTF-32"?>'),
        (b'', 'utf-32-le', '<?xml version="1.0" encoding="UTF-32LE"?>'), (b'', 'utf-32-be', '<?xml version="1.0"?>')]):
    data = bom + (decl + body16).encode(codec)
    V(f"n8{i:03d}-wide", data)
    V(f"n8{i:03d}-wide-odd", data + b'\x00')
    V(f"n8{i:03d}-wide-trunc", data[:-3])
    if i % 4 == 0:
        V(f"n8{i:03d}-wide-long", bom + (decl + '<r>' + ('wé\U0001F600\r\n' * 1700) + '</r>').encode(codec))
# unusual UCS-4 orders: 2143 and 3412 (from UTF-32BE bytes)
def reorder(data, order):
    out = bytearray()
    for k in range(0, len(data) - len(data) % 4, 4):
        q = data[k:k + 4]
        out += bytes(q[int(o) - 1] for o in order)
    return bytes(out)
for order in ['2143', '3412']:
    be = ('<?xml version="1.0" encoding="UCS-4"?><r>ucs</r>').encode('utf-32-be')
    V(f"n9{order}-ucs4", reorder(be, order))
    V(f"n9{order}-ucs4-bom", reorder(b'\x00\x00\xfe\xff' + be, order))
# unpaired surrogates in UTF-16
V("n9500-u16-lone-high", b'\xfe\xff' + '<r>a'.encode('utf-16-be') + b'\xd8\x3d' + 'b</r>'.encode('utf-16-be'))
V("n9501-u16-lone-low", b'\xfe\xff' + '<r>a'.encode('utf-16-be') + b'\xde\x00' + 'b</r>'.encode('utf-16-be'))
V("n9502-u16-lone-high-le", b'\xff\xfe' + '<r>a'.encode('utf-16-le') + b'\x3d\xd8' + 'b</r>'.encode('utf-16-le'))
V("n9503-u16-high-eof", b'\xfe\xff' + '<r>a</r>'.encode('utf-16-be') + b'\xd8\x3d')
# EBCDIC
V("n9600-ebcdic", '<?xml version="1.0" encoding="IBM037"?><r>ebcdic text</r>'.encode('cp037'))
V("n9601-ebcdic-noenc", '<?xml version="1.0"?><r>ebcdic text</r>'.encode('cp037'))
V("n9602-ebcdic-1047", '<?xml version="1.0" encoding="IBM1047"?><r>ebcdic text</r>'.encode('cp037'))
V("n9603-ebcdic-500", '<?xml version="1.0" encoding="IBM500"?><r>ebcdic text</r>'.encode('cp500'))
V("n9604-ebcdic-bad", '<?xml version="1.0" encoding="UTF-8"?><r>ebcdic text</r>'.encode('cp037'))
# BOM / decl conflicts
V("n9700-bom8-latin1", b'\xef\xbb\xbf<?xml version="1.0" encoding="ISO-8859-1"?><r>\xc3\xa9</r>')
V("n9701-bom8-utf16", b'\xef\xbb\xbf<?xml version="1.0" encoding="UTF-16"?><r>x</r>')
V("n9702-latin1-long", ('<?xml version="1.0" encoding="ISO-8859-1"?><r>' + 'héllo ' * 1400 + '</r>').encode('latin1'))
V("n9703-sjis-long", ('<?xml version="1.0" encoding="Shift_JIS"?><r>' + '日本語\r\n' * 1700 + '</r>').encode('shift_jis'))
V("n9704-ascii-long", ('<?xml version="1.0" encoding="US-ASCII"?><r>' + 'ascii text\n' * 1000 + '</r>').encode('ascii') + b'\x80</r>')
V("n9705-latin1-decl-after64", ('<?xml version="1.0"                                                         encoding="ISO-8859-1"?><r>é</r>').encode('latin1'))
V("n9706-latin1-sp", ('<?xml version="1.0" encoding="ISO-8859-1"?><r>' + ' ÿ\u0080' + '</r>').encode('latin1'))
V("n9707-enc-content-encoding", '<r>with Content-Encoding</r>', encoding='ISO-8859-1')
V("n9708-enc-content-encoding-latin1", b'<r>caf\xe9</r>', encoding='ISO-8859-1')
V("n9709-cp1252-undef", ('<?xml version="1.0" encoding="windows-1252"?><r>').encode() + b'\x81\x8d\x8f\x90\x9d\x80</r>')
V("n9710-utf16-nobom-ascii", '<r>no decl utf16</r>'.encode('utf-16-be'))
V("n9711-utf16le-nobom-ascii", '<r>no decl utf16</r>'.encode('utf-16-le'))

# JDK decoders behind InputStreamReader: characters split across the StreamDecoder's 8192-byte
# reads, malformed and unmappable input at those boundaries and at the end, EBCDIC through
# XMLEntityManager's BufferedReader (with and without a declaration that swaps the reader).
def jdecl(enc):
    return f'<?xml version="1.0" encoding="{enc}"?>'
for k in range(4):
    pad = ' ' * k
    V(f"n9800-jdk-sjis-{k}", (jdecl("Shift_JIS") + '<r>' + pad + 'あ日' * 2100 + '</r>').encode('shift_jis'))
    V(f"n9801-jdk-eucjp-{k}", jdecl("EUC-JP").encode() + b'<r>' + pad.encode() + b'\x8f\xb0\xa1\xa4\xa2\x8e\xb1' * 1200 + b'</r>')
    V(f"n9802-jdk-gbk-bad-{k}", jdecl("GBK").encode() + b'<r>' + pad.encode() + '中文'.encode('gbk') * 2046 + b'\x81\x20\xff\x80' + b'x' * 10 + b'</r>')
    V(f"n9803-jdk-big5-{k}", jdecl("Big5").encode() + b'<r>' + pad.encode() + '中文'.encode('big5') * 2047 + b'\xa4\x20</r>\xa4')
    V(f"n9804-jdk-utf16-{k}", jdecl("UTF-16").encode() + ('<r>' + pad + 'a\U0001F600' * 1400 + '</r>').encode('utf-16-be'))
    V(f"n9805-jdk-utf32-{k}", jdecl("UTF-32").encode() + ('<r>' + pad + 'b\U0001F600é' * 700 + '</r>').encode('utf-32-be'))
    V(f"n9806-jdk-ebcdic-long-{k}", ('<?xml version="1.0"?><r>' + pad + 'ebcdic text\n' * 800 + '</r>').encode('cp037'))
    V(f"n9807-jdk-ebcdic-decl-{k}", ('<?xml version="1.0" encoding="ebcdic-cp-us"?><r>' + pad + 'déclared ' * 1000 + '</r>').encode('cp037'))
    V(f"n9808-jdk-iso2022jp-{k}", jdecl("ISO-2022-JP").encode() + b'<r>' + pad.encode() + (b'\x1b$B$"F|\x1b(Bab\x1b(J\\~\x1b(I12\x1b(B\x0e45\x0f') * 500 + b'</r>')
    V(f"n9809-jdk-utf8name-bad-{k}", jdecl("UTF8").encode() + b'<r>' + pad.encode() + 'é€'.encode() * 1638 + b'\xe2\x82' + b'\xf0\x9f' + b'</r>')
V("n9810-jdk-sjis-trunc", (jdecl("Shift_JIS") + '<r>日本</r>').encode('shift_jis') + b'\x93')
V("n9811-jdk-eucjp-bad", jdecl("EUC-JP").encode() + b'<r>\x8e\x41\x8f\xa1\x8e\xff\xfe\xa1\xa1</r>')
V("n9812-jdk-utf32-bad", jdecl("UTF-32").encode() + ('<r>x').encode('utf-32-be') + b'\x00\x11\x00\x00' + ('</r>').encode('utf-32-be') + b'\x00\x00')
V("n9813-jdk-utf16-lone", jdecl("UTF-16").encode() + ('<r>').encode('utf-16-be') + b'\xd8\x3d\x00\x41\xdc\x00' + ('</r>').encode('utf-16-be') + b'\x00')
V("n9814-jdk-iso2022jp-bad", jdecl("ISO-2022-JP").encode() + b'<r>\x1b(Zx\x1b$Ax\x1bQ\x1b$B\x7f\x7f\x1b(I\x7e\xa0</r>')
V("n9815-jdk-ms932", jdecl("windows-31j").encode() + b'<r>' + '①ｱ'.encode('cp932') * 2730 + b'\x81\x20\x85\x40</r>')
V("n9816-jdk-euckr", jdecl("EUC-KR").encode() + b'<r>' + '한국'.encode('euc-kr') * 2047 + b'\xa1</r>\xc7')
V("n9817-jdk-ebcdic-1047-long", '<?xml version="1.0" encoding="IBM1047"?><r>'.encode('cp037') + (b'\xad' + 'x'.encode('cp037') + b'\xbd\x5f\xb0\x40') * 2000 + '</r>'.encode('cp037'))

# XML 1.1 (XML11EntityScanner, XML11NSDocumentScannerImpl, XML11DTDScannerImpl): NEL and LSEP
# line ends, XML 1.1 names (supplementary characters as surrogate pairs), attribute value
# normalization, prefix undeclaring, control characters, and each at the 8192-char buffer end.
V11 = '<?xml version="1.1"?>'
V("a9900-v11-nel-text", V11 + '<r>a\x85b\u2028c\r\x85d\r\u2028e\r\n\x85f</r>')
V("a9901-v11-attr-ws", V11 + '<r a="x\ty\nz\x85w\u2028v &#9;&#10;u" b="plain"><s c=" \x85 "/>t</r>')
V("a9902-v11-supp-names", V11 + '<\U00010000:x xmlns:\U00010000="urn:a" \U00010000:b="1" c\U00010001="2">t\U00010002</\U00010000:x>')
V("a9903-v11-supp-name-bad", V11 + '<r\U000F0000>t</r\U000F0000>')
V("a9904-v11-undeclare-unbound", V11 + '<r xmlns:p="urn:p"><p:a><s xmlns:p=""><p:b/></s></p:a></r>')
V("a9905-v11-undeclare", V11 + '<r xmlns:p="urn:p"><s xmlns:p="">in</s><p:t>out</p:t></r>')
V("a9906-v11-ctrl-refs", V11 + '<r a="&#1;&#x1F;">a&#1;b&#x1F;c&#x7F;d&#x9F;e&#0;</r>')
V("a9907-v11-comment-pi", V11 + '<!-- a\x85b\r\x85c\u2028d --><?pi a\u2028b\r\x85c?><r><!--x\x85y--><?q z\x85?>t</r>')
V("a9908-v11-dtd", V11 + '<!DOCTYPE r [<!ATTLIST r a CDATA "x\ty\nz\x85w" b NMTOKENS " p\tq "><!ENTITY e "v&#x2028;w\tx">]><r c="1\t2">&e;</r>')
V("a9909-v11-pubid", V11 + '<!DOCTYPE r PUBLIC "a\x85b\u2028c  d" "u"><r>t</r>')
V("a9910-v11-dup-ns", V11 + '<r xmlns:a="urn:x" xmlns:b="urn:x" a:c="1" b:c="2"/>')
V("a9911-v11-dup-attr", V11 + '<r c="1" c="2"/>')
V("a9912-v11-default-ns", V11 + '<r xmlns=""><a xmlns="urn:a"><b xmlns="">t</b></a></r>')
V("a9913-v11-grammar-undeclare", V11 + '<!DOCTYPE r [<!ELEMENT r ANY>]><r xmlns:p="urn:p"><p:a xmlns:p="">t</p:a></r>')
V("a9914-v11-grammar-empty-prefix", V11 + '<!DOCTYPE r [<!ELEMENT r ANY>]><r xmlns:p="">t</r>')
V("a9915-v11-nmtoken", V11 + '<!DOCTYPE r [<!ATTLIST r a (x|\U00010000y|\u0300z) "x">]><r>t</r>')
V("a9916-v11-cdata", V11 + '<r><![CDATA[a\x85b]]]]><![CDATA[]]]>x\u2028]]>]]x</r>')
V("a9917-v11-utf16", (V11.replace('1.1"', '1.1" encoding="UTF-16"') + '<r>a\x85b\u2028c</r>').encode('utf-16'))
V("a9918-v11-c1-attr", V11 + '<r a="x\x80y"/>')
V("a9919-v11-c1-pi", V11 + '<r><?p a\x81?></r>')
V("a9920-v11-entity-attr", V11 + '<!DOCTYPE r [<!ENTITY e "a&#9;b&#x85;c\td">]><r a="x&e;y&#10;z\tw">t</r>')
V("a9921-v11-tag-spaces", V11 + '<r\x85a="1"\u2028b="2"\r\x85>t</r\x85>\u2028')
V("a9922-v11-decl-lsep", '<?xml version="1.1"\u2028encoding="UTF-8"?><r>t</r>')
V("a9923-v11-internal-nel", V11 + '<!DOCTYPE r [<!ENTITY e "a\x85b">]><r>&e;</r>')
V("a9924-v11-bad-qname", V11 + '<a:\U00010000b xmlns:a="urn:a"/>')
V("a9925-v11-colon-end", V11 + '<a: xmlns:a="urn:a"/>')
V("a9926-v11-xml-prefix", V11 + '<r xmlns:xml="http://www.w3.org/XML/1998/namespace" xml:lang="en">t</r>')
V("a9927-v11-xmlns-bind", V11 + '<r xmlns:x="http://www.w3.org/2000/xmlns/"/>')
V("a9928-v11-sysid-nel", V11 + '<!DOCTYPE r SYSTEM "a\x85b"><r>t</r>')
V("a9929-v11-root-supp", V11 + '<\U00010000>t</\U00010000>')
V("a9930-v11-misc-after", V11 + '<r/>\x85<!--c-->\u2028<?p?>')
V("a9932-v11-attr-entity-extdtd", V11 + '<!DOCTYPE r SYSTEM "x.dtd" [<!ENTITY e "a\tb">]><r a="x&e;y">t</r>')
V("a9933-v11-attr-undeclared-extdtd", V11 + '<!DOCTYPE r SYSTEM "x.dtd"><r a="x&u;y">t</r>')
V("a9934-v11-attr-entity-standalone", '<?xml version="1.1" standalone="yes"?><!DOCTYPE r SYSTEM "x.dtd" [<!ENTITY e "ab">]><r a="&e;">t</r>')
V("a9935-v11-attr-builtin", V11 + '<r a="&lt;&amp;&#x2028;&quot;">t</r>')
V("a9936-v11-attr-ext-entity", V11 + '<!DOCTYPE r SYSTEM "x.dtd" [<!ENTITY e SYSTEM "e.xml">]><r a="&e;">t</r>')
V("a9931-v11-many-ws-attrs", V11 + '<r' + ''.join(f'\u2028a{i}="\t{i}\x85"' for i in range(40)) + '>t</r>')
for k in range(12):
    # the line end or name pair straddles the end of the first 8192-char load
    lead = 8180 + k - len(V11) - 3
    V(f"a9940-v11-buf-crnel-{k}", V11 + '<r>' + 'x' * lead + '\r\x85y\u2028z</r>')
    V(f"a9941-v11-buf-lsep-attr-{k}", V11 + '<r>' + 'x' * (lead - 4) + '<s a="\u2028\x85\t"/>t</r>')
    V(f"a9942-v11-buf-name-{k}", V11 + '<r>' + 'x' * (lead - 2) + '<s\U00010000t \U00010000="1"/>t</r>')
    V(f"a9943-v11-buf-cdata-{k}", V11 + '<r>' + 'x' * (lead - 9) + '<![CDATA[a]]]x]]>t</r>')

# ---------------------------------------------------------------- o: truncations of a rich document
RICH = ('<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE doc [\n  <!ENTITY co "Company &amp; Co">\n  <!ATTLIST item kind CDATA "default">\n]>\n'
        '<doc xmlns="urn:doc" xmlns:dc="http://purl.org/dc/elements/1.1/">\n  <dc:title>Rich é title</dc:title>\n  <!-- a comment -->\n'
        '  <?proc instr?>\n  <item id="1">first &co; item</item>\n  <item kind="x">\U0001F600 <![CDATA[<cdata> & ]]]> tail</item>\n'
        '  <p>line1\r\nline2\rline3&#x41;&#10;</p>\n</doc>\n')
rb = RICH.encode('utf-8')
for k in range(0, len(rb) + 1):
    V(f"o{k:04d}-trunc", rb[:k] if k else b' ')

# ---------------------------------------------------------------- q: Dublin Core
DCNS = 'http://purl.org/dc/elements/1.1/'
dcs = [
    f'<r xmlns:dc="{DCNS}"><dc:title>The Title</dc:title><p>body</p></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>T1</dc:title><dc:title>T2</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>  spaced\n title  </dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title></dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title/></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>a<b>bold</b>c</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>a<dc:title>inner</dc:title>c</dc:title></r>',
    f'<r xmlns:d="{DCNS}"><d:title>prefix d</d:title><d:creator>me</d:creator></r>',
    f'<title xmlns="{DCNS}">default ns title</title>',
    '<r><title>no ns title</title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:subject>k1</dc:subject><dc:subject>k2</dc:subject><dc:subject>k3</dc:subject></r>',
    f'<r xmlns:dc="{DCNS}"><dc:creator>A</dc:creator><dc:creator>B</dc:creator></r>',
    f'<r xmlns:dc="{DCNS}"><dc:description>desc</dc:description><dc:publisher>pub</dc:publisher><dc:contributor>c1</dc:contributor><dc:contributor>c2</dc:contributor></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>2020-01-01</dc:date><dc:date>2021-02-02T10:00:00Z</dc:date><dc:type>t</dc:type><dc:format>f</dc:format></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>not a date</dc:date></r>',
    f'<r xmlns:dc="{DCNS}"><dc:identifier>id1</dc:identifier><dc:identifier>id2</dc:identifier><dc:language>en</dc:language><dc:language>de</dc:language><dc:rights>r1</dc:rights><dc:rights>r2</dc:rights></r>',
    f'<r xmlns:dc="{DCNS}"><dc:format>f1</dc:format><dc:format>f2</dc:format><dc:type>t1</dc:type><dc:type>t2</dc:type></r>',
    f'<r xmlns:dc="{DCNS}"><dc:description>d1</dc:description><dc:description>d2</dc:description><dc:publisher>p1</dc:publisher><dc:publisher>p2</dc:publisher></r>',
    f'<r xmlns:dc="{DCNS}"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description><dc:title><rdf:Alt><rdf:li xml:lang="x-default">alt title</rdf:li></rdf:Alt></dc:title><dc:subject><rdf:Bag><rdf:li>s1</rdf:li><rdf:li>s2</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>&amp;amp; &lt;t&gt; &#x1F600;</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>{"T" * 9000}</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>a<![CDATA[ cd ]]>b</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>\n\n</dc:title><dc:creator>   </dc:creator></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>t</dc:title><dc:title></dc:title><dc:title>u</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:subject></dc:subject><dc:subject>x</dc:subject><dc:subject>  </dc:subject></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>unclosed',
    f'<r xmlns:dc="{DCNS}"><dc:title>t</dc:title>&bad;</r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>t\u0001</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:TITLE>caps</dc:TITLE></r>',
    f'<r xmlns:dc="{DCNS}"><dc:created>c</dc:created><dc:modified>m</dc:modified></r>',
    '<r xmlns:dc="http://purl.org/dc/elements/1.1"><dc:title>no slash ns</dc:title></r>',
    '<r xmlns:dc="http://purl.org/dc/terms/"><dc:title>terms ns</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title xml:lang="en">en</dc:title><dc:title xml:lang="de">de</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>2020-01-01</dc:date><dc:date>bad</dc:date></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>2020</dc:date></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>2020-13-45</dc:date></r>',
    f'<r xmlns:dc="{DCNS}"><dc:date>2020-01-01T10:00:00+02:00</dc:date></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>a&amp;b</dc:title><dc:subject>x &lt; y</dc:subject></r>',
    f'<r xmlns:dc="{DCNS}"><dc:title>{"line" + chr(13) + chr(10) + "two"}</dc:title></r>',
    f'<r xmlns:dc="{DCNS}"><dc:subject>a<dc:subject>b</dc:subject>c</dc:subject></r>',
]
for i, d in enumerate(dcs):
    V(f"q{i:03d}-dc", d)
    V(f"q{i:03d}-dc-svg", d, ctype="image/svg+xml")

# ---------------------------------------------------------------- r: fuzz
rng = random.Random(20261209)
seeds = [rb, RICH.replace('\r', '').encode('utf-8')]
for d in dcs[:6] + subsets[5:15]:
    seeds.append((DECL + (d if d.startswith('<r') else d + '<r>x &e; <p a="1">y</p></r>')).encode('utf-8'))
big = ('<?xml version="1.0"?>\n<!DOCTYPE r [<!ENTITY e "ent"><!ATTLIST p a CDATA "d">]>\n<r xmlns:x="urn:x"><!--' + 'c' * 8000 + '-->'
       + '<p x:a="v">text &e; &amp; \U0001F600 <![CDATA[cd]]> &#65;\r\n</p>' * 8 + '</r>')
bigb = big.encode('utf-8')
def mutate(data, r):
    d = bytearray(data)
    for _ in range(r.randint(1, 4)):
        op = r.randrange(5)
        if not d:
            break
        p = r.randrange(len(d))
        if op == 0:
            d[p] = r.randrange(256)
        elif op == 1:
            d.insert(p, r.choice(b'<>&;"\'/!?[]-#x\r\n \x00\xc3\xa9\xf0\x9f\x98\x80'))
        elif op == 2:
            del d[p]
        elif op == 3:
            del d[p:]
        else:
            q = r.randrange(len(d))
            d[p:p] = d[q:q + r.randint(1, 20)]
    return bytes(d) or b' '
for i in range(760):
    s = seeds[i % len(seeds)]
    V(f"z{i:04d}-fuzz", mutate(s, rng))
for i in range(40):
    # mutations around the buffer boundary of the big seed
    d = bytearray(bigb)
    p = 8150 + rng.randrange(120) if i % 2 else rng.randrange(len(d))
    op = rng.randrange(3)
    if op == 0:
        d[p] = rng.randrange(256)
    elif op == 1:
        d.insert(p, rng.choice(b'<>&\r\n]\xf0'))
    else:
        del d[p]
    V(f"z9{i:03d}-fuzzbig", bytes(d))

# ---------------------------------------------------------------- write
names = set()
for k, (name, data, ctype, enc) in enumerate(VECS):
    assert name not in names, name
    names.add(name)
    sub = os.path.join(OUT, f"xml-{k // 250:02d}")
    os.makedirs(sub, exist_ok=True)
    open(os.path.join(sub, name + ".bin"), "wb").write(data)
    open(os.path.join(sub, name + ".type"), "w").write(ctype)
    if enc:
        open(os.path.join(sub, name + ".encoding"), "w").write(enc)
print(len(VECS), "vectors")
