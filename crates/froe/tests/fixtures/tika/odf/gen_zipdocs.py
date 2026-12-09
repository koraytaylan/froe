#!/usr/bin/env python3
"""Generates the zip-document vectors: packaged ODF, flat ODF, IDML, XLZ.

usage: gen_zipdocs.py OUT_DIR

Writes OUT_DIR/{odf,flatodf,idml,xlz}/NAME.bin and NAME.type. Everything is
drawn from fixed seeds, and the zip writer is our own so archive-level
variations (methods, data descriptors, flags, CRCs, truncation, names) are
under control. The documents follow the shapes LibreOffice and InDesign
write, with deliberate deviations (malformed XML, odd attribute values,
old OpenOffice namespaces, misplaced elements).
"""

import base64
import os
import random
import struct
import sys
import zlib

# ---------------------------------------------------------------- zip writer


class Entry:
    def __init__(self, name, data, method=8, level=6):
        self.name = name.encode("utf-8") if isinstance(name, str) else name
        self.data = data.encode("utf-8") if isinstance(data, str) else data
        self.method = method
        self.level = level
        self.flag = 0
        self.descriptor = False
        self.descriptor_signature = True
        self.descriptor64 = False
        self.crc_delta = 0
        self.size_delta = 0
        self.extra = b""
        self.corrupt = None  # (offset, xor) into the compressed data
        self.utf8_flag = False
        self.csize_in_loc = True


def deflate(data, level):
    c = zlib.compressobj(level, zlib.DEFLATED, -15)
    return c.compress(data) + c.flush()


def build_zip(entries, central=True, trailer=b""):
    out = bytearray()
    records = []
    for e in entries:
        if e.method == 8:
            comp = deflate(e.data, e.level)
        else:
            comp = e.data
        comp = bytearray(comp)
        if e.corrupt is not None and comp:
            off, xor = e.corrupt
            comp[off % len(comp)] ^= xor
        comp = bytes(comp)
        crc = (zlib.crc32(e.data) + e.crc_delta) & 0xFFFFFFFF
        size = len(e.data) + e.size_delta
        flag = e.flag | (0x08 if e.descriptor else 0) | (0x800 if e.utf8_flag else 0)
        offset = len(out)
        if e.descriptor:
            lcrc, lcs, lsize = 0, 0, 0
        else:
            lcrc, lcs, lsize = crc, len(comp), size
        out += struct.pack(
            "<IHHHHHIIIHH", 0x04034B50, 20, flag, e.method, 0, 0x21,
            lcrc, lcs & 0xFFFFFFFF, lsize & 0xFFFFFFFF, len(e.name), len(e.extra))
        out += e.name + e.extra + comp
        if e.descriptor:
            if e.descriptor_signature:
                out += struct.pack("<I", 0x08074B50)
            if e.descriptor64:
                out += struct.pack("<IQQ", crc, len(comp), size)
            else:
                out += struct.pack("<III", crc, len(comp), size & 0xFFFFFFFF)
        records.append((e, crc, len(comp), size, flag, offset))
    if central:
        start = len(out)
        for e, crc, cs, size, flag, offset in records:
            out += struct.pack(
                "<IHHHHHHIIIHHHHHII", 0x02014B50, 20, 20, flag, e.method, 0, 0x21,
                crc, cs & 0xFFFFFFFF, size & 0xFFFFFFFF, len(e.name), 0, 0, 0, 0, 0, offset)
            out += e.name
        end = len(out)
        out += struct.pack("<IHHHHIIH", 0x06054B50, 0, 0, len(records), len(records),
                           end - start, start, 0)
    return bytes(out) + trailer


def vary_zip(rng, entries, allow_breaking=True):
    """Archive-level variations, most of them harmless."""
    for e in entries:
        r = rng.random()
        if r < 0.15:
            e.method = 0
        elif r < 0.25:
            e.level = rng.choice([0, 1, 9])
        if e.method == 8 and rng.random() < 0.15:
            e.descriptor = True
            e.descriptor_signature = rng.random() < 0.8
        if rng.random() < 0.05:
            e.extra = struct.pack("<HH", 0x5455, 5) + b"\x01" + struct.pack("<I", 1600000000)
        if rng.random() < 0.02:
            e.extra = struct.pack("<HHQQ", 0x0001, 16, len(e.data), 0) if e.method == 0 else e.extra
        if rng.random() < 0.03:
            e.utf8_flag = True
    if not allow_breaking or rng.random() > 0.12:
        return None
    victim = rng.choice(entries)
    kind = rng.choice(["crc", "corrupt", "encrypted", "method", "stored-descriptor",
                       "truncate", "badname", "size", "descriptor-crc"])
    if kind == "crc":
        victim.crc_delta = rng.randint(1, 1000)
    elif kind == "corrupt":
        victim.method = 8
        victim.corrupt = (rng.randint(0, 1000), rng.choice([1, 0x40, 0xFF]))
    elif kind == "encrypted":
        victim.flag |= 1
    elif kind == "method":
        victim.method = rng.choice([1, 12, 14, 99])
    elif kind == "stored-descriptor":
        victim.method = 0
        victim.descriptor = True
    elif kind == "truncate":
        return "truncate"
    elif kind == "badname":
        victim.name = victim.name + b"\xff\xfe"
    elif kind == "size":
        if victim.method == 0:
            victim.size_delta = rng.choice([-1, 1, 5])
        else:
            victim.size_delta = rng.choice([-1, 1])
    elif kind == "descriptor-crc":
        victim.method = 8
        victim.descriptor = True
        victim.crc_delta = 7
    return kind


def finish_zip(rng, entries, allow_breaking=True):
    kind = vary_zip(rng, entries, allow_breaking)
    data = build_zip(entries, central=rng.random() > 0.03)
    if kind == "truncate":
        data = data[: rng.randint(1, max(1, len(data) - 1))]
    return data


# ------------------------------------------------------------------- text

WORDS = [
    "lorem", "ipsum", "dolor", "sit", "amet", "Hello", "world", "Oak", "Sling",
    "café", "naïve", "über", "中文", "日本語", "العربية",
    "עברית", "русский", "\U0001F600", "\U0001D11E", "x́",
    "&amp;", "&lt;tag&gt;", "&quot;q&quot;", "&#65;&#x42;", "&#x1F600;", "a\u0085b", "c\u0090d",
    " nbsp", "tab\there", "line\nbreak", "cr\r\nlf", "  spaced  ", " sep", "﻿bom",
    "<![CDATA[cdata <b>]]>", "\u007fdel", "￯", "Z‍W",
]


def words(rng, low=1, high=4):
    return " ".join(rng.choice(WORDS) for _ in range(rng.randint(low, high)))


def long_text(rng):
    n = rng.choice([300, 2000, 9000])
    word = rng.choice(["abc ", "été ", "中 ", "x"])
    return (word * (n // len(word) + 1))[:n]


# ------------------------------------------------------------- ODF parts

NS = {
    "office": "urn:oasis:names:tc:opendocument:xmlns:office:1.0",
    "style": "urn:oasis:names:tc:opendocument:xmlns:style:1.0",
    "text": "urn:oasis:names:tc:opendocument:xmlns:text:1.0",
    "table": "urn:oasis:names:tc:opendocument:xmlns:table:1.0",
    "draw": "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0",
    "fo": "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0",
    "xlink": "http://www.w3.org/1999/xlink",
    "dc": "http://purl.org/dc/elements/1.1/",
    "meta": "urn:oasis:names:tc:opendocument:xmlns:meta:1.0",
    "number": "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0",
    "presentation": "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0",
    "svg": "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0",
    "chart": "urn:oasis:names:tc:opendocument:xmlns:chart:1.0",
    "math": "http://www.w3.org/1998/Math/MathML",
    "loext": "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0",
}
OLD_NS = {k: "http://openoffice.org/2000/" + k for k in
          ["office", "style", "text", "table", "draw", "meta", "presentation", "svg"]}


def ns_decls(old=False, prefixes=None):
    table = dict(NS)
    if old:
        table.update(OLD_NS)
    names = prefixes or ["office", "style", "text", "table", "draw", "fo", "xlink", "dc", "meta",
                         "presentation", "svg", "chart"]
    return " ".join('xmlns:%s="%s"' % (k, table[k]) for k in names)


FONT_WEIGHTS = ["bold", "normal", "700", "400", "600", "501", "500", "bolder", "lighter",
                "900", "bold", "bold"]
RARE_WEIGHTS = ["6x", "", "abc", "99999999999", "+700", "٧٠٠"]


def text_props(rng, rare):
    attrs = []
    if rng.random() < 0.5:
        attrs.append('fo:font-weight="%s"' % (rng.choice(RARE_WEIGHTS) if rare and rng.random() < 0.3
                                               else rng.choice(FONT_WEIGHTS)))
    if rng.random() < 0.4:
        attrs.append('fo:font-style="%s"' % rng.choice(["italic", "oblique", "normal"]))
    if rng.random() < 0.3:
        attrs.append('style:text-underline-style="%s"' % rng.choice(["solid", "none", "dotted"]))
    if rng.random() < 0.2:
        attrs.append('fo:font-size="12pt"')
    return "<style:text-properties %s/>" % " ".join(attrs)


def styles_block(rng, rare, n_text=4, n_para=4):
    parts = []
    for i in range(1, n_text + 1):
        parts.append('<style:style style:name="T%d" style:family="text">%s</style:style>'
                     % (i, text_props(rng, rare)))
    for i in range(1, n_para + 1):
        parent = ' style:parent-style-name="Standard"' if rng.random() < 0.5 else ""
        parts.append('<style:style style:name="P%d" style:family="paragraph"%s>'
                     '<style:paragraph-properties fo:text-align="center"/>%s</style:style>'
                     % (i, parent, text_props(rng, rare) if rng.random() < 0.8 else ""))
    if rng.random() < 0.3:
        parts.append('<style:style style:name="fr1" style:family="graphic">'
                     '<style:graphic-properties/></style:style>')
    for i in range(1, 3):
        kind = rng.choice(["number", "bullet"])
        if kind == "number":
            level = '<text:list-level-style-number text:level="1" style:num-format="1"/>'
        else:
            level = '<text:list-level-style-bullet text:level="1" text:bullet-char="•"/>'
        parts.append('<text:list-style style:name="L%d">%s</text:list-style>' % (i, level))
    rng.shuffle(parts)
    return "".join(parts)


class Body:
    def __init__(self, rng, rare, old=False):
        self.rng = rng
        self.rare = rare
        self.old = old
        self.depth = 0

    def inline(self, budget=3):
        rng = self.rng
        out = []
        for _ in range(rng.randint(0, budget)):
            r = rng.random()
            if r < 0.45 or self.depth > 2:
                out.append(words(rng))
                continue
            self.depth += 1
            k = rng.randint(0, 22)
            if k == 0:
                out.append('<text:s/>' if rng.random() < 0.5 else '<text:s text:c="%d"/>' % rng.randint(1, 5))
            elif k == 1:
                out.append('<text:tab/>')
            elif k == 2:
                out.append('<text:line-break/>')
            elif k in (3, 4, 5):
                style = ' text:style-name="T%d"' % rng.randint(1, 5) if rng.random() < 0.85 else ""
                out.append('<text:span%s>%s</text:span>' % (style, self.inline(3)))
            elif k == 6:
                out.append('<text:a xlink:type="simple" xlink:href="http://example.com/%d">%s</text:a>'
                           % (rng.randint(0, 9), self.inline(2)))
            elif k == 7:
                out.append('<text:note text:id="ftn%d" text:note-class="%s"><text:note-citation>%d'
                           '</text:note-citation><text:note-body>%s</text:note-body></text:note>'
                           % (rng.randint(0, 99), rng.choice(["footnote", "endnote"]), rng.randint(1, 9),
                              self.paragraphs(2)))
            elif k == 8:
                out.append('<office:annotation><dc:creator>%s</dc:creator><dc:date>2021-03-04T05:06:07'
                           '</dc:date>%s</office:annotation>' % (words(rng, 1, 2), self.paragraphs(2)))
            elif k == 9:
                out.append('<text:page-number text:select-page="current">%d</text:page-number>'
                           % rng.randint(1, 9))
            elif k == 10:
                out.append('<text:page-count>%d</text:page-count>' % rng.randint(1, 9))
            elif k == 11:
                out.append('<text:bookmark text:name="b%d"/>' % rng.randint(0, 9))
            elif k == 12:
                out.append('<draw:frame draw:name="Image%d" text:anchor-type="as-char" svg:width="1cm">'
                           '<draw:image xlink:href="Pictures/%d.png" xlink:type="simple"/>'
                           '<svg:title>%s</svg:title><svg:desc>%s</svg:desc></draw:frame>'
                           % (rng.randint(0, 9), rng.randint(0, 9), words(rng, 1, 2), words(rng, 1, 2)))
            elif k == 13:
                out.append('<draw:frame draw:name="Frame%d"><draw:text-box>%s</draw:text-box></draw:frame>'
                           % (rng.randint(0, 9), self.paragraphs(2)))
            elif k == 14:
                out.append('<text:sequence text:ref-name="refIllustration0" text:name="Illustration" '
                           'text:formula="ooow:Illustration+1" style:num-format="1">%d</text:sequence>'
                           % rng.randint(1, 9))
            elif k == 15:
                out.append('<text:soft-page-break/>')
            elif k == 16:
                out.append('<text:tab-stop/>' if self.rare else '<text:tab/>')
            elif k == 17:
                out.append('<text:meta xml:id="id%d">%s</text:meta>' % (rng.randint(0, 99), self.inline(2)))
            elif k == 18:
                out.append('<draw:frame><draw:image><office:binary-data>%s</office:binary-data>'
                           '</draw:image></draw:frame>'
                           % base64.b64encode(rng.choice([b"\x89PNG\r\n\x1a\nxx", b"plain text", b""])).decode())
            elif k == 19:
                out.append('<text:date style:data-style-name="N1">2020-01-01</text:date>')
            elif k == 20:
                out.append('<text:user-field-get text:name="f">%s</text:user-field-get>' % words(rng, 1, 1))
            elif k == 21:
                out.append('<text:p>%s</text:p>' % self.inline(2))
            else:
                out.append('<text:ruby><text:ruby-base>%s</text:ruby-base><text:ruby-text>r</text:ruby-text>'
                           '</text:ruby>' % words(rng, 1, 1))
            self.depth -= 1
        return "".join(out)

    def paragraph(self):
        rng = self.rng
        style = ' text:style-name="P%d"' % rng.randint(1, 5) if rng.random() < 0.7 else ""
        return '<text:p%s>%s</text:p>' % (style, self.inline())

    def paragraphs(self, n):
        return "".join(self.paragraph() for _ in range(self.rng.randint(1, n)))

    def heading(self):
        rng = self.rng
        if self.rare and rng.random() < 0.2:
            level = rng.choice(["0", "7", "-1", "abc", "", " 2", "2147483648", "+3", "٣"])
        else:
            level = str(rng.randint(1, 10))
        attr = ' text:outline-level="%s"' % level if rng.random() < 0.9 else ""
        return '<text:h text:style-name="Heading"%s>%s</text:h>' % (attr, self.inline(3))

    def lst(self):
        rng = self.rng
        style = ' text:style-name="L%d"' % rng.randint(1, 3) if rng.random() < 0.7 else ""
        items = []
        for _ in range(rng.randint(1, 4)):
            inner = self.paragraphs(2)
            if self.depth < 3 and rng.random() < 0.3:
                self.depth += 1
                inner += self.lst()
                self.depth -= 1
            tag = "text:list-header" if rng.random() < 0.1 else "text:list-item"
            items.append('<%s>%s</%s>' % (tag, inner, tag))
        return '<text:list%s>%s</text:list>' % (style, "".join(items))

    def table(self):
        rng = self.rng
        rows = []
        cols = rng.randint(1, 4)
        for r in range(rng.randint(1, 4)):
            cells = []
            for c in range(cols):
                x = rng.random()
                if x < 0.1:
                    cells.append('<table:covered-table-cell><text:p>%s</text:p></table:covered-table-cell>'
                                 % words(rng))
                elif x < 0.2:
                    cells.append('<table:table-cell table:number-columns-repeated="%d"/>' % rng.randint(2, 5))
                else:
                    span = ' table:number-columns-spanned="2"' if rng.random() < 0.1 else ""
                    cells.append('<table:table-cell office:value-type="string"%s>%s</table:table-cell>'
                                 % (span, self.paragraphs(2)))
            row = '<table:table-row>%s</table:table-row>' % "".join(cells)
            if r == 0 and rng.random() < 0.3:
                row = '<table:table-header-rows>%s</table:table-header-rows>' % row
            rows.append(row)
        return ('<table:table table:name="Table%d"><table:table-column table:number-columns-repeated="%d"/>%s'
                '</table:table>' % (rng.randint(1, 9), cols, "".join(rows)))

    def toc(self):
        rng = self.rng
        return ('<text:table-of-content text:name="TOC"><text:table-of-content-source text:outline-level="3">'
                '<text:index-title-template text:style-name="Contents_Heading">%s</text:index-title-template>'
                '<text:table-of-content-entry-template text:outline-level="1"><text:index-entry-text/>'
                '</text:table-of-content-entry-template></text:table-of-content-source><text:index-body>'
                '<text:index-title><text:p>%s</text:p></text:index-title>%s</text:index-body>'
                '</text:table-of-content>' % (words(rng), words(rng), self.paragraphs(3)))

    def blocks(self, n):
        rng = self.rng
        out = []
        for _ in range(rng.randint(0, n)):
            k = rng.random()
            if k < 0.45:
                out.append(self.paragraph())
            elif k < 0.6:
                out.append(self.heading())
            elif k < 0.7:
                out.append(self.lst())
            elif k < 0.8:
                out.append(self.table())
            elif k < 0.84:
                out.append(self.toc())
            elif k < 0.88:
                out.append('<text:section text:name="S">%s</text:section>' % self.paragraphs(3))
            elif k < 0.9:
                out.append('<text:sequence-decls><text:sequence-decl text:display-outline-level="0" '
                           'text:name="Illustration"/></text:sequence-decls>')
            elif k < 0.905:
                out.append('<text:p>%s</text:p>' % long_text(rng))
            elif k < 0.95:
                out.append('<text:p text:style-name="P1"/>')
            else:
                out.append('<draw:frame><draw:text-box>%s</draw:text-box></draw:frame>' % self.paragraphs(2))
        return "".join(out)


def body_for(rng, kind, b):
    if kind == "text":
        return '<office:text>%s</office:text>' % b.blocks(5)
    if kind == "spreadsheet":
        return '<office:spreadsheet>%s</office:spreadsheet>' % "".join(b.table() for _ in range(rng.randint(1, 3)))
    if kind in ("presentation", "graphics"):
        pages = []
        for i in range(rng.randint(1, 3)):
            frames = "".join(
                '<draw:frame presentation:class="outline"><draw:text-box>%s</draw:text-box></draw:frame>'
                % b.paragraphs(2) for _ in range(rng.randint(0, 3)))
            if rng.random() < 0.3:
                frames += '<draw:custom-shape draw:style-name="gr1">%s</draw:custom-shape>' % b.paragraphs(2)
            notes = ('<presentation:notes><draw:page-thumbnail/><draw:frame><draw:text-box>%s'
                     '</draw:text-box></draw:frame></presentation:notes>' % b.paragraphs(2)
                     if rng.random() < 0.5 else "")
            pages.append('<draw:page draw:name="page%d">%s%s</draw:page>' % (i + 1, frames, notes))
        tag = "office:presentation" if kind == "presentation" else "office:drawing"
        return '<%s>%s</%s>' % (tag, "".join(pages), tag)
    if kind == "chart":
        return ('<office:chart><chart:chart><chart:title><text:p>%s</text:p></chart:title><chart:plot-area/>'
                '<table:table table:name="local-table">%s</table:table></chart:chart></office:chart>'
                % (words(rng), b.table()))
    if kind == "image":
        return '<office:image><draw:frame><draw:image xlink:href="Pictures/1.png"/></draw:frame></office:image>'
    return '<office:text>%s</office:text>' % b.blocks(4)


def formula_content(rng):
    return ('<?xml version="1.0" encoding="UTF-8"?><math xmlns="http://www.w3.org/1998/Math/MathML" '
            'display="block"><semantics><mrow><mi>x</mi><mo>+</mo><mi>%s</mi></mrow>'
            '<annotation encoding="StarMath 5.0">x + %s</annotation></semantics></math>'
            % (rng.choice(["y", "z"]), words(rng, 1, 2)))


def content_xml(rng, kind, rare, old=False):
    b = Body(rng, rare, old)
    decl = '<?xml version="1.0" encoding="UTF-8"?>\n' if rng.random() < 0.9 else ""
    styles = styles_block(rng, rare) if rng.random() < 0.85 else ""
    body = body_for(rng, kind, b)
    if rare and rng.random() < 0.15:
        body = mangle_xml(rng, body)
    return ('%s<office:document-content %s office:version="1.3"><office:scripts/><office:font-face-decls/>'
            '<office:automatic-styles>%s</office:automatic-styles><office:body>%s</office:body>'
            '</office:document-content>' % (decl, ns_decls(old), styles, body))


def styles_xml(rng, rare):
    b = Body(rng, rare)
    header = '<style:header>%s</style:header>' % b.paragraphs(2) if rng.random() < 0.6 else ""
    footer = '<style:footer>%s</style:footer>' % b.paragraphs(1) if rng.random() < 0.4 else ""
    master = ('<office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm1">'
              '%s%s</style:master-page></office:master-styles>' % (header, footer))
    doc = ('<?xml version="1.0" encoding="UTF-8"?>\n<office:document-styles %s office:version="1.3">'
           '<office:font-face-decls/><office:styles><style:default-style style:family="paragraph">'
           '%s</style:default-style>%s<text:outline-style style:name="Outline"><text:outline-level-style '
           'text:level="1"/></text:outline-style><text:notes-configuration text:note-class="footnote"/>'
           '</office:styles><office:automatic-styles/>%s</office:document-styles>'
           % (ns_decls(False, ["office", "style", "text", "fo", "draw", "xlink", "dc", "table", "svg"]),
              text_props(rng, rare), styles_block(rng, rare, 2, 2), master))
    if rare and rng.random() < 0.1:
        doc = mangle_xml(rng, doc)
    return doc


def mangle_xml(rng, xml):
    k = rng.randint(0, 5)
    if k == 0:
        return xml[: rng.randint(0, len(xml))]
    if k == 1:
        return xml.replace("</text:p>", "</text:q>", 1)
    if k == 2:
        return xml + "<trailing/>"
    if k == 3:
        return xml.replace("<text:p", "<text:p bad=\"<\"", 1)
    if k == 4:
        return xml.replace("text:p>", "text:p>&undefined;", 1)
    return "<!-- c --><?pi data?>" + xml


META_FIELDS = [
    ("meta:creation-date", ["2020-01-01T10:00:00.123", "", "2019-12-31"]),
    ("dc:date", ["2021-05-06T07:08:09", "not a date"]),
    ("meta:editing-duration", ["PT1M2S", "P1D"]),
    ("meta:editing-cycles", ["1", "12"]),
    ("meta:generator", ["LibreOffice/7.3.7.2$Linux_X86_64 LibreOffice_project/30$Build-2",
                        "OpenOffice.org/3.4"]),
    ("dc:title", None),
    ("dc:description", None),
    ("dc:subject", None),
    ("meta:keyword", None),
    ("meta:initial-creator", None),
    ("dc:creator", None),
    ("dc:language", ["en-US", "de-DE", ""]),
    ("dc:publisher", None),
    ("dc:contributor", None),
    ("dc:rights", None),
    ("dc:identifier", None),
    ("dc:type", None),
    ("dc:format", None),
    ("meta:print-date", ["2020-02-02T02:02:02"]),
    ("meta:printed-by", None),
]

STATS = ["table-count", "image-count", "object-count", "page-count", "paragraph-count",
         "word-count", "character-count", "non-whitespace-character-count", "row-count",
         "cell-count", "frame-count", "draw-count", "ole-object-count", "sentence-count",
         "syllable-count"]


def meta_value(rng):
    r = rng.random()
    if r < 0.1:
        return ""
    if r < 0.2:
        return "  " + words(rng, 1, 2) + "\n "
    return words(rng, 1, 3)


def meta_xml(rng, rare, old=False):
    fields = []
    for name, values in META_FIELDS:
        if rng.random() < 0.4:
            for _ in range(rng.choice([1, 1, 1, 2, 3])):
                value = rng.choice(values) if values else meta_value(rng)
                if name == "dc:creator" and rng.random() < 0.1:
                    value = '<rdf:Bag xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:li>%s'\
                            '</rdf:li><rdf:li>%s</rdf:li></rdf:Bag>' % (meta_value(rng), meta_value(rng))
                if rng.random() < 0.05:
                    fields.append("<%s/>" % name)
                else:
                    fields.append("<%s>%s</%s>" % (name, value, name))
    if rng.random() < 0.6:
        attrs = " ".join('meta:%s="%s"' % (s, rng.choice(["0", "1", "17", " 3 ", ""]))
                         for s in rng.sample(STATS, rng.randint(1, len(STATS))))
        fields.append("<meta:document-statistic %s/>" % attrs)
        if rng.random() < 0.1:
            fields.append('<meta:document-statistic meta:page-count="%d"/>' % rng.randint(2, 5))
    for i in range(rng.choice([0, 0, 1, 2, 4])):
        name = rng.choice(["Info %d" % i, "Client", "", "custom name"])
        attr = ' meta:name="%s"' % name if rng.random() < 0.9 else ""
        vt = ' meta:value-type="%s"' % rng.choice(["string", "float", "boolean"])
        fields.append('<meta:user-defined%s%s>%s</meta:user-defined>' % (attr, vt, meta_value(rng)))
    if rare and rng.random() < 0.1:
        fields.append('<meta:template xlink:href="x.ott" xlink:title="%s"/>' % words(rng, 1, 1))
    rng.shuffle(fields)
    doc = ('<?xml version="1.0" encoding="UTF-8"?>\n<office:document-meta %s office:version="1.3">'
           '<office:meta>%s</office:meta></office:document-meta>'
           % (ns_decls(old, ["office", "meta", "dc", "xlink"]), "".join(fields)))
    if rare and rng.random() < 0.08:
        doc = mangle_xml(rng, doc)
    return doc


def manifest_xml(rng, mimetype, names, encrypted=False):
    entries = ['<manifest:file-entry manifest:full-path="/" manifest:version="1.3" manifest:media-type="%s"/>'
               % mimetype]
    for n in names:
        enc = ""
        if encrypted and n == "content.xml":
            enc = ('<manifest:encryption-data manifest:checksum-type="SHA1/1K" manifest:checksum="x">'
                   '<manifest:algorithm manifest:algorithm-name="Blowfish CFB" manifest:initialisation-vector="y"/>'
                   '</manifest:encryption-data>')
        entries.append('<manifest:file-entry manifest:full-path="%s" manifest:media-type="text/xml">%s'
                       '</manifest:file-entry>' % (n, enc))
    return ('<?xml version="1.0" encoding="UTF-8"?>\n<manifest:manifest xmlns:manifest='
            '"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.3">%s'
            '</manifest:manifest>' % "".join(entries))


PNG = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00"
JPEG = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9"
GIF = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,"

ODF_TYPES = [
    ("application/vnd.oasis.opendocument.text", "text"),
    ("application/vnd.oasis.opendocument.text-template", "text"),
    ("application/vnd.oasis.opendocument.text-master", "text"),
    ("application/vnd.oasis.opendocument.text-web", "text"),
    ("application/vnd.oasis.opendocument.spreadsheet", "spreadsheet"),
    ("application/vnd.oasis.opendocument.spreadsheet-template", "spreadsheet"),
    ("application/vnd.oasis.opendocument.presentation", "presentation"),
    ("application/vnd.oasis.opendocument.presentation-template", "presentation"),
    ("application/vnd.oasis.opendocument.graphics", "graphics"),
    ("application/vnd.oasis.opendocument.graphics-template", "graphics"),
    ("application/vnd.oasis.opendocument.chart", "chart"),
    ("application/vnd.oasis.opendocument.chart-template", "chart"),
    ("application/vnd.oasis.opendocument.formula", "formula"),
    ("application/vnd.oasis.opendocument.formula-template", "formula"),
    ("application/vnd.oasis.opendocument.image", "image"),
    ("application/vnd.oasis.opendocument.image-template", "image"),
    ("application/vnd.sun.xml.writer", "old"),
]


def odf_document(rng, index):
    rare = rng.random() < 0.35
    mimetype, kind = rng.choice(ODF_TYPES)
    declared = mimetype if rng.random() < 0.95 else rng.choice(ODF_TYPES)[0]
    old = kind == "old"
    if kind == "formula":
        content = formula_content(rng)
    else:
        content = content_xml(rng, "text" if old else kind, rare, old)
    parts = []
    if rng.random() < 0.97:
        parts.append(Entry("mimetype", declared, method=0))
    if rng.random() < 0.3:
        parts.append(Entry("Configurations2/accelerator/current.xml", ""))
    if rng.random() < 0.4:
        parts.append(Entry("Thumbnails/thumbnail.png", PNG + bytes(rng.randrange(256) for _ in range(30))))
    if rng.random() < 0.6:
        parts.append(Entry("styles.xml", styles_xml(rng, rare)))
    if rng.random() < 0.98:
        parts.append(Entry("content.xml", content))
    if rng.random() < 0.85:
        parts.append(Entry("meta.xml", meta_xml(rng, rare, old and rng.random() < 0.5)))
    if rng.random() < 0.5:
        parts.append(Entry("settings.xml", '<?xml version="1.0"?><office:document-settings xmlns:office="%s"/>'
                           % NS["office"]))
    for i in range(rng.choice([0, 0, 1, 2])):
        pic = rng.choice([PNG, JPEG, GIF, PNG, b""])
        parts.append(Entry("Pictures/%d%s" % (i, rng.choice([".png", ".jpg", ".gif", ""])), pic))
    if rng.random() < 0.1:
        parts.append(Entry("Basic/Standard/Module1.xml",
                           '<?xml version="1.0"?><script:module xmlns:script="http://openoffice.org/2000/script" '
                           'script:name="Module1" script:language="StarBasic">Sub Main\nEnd Sub</script:module>'))
    if rng.random() < 0.08:
        parts.append(Entry("Object 1/content.xml", content_xml(rng, "chart", rare)))
    if rng.random() < 0.05:
        parts.append(Entry("Pictures/", b"", method=0))
    names = [p.name.decode("utf-8", "replace") for p in parts]
    if rng.random() < 0.9:
        encrypted = rare and rng.random() < 0.08
        manifest = manifest_xml(rng, declared, names, encrypted)
        if rare and rng.random() < 0.05:
            manifest = mangle_xml(rng, manifest)
        parts.append(Entry("META-INF/manifest.xml", manifest))
    order = rng.random()
    if order < 0.5:
        pass  # LibreOffice's order
    elif order < 0.8:
        head = [p for p in parts if p.name == b"mimetype"]
        rest = [p for p in parts if p.name != b"mimetype"]
        rng.shuffle(rest)
        parts = head + rest
    else:
        rng.shuffle(parts)
    if rare and rng.random() < 0.05:
        parts.append(Entry("xmanifest.xmlcontent.xml", content_xml(rng, "text", rare)))
    if rare and rng.random() < 0.04:
        parts = []
    data = finish_zip(rng, parts) if parts else build_zip([])
    if rare and rng.random() < 0.02:
        data = bytes(rng.randrange(256) for _ in range(rng.randint(1, 200)))
    return mimetype, data


def big_odf(rng):
    """Over a million characters from a tiny archive: the output ratio."""
    text = "a" * rng.choice([1000500, 1300000])
    content = ('<?xml version="1.0" encoding="UTF-8"?><office:document-content %s><office:body><office:text>'
               '<text:p>%s</text:p><text:p>after</text:p></office:text></office:body></office:document-content>'
               % (ns_decls(), text))
    parts = [Entry("mimetype", "application/vnd.oasis.opendocument.text", method=0),
             Entry("content.xml", content, level=9)]
    return "application/vnd.oasis.opendocument.text", build_zip(parts)


# ----------------------------------------------------------------- flat ODF

FLAT_TYPES = [
    ("application/vnd.oasis.opendocument.flat.text", "text", "application/vnd.oasis.opendocument.text"),
    ("application/vnd.oasis.opendocument.flat.spreadsheet", "spreadsheet",
     "application/vnd.oasis.opendocument.spreadsheet"),
    ("application/vnd.oasis.opendocument.flat.presentation", "presentation",
     "application/vnd.oasis.opendocument.presentation"),
    ("application/vnd.oasis.opendocument.tika.flat.document", "graphics",
     "application/vnd.oasis.opendocument.graphics"),
]


def flat_document(rng):
    rare = rng.random() < 0.35
    media, kind, mime = rng.choice(FLAT_TYPES)
    b = Body(rng, rare)
    meta = meta_xml(rng, rare)
    meta = meta[meta.index("<office:meta>"): meta.index("</office:meta>") + len("</office:meta>")] \
        if "<office:meta>" in meta and "</office:meta>" in meta else ""
    styles = styles_block(rng, rare, 2, 2)
    master = ('<office:master-styles><style:master-page style:name="Standard"><style:header>%s</style:header>'
              '</style:master-page></office:master-styles>' % b.paragraphs(1)) if rng.random() < 0.5 else ""
    body = body_for(rng, kind, b)
    sections = []
    if rng.random() < 0.9:
        sections.append(meta)
    if rng.random() < 0.3:
        sections.append('<office:settings><config:config-item-set xmlns:config="urn:oasis:names:tc:opendocument:'
                        'xmlns:config:1.0" config:name="x"/></office:settings>')
    if rng.random() < 0.2:
        sections.append('<office:scripts><office:script script:language="ooo:Basic" xmlns:script="urn:oasis:names:'
                        'tc:opendocument:xmlns:script:1.0"><ooo:libraries xmlns:ooo="http://openoffice.org/2004/office"'
                        '/></office:script></office:scripts>')
    if rng.random() < 0.3:
        sections.append('<office:styles>%s</office:styles>' % styles_block(rng, rare, 1, 1))
    sections.append('<office:automatic-styles>%s</office:automatic-styles>' % styles)
    sections.append(master)
    sections.append('<office:body>%s</office:body>' % body)
    if rare and rng.random() < 0.2:
        rng.shuffle(sections)
    if rng.random() < 0.05:
        sections.append("<office:meta><dc:title>late %s</dc:title></office:meta>" % words(rng, 1, 1))
    mimeattr = ' office:mimetype="%s"' % (mime if rng.random() < 0.9 else rng.choice(FLAT_TYPES)[2]) \
        if rng.random() < 0.9 else ""
    doc = ('<?xml version="1.0" encoding="UTF-8"?>\n<office:document %s office:version="1.3"%s>%s'
           '</office:document>' % (ns_decls(), mimeattr, "".join(sections)))
    if rare and rng.random() < 0.15:
        doc = mangle_xml(rng, doc)
    data = doc.encode("utf-8")
    if rng.random() < 0.03:
        data = doc.replace('encoding="UTF-8"', 'encoding="UTF-16"').encode("utf-16")
    return media, data


# ---------------------------------------------------------------------- IDML

IDPKG = "http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging"


def idml_story(rng, rare):
    ranges = []
    for _ in range(rng.randint(0, 4)):
        contents = []
        for _ in range(rng.randint(0, 4)):
            r = rng.random()
            if r < 0.7:
                contents.append("<Content>%s</Content>" % words(rng))
            elif r < 0.8:
                contents.append("<Br/>")
            elif r < 0.85:
                contents.append("<Content/>")
            elif r < 0.9 and rare:
                contents.append("<Content>%s<Content>%s</Content>%s</Content>"
                                % (words(rng, 1, 1), words(rng, 1, 1), words(rng, 1, 1)))
            elif r < 0.91:
                contents.append("<Content>%s</Content>" % long_text(rng))
            else:
                contents.append("<Properties><Leading type=\"unit\">12</Leading></Properties>")
        ranges.append('<ParagraphStyleRange AppliedParagraphStyle="ParagraphStyle/$ID/NormalParagraphStyle">'
                      '<CharacterStyleRange AppliedCharacterStyle="CharacterStyle/$ID/[No character style]">%s'
                      '</CharacterStyleRange></ParagraphStyleRange>' % "".join(contents))
    doc = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<idPkg:Story xmlns:idPkg="%s" DOMVersion="8.0">'
           '<Story Self="u%x" TrackChanges="false">%s</Story></idPkg:Story>'
           % (IDPKG, rng.randint(0, 4095), "".join(ranges)))
    if rare and rng.random() < 0.1:
        doc = mangle_xml(rng, doc)
    return doc


def idml_spread(rng, rare, master):
    tag = "MasterSpread" if master else "Spread"
    r = rng.random()
    if rare and r < 0.15:
        count = rng.choice(["", "abc", " 1", "+2", "-3", "99999999999", "1.0", "١"])
        attr = ' PageCount="%s"' % count
    elif rare and r < 0.25:
        attr = ""
    else:
        attr = ' PageCount="%d"' % rng.randint(0, 4)
    content = ""
    if rng.random() < 0.2:
        content = "<TextFrame><Content>%s</Content></TextFrame>" % words(rng)
    nested = ""
    if rare and rng.random() < 0.1:
        nested = '<%s PageCount="%d"/>' % (rng.choice(["Spread", "MasterSpread"]), rng.randint(0, 9))
    doc = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<idPkg:%s xmlns:idPkg="%s" DOMVersion="8.0">'
           '%s<%s Self="u%x"%s><Page Self="p1"/>%s</%s></idPkg:%s>'
           % (tag, IDPKG, nested, tag, rng.randint(0, 4095), attr, content, tag, tag))
    if rare and rng.random() < 0.08:
        doc = mangle_xml(rng, doc)
    return doc


def idml_document(rng):
    rare = rng.random() < 0.35
    parts = [Entry("mimetype", "application/vnd.adobe.indesign-idml-package", method=0)]
    if rng.random() < 0.6:
        parts.append(Entry("designmap.xml", '<?xml version="1.0"?><Document DOMVersion="8.0"/>'))
    if rng.random() < 0.4:
        parts.append(Entry("META-INF/container.xml", '<?xml version="1.0"?><container/>'))
    if rng.random() < 0.4:
        parts.append(Entry("META-INF/metadata.xml",
                           '<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.'
                           'w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements'
                           '/1.1/"><dc:title><rdf:Alt><rdf:li>%s</rdf:li></rdf:Alt></dc:title></rdf:Description>'
                           '</rdf:RDF></x:xmpmeta>' % words(rng, 1, 2)))
    for i in range(rng.randint(0, 2)):
        parts.append(Entry("MasterSpreads/MasterSpread_u%d.xml" % i, idml_spread(rng, rare, True)))
    for i in range(rng.randint(0, 3)):
        parts.append(Entry("Spreads/Spread_u%d.xml" % i, idml_spread(rng, rare, False)))
    if rng.random() < 0.5:
        parts.append(Entry("Resources/Fonts.xml", '<?xml version="1.0"?><idPkg:Fonts xmlns:idPkg="%s"/>' % IDPKG))
    for i in range(rng.randint(0, 4)):
        parts.append(Entry("Stories/Story_u%d.xml" % i, idml_story(rng, rare)))
    if rng.random() < 0.3:
        parts.append(Entry("XML/BackingStory.xml", idml_story(rng, rare)))
    if rare and rng.random() < 0.2:
        rng.shuffle(parts)
    if rare and rng.random() < 0.04:
        parts = []
    data = finish_zip(rng, parts) if parts else build_zip([])
    return "application/vnd.adobe.indesign-idml-package", data


# ----------------------------------------------------------------------- XLZ


def xliff_doc(rng, rare):
    files = []
    for _ in range(rng.choice([0, 1, 1, 1, 2, 3])):
        attrs = []
        if rng.random() < 0.9:
            attrs.append('original="%s"' % rng.choice(["a.txt", "dir/b.html", "", "caf\u00e9 &amp; co", "\U0001F600"]))
        if rng.random() < 0.9:
            attrs.append('source-language="%s"' % rng.choice(["en", "en-US", ""]))
        if rng.random() < 0.6:
            attrs.append('target-language="%s"' % rng.choice(["fr", "de-DE", ""]))
        attrs.append('datatype="plaintext"')
        units = []
        for i in range(rng.randint(0, 5)):
            source = "<source xml:lang=\"en\">%s</source>" % xliff_inline(rng) if rng.random() < 0.95 else ""
            target = "<target>%s</target>" % xliff_inline(rng) if rng.random() < 0.6 else ""
            note = "<note>%s</note>" % words(rng) if rng.random() < 0.2 else ""
            alt = ("<alt-trans><source>%s</source><target>%s</target></alt-trans>"
                   % (words(rng), words(rng))) if rng.random() < 0.1 else ""
            unit = '<trans-unit id="%d">%s%s%s%s</trans-unit>' % (i, source, target, note, alt)
            if rng.random() < 0.15:
                unit = '<group id="g%d">%s</group>' % (i, unit)
            units.append(unit)
        header = "<header><note>%s</note></header>" % words(rng) if rng.random() < 0.3 else ""
        files.append("<file %s>%s<body>%s%s</body></file>"
                     % (" ".join(attrs), header, words(rng, 0, 2) if rng.random() < 0.2 else "", "".join(units)))
    ns = ' xmlns="urn:oasis:names:tc:xliff:document:1.2"' if rng.random() < 0.85 else ""
    doc = '<?xml version="1.0" encoding="UTF-8"?>\n<xliff version="1.2"%s>%s</xliff>' % (ns, "".join(files))
    if rare and rng.random() < 0.12:
        doc = mangle_xml(rng, doc)
    return doc


def xliff_inline(rng):
    out = []
    for _ in range(rng.randint(0, 4)):
        r = rng.random()
        if r < 0.6:
            out.append(words(rng))
        elif r < 0.7:
            out.append('<g id="1">%s</g>' % words(rng))
        elif r < 0.8:
            out.append('<x id="2"/>')
        elif r < 0.98:
            out.append('<bpt id="3">&lt;b&gt;</bpt>%s<ept id="3">&lt;/b&gt;</ept>' % words(rng))
        else:
            out.append(long_text(rng))
    return "".join(out)


def xlz_document(rng):
    rare = rng.random() < 0.35
    parts = []
    for i in range(rng.choice([0, 1, 1, 1, 2, 3])):
        name = rng.choice(["content.xlf", "dir/file%d.xlf" % i, "x%d.xlf.bak" % i, "f%d.xliff" % i,
                           "doc%d.xlf" % i])
        parts.append(Entry(name, xliff_doc(rng, rare)))
    if rng.random() < 0.3:
        parts.append(Entry("skeleton.skl", words(rng)))
    if rng.random() < 0.2:
        parts.append(Entry("manifest.rkm", '<?xml version="1.0"?><manifest/>'))
    rng.shuffle(parts)
    if rare and rng.random() < 0.04:
        parts = []
    data = finish_zip(rng, parts) if parts else build_zip([])
    return "application/x-xliff+zip", data


def picture_bytes(rng):
    """A picture entry's content and a name for it: what the image's
    default detector and the embedded parse make of the varieties ODF
    archives carry, and of the odd ones."""
    words_ = " ".join(rng.choice(["alpha", "beta", "\u00e9t\u00e9", "\u20ac", "\U0001F600", "&amp;", "x<y"[:1]])
                      for _ in range(rng.randint(0, 6)))
    kind = rng.random()
    if kind < 0.30:
        meta = rng.choice(["", "<metadata><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' "
                               "xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>T</dc:title></rdf:RDF></metadata>"])
        body = rng.choice(["<text x='1'>%s</text>", "<g><text>%s</text><tspan>%s</tspan></g>", "<title>%s</title>", ""])
        body = body.replace("%s", words_)
        decl = rng.choice(['<?xml version="1.0" encoding="UTF-8"?>\n', '', '<?xml version="1.0"?>'])
        svg = '%s<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1">%s%s</svg>' % (decl, meta, body)
        data = svg.encode("utf-8")
        if rng.random() < 0.1:
            data = data[:rng.randrange(1, len(data))]
        if rng.random() < 0.05:
            data = data * rng.randint(20, 200)
        name = rng.choice([".svg", ".svg", "", ".png", ".xml", ".SVG"])
    elif kind < 0.45:
        root = rng.choice(["<a>%s</a>", "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>%s</rdf:RDF>",
                           "<html xmlns='http://www.w3.org/1999/xhtml'><body>%s</body></html>",
                           "<office:document xmlns:office='urn:oasis:names:tc:opendocument:xmlns:office:1.0'>%s</office:document>",
                           "<x:b xmlns:x='urn:y'>%s<c/></x:b>"])
        decl = rng.choice(['<?xml version="1.0"?>', '<?xml version="1.0" encoding="ISO-8859-1"?>', ''])
        data = (decl + root.replace("%s", words_)).encode("utf-8")
        name = rng.choice([".xml", "", ".svg", ".wmf", ".rdf"])
    elif kind < 0.55:
        data = rng.choice([b"just some words\n", b"<html><body>hi</body></html>", "caf\u00e9 \u20ac".encode("utf-8"),
                           b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\n"])
        name = rng.choice([".txt", "", ".png", ".pdf"])
    elif kind < 0.85:
        data = rng.choice([PNG, JPEG, GIF, b"BM" + bytes(40), b"II*\x00" + bytes(20), b"MM\x00*" + bytes(20),
                           b"\xd7\xcd\xc6\x9a" + bytes(30), b"\x01\x00\x00\x00" + bytes(36) + b" EMF" + bytes(20),
                           b"RIFF\x10\x00\x00\x00WEBPVP8 ", b"PK\x03\x04" + bytes(26), b"\x00\x00\x01\x00\x01\x00",
                           b"VCLMTF" + bytes(10), b"8BPS" + bytes(20), b"\x00\x00\x00\x0cjP  \r\n\x87\n",
                           b"gimp xcf file\x00", b"\xff\xd8\xff\xdb" + bytes(8)])
        data = data + bytes(rng.randrange(256) for _ in range(rng.randrange(40)))
        name = rng.choice([".png", ".jpg", ".gif", ".bmp", ".tif", ".wmf", ".emf", ".svm", "", ".webp", ".zip"])
    elif kind < 0.95:
        data = bytes(rng.randrange(256) for _ in range(rng.randrange(1, 300)))
        name = rng.choice(["", ".png", ".bin", ".svg"])
    else:
        data = b""
        name = rng.choice([".png", ".svg", ""])
    return data, name


def picture_document(rng):
    """An ODF archive whose Pictures/ and Thumbnails/ entries carry what
    picture_bytes draws, before or after content.xml."""
    mimetype, kind = rng.choice([t for t in ODF_TYPES if t[1] in ("text", "spreadsheet", "presentation")] or ODF_TYPES)
    parts = [Entry("mimetype", mimetype, method=0)]
    pictures = []
    for i in range(rng.randint(1, 3)):
        data, ext = picture_bytes(rng)
        prefix = rng.choice(["Pictures/", "Pictures/", "Pictures/", "Thumbnails/", "Pictures/sub/", "x/Pictures/"])
        pictures.append(Entry("%s%d%s" % (prefix, 1000 + i, ext), data, method=rng.choice([8, 8, 0])))
    content = Entry("content.xml", content_xml(rng, kind, False))
    if rng.random() < 0.5:
        parts += pictures + [content]
    else:
        parts += [content] + pictures
    if rng.random() < 0.6:
        parts.append(Entry("meta.xml", meta_xml(rng, False)))
    if rng.random() < 0.08:
        parts = [p for p in parts if p.name != b"content.xml"]
    return mimetype, finish_zip(rng, parts, allow_breaking=rng.random() < 0.15)


# ---------------------------------------------------------------------- main


def write(out, sub, name, media, data):
    d = os.path.join(out, sub)
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, name + ".bin"), "wb") as f:
        f.write(data)
    with open(os.path.join(d, name + ".type"), "w") as f:
        f.write(media)


def main():
    out = sys.argv[1]
    counts = {"odf": 1200, "pic": 400, "flatodf": 450, "idml": 500, "xlz": 500}
    rng = random.Random(20261211)
    for i in range(counts["odf"]):
        media, data = odf_document(rng, i)
        write(out, "odf", "odf-%04d" % i, media, data)
    if os.environ.get("ZIPDOCS_BIG"):
        # Over a million characters each: their .expected files are 4 MB,
        # so they are checked but not kept.
        for i in range(3):
            media, data = big_odf(rng)
            write(out, "odf", "big-%d" % i, media, data)
    rng = random.Random(20261216)
    for i in range(counts["pic"]):
        media, data = picture_document(rng)
        write(out, "odf", "pic-%04d" % i, media, data)
    rng = random.Random(20261212)
    for i in range(counts["flatodf"]):
        media, data = flat_document(rng)
        write(out, "flatodf", "flat-%04d" % i, media, data)
    rng = random.Random(20261213)
    for i in range(counts["idml"]):
        media, data = idml_document(rng)
        write(out, "idml", "idml-%04d" % i, media, data)
    rng = random.Random(20261214)
    for i in range(counts["xlz"]):
        media, data = xlz_document(rng)
        write(out, "xlz", "xlz-%04d" % i, media, data)


if __name__ == "__main__":
    main()
