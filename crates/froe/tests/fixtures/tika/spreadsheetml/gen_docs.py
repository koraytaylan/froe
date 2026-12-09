#!/usr/bin/env python3
"""Generates the svg, fictionbook, dif, wordml, spreadsheetml and xliff corpora.

usage: python3 -I gen_docs.py <outdir>  (writes <outdir>/<corpus>-NN/NAME.bin + NAME.type,
250 vectors per subdirectory). Deterministic: random.Random(20261210 + corpus index).
"""
import base64, os, random, sys

OUT = sys.argv[1]
WORDS = ("lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore "
         "et dolore magna aliqua café naïve über € 中文 привет \U0001F600").split()

def esc(s):
    return s.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;').replace('"', '&quot;')

def mutate(data, r):
    d = bytearray(data)
    for _ in range(r.randint(1, 4)):
        if not d:
            break
        op = r.randrange(5)
        p = r.randrange(len(d))
        if op == 0:
            d[p] = r.randrange(256)
        elif op == 1:
            d.insert(p, r.choice(b'<>&;"\'/!?[]-#x\r\n \x00\xc3\xa9'))
        elif op == 2:
            del d[p]
        elif op == 3:
            del d[p:]
        else:
            q = r.randrange(len(d))
            d[p:p] = d[q:q + r.randint(1, 30)]
    return bytes(d) or b' '

class Corpus:
    def __init__(self, name, ctype, idx):
        self.name, self.ctype = name, ctype
        self.r = random.Random(20261210 + idx)
        self.vecs = []
    def words(self, lo=1, hi=8):
        return ' '.join(self.r.choice(WORDS) for _ in range(self.r.randint(lo, hi)))
    def add(self, name, data, ctype=None):
        if isinstance(data, str):
            data = data.encode('utf-8')
        self.vecs.append((name, data, ctype or self.ctype))
    def fuzz(self, n, seeds):
        for i in range(n):
            self.add(f"z{i:04d}-fuzz", mutate(seeds[i % len(seeds)], self.r))
    def write(self):
        names = set()
        for k, (name, data, ctype) in enumerate(self.vecs):
            assert name not in names, name
            names.add(name)
            sub = os.path.join(OUT, f"{self.name}-{k // 250:02d}")
            os.makedirs(sub, exist_ok=True)
            open(os.path.join(sub, name + '.bin'), 'wb').write(data)
            open(os.path.join(sub, name + '.type'), 'w').write(ctype)
        print(self.name, len(self.vecs))

DECL = '<?xml version="1.0" encoding="UTF-8"?>\n'

# ------------------------------------------------------------------ svg
c = Corpus('svg', 'image/svg+xml', 0)
SVGNS = 'xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"'
seeds = []
for i in range(80):
    r = c.r
    parts = []
    if r.random() < 0.6:
        parts.append(f'<title>{esc(c.words())}</title>')
    if r.random() < 0.4:
        parts.append(f'<desc>{esc(c.words(3, 15))}</desc>')
    if r.random() < 0.3:
        parts.append('<metadata><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:dc="http://purl.org/dc/elements/1.1/" '
                     'xmlns:cc="http://creativecommons.org/ns#"><cc:Work rdf:about=""><dc:format>image/svg+xml</dc:format>'
                     f'<dc:title>{esc(c.words())}</dc:title><dc:creator><cc:Agent><dc:title>{esc(c.words(1, 3))}</dc:title></cc:Agent></dc:creator>'
                     f'<dc:subject><rdf:Bag><rdf:li>{esc(c.words(1, 2))}</rdf:li><rdf:li>{esc(c.words(1, 2))}</rdf:li></rdf:Bag></dc:subject>'
                     '</cc:Work></rdf:RDF></metadata>')
    if r.random() < 0.4:
        parts.append('<defs><style type="text/css"><![CDATA[\n  .a { fill: #f00; }\n  text { font-family: Arial; }\n]]></style>'
                     '<linearGradient id="g"><stop offset="0" stop-color="#fff"/></linearGradient></defs>')
    for _ in range(r.randint(0, 6)):
        k = r.randrange(5)
        if k == 0:
            parts.append(f'<rect x="{r.randint(0, 99)}" y="1" width="10" height="10" class="a"/>')
        elif k == 1:
            parts.append(f'<text x="5" y="20">{esc(c.words())}</text>')
        elif k == 2:
            parts.append(f'<text x="5" y="40">{esc(c.words(1, 2))}<tspan dy="5" font-weight="bold">{esc(c.words(1, 3))}</tspan> {esc(c.words(1, 2))}</text>')
        elif k == 3:
            parts.append(f'<g id="g{i}" transform="translate(1,1)">\n    <path d="M0 0 L10 10 Z"/>\n    <a xlink:href="http://example.com/"><text>{esc(c.words(1, 2))}</text></a>\n  </g>')
        else:
            parts.append(f'<!-- {c.words()} --><circle cx="5" cy="5" r="{r.randint(1, 9)}"/>')
    pre = DECL if r.random() < 0.7 else ''
    if r.random() < 0.2:
        pre += '<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">\n'
    sep = '\n  ' if r.random() < 0.6 else ''
    doc = pre + f'<svg {SVGNS} version="1.1" width="100" height="100">{sep}' + sep.join(parts) + ('\n' if sep else '') + '</svg>\n'
    c.add(f"s{i:03d}-svg", doc)
    seeds.append(doc.encode('utf-8'))
c.add("s900-svg-nons", '<svg><text>no namespace</text></svg>')
c.add("s901-svg-entity", '<!DOCTYPE svg [<!ENTITY ns_svg "http://www.w3.org/2000/svg"><!ENTITY t "entity text">]><svg xmlns="&ns_svg;"><text>&t;</text></svg>')
c.add("s902-svg-bad", '<svg xmlns="http://www.w3.org/2000/svg"><text>unclosed</svg>')
c.add("s903-svg-utf16", b'\xff\xfe' + '<svg xmlns="http://www.w3.org/2000/svg"><text>utf16 é</text></svg>'.encode('utf-16-le'))
c.fuzz(40, seeds)
c.write()

# ------------------------------------------------------------------ fictionbook
c = Corpus('fictionbook', 'application/x-fictionbook+xml', 1)
FBNS = 'xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink"'
PNG = bytes.fromhex('89504e470d0a1a0a0000000d4948445200000001000000010806000000'
                    '1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082')
JPEG = bytes.fromhex('ffd8ffe000104a46494600010100000100010000ffd9')
binaries = [
    ('img.png', 'image/png', base64.b64encode(PNG).decode()),
    ('img.jpg', 'image/jpeg', base64.b64encode(JPEG).decode()),
    ('note.txt', 'text/plain', base64.b64encode('embedded plain text é\n'.encode()).decode()),
    ('data.bin', 'application/octet-stream', base64.b64encode(b'\x00\x01\x02binary').decode()),
    ('inner.xml', 'application/xml', base64.b64encode(b'<r><p>embedded xml</p></r>').decode()),
    ('nocontent', None, base64.b64encode(b'no content type').decode()),
    ('empty', 'image/png', ''),
    ('bad64', 'image/png', '!!!not base64***'),
    ('wrapped.png', 'image/png', '\n'.join(base64.b64encode(PNG).decode()[k:k + 20] for k in range(0, 100, 20)) + '\n'),
    ('weird', 'x-unknown/type', base64.b64encode(b'unknown').decode()),
    ('', 'text/plain', base64.b64encode(b'no id').decode()),
    (None, 'text/plain', base64.b64encode(b'missing id attr').decode()),
    ('html', 'text/html', base64.b64encode(b'<html><body><p>embedded html</p></body></html>').decode()),
    ('rtf', 'application/rtf', base64.b64encode(br'{\rtf1 embedded rtf\par}').decode()),
]
seeds = []
def fb_binary(b):
    bid, ctype, data = b
    a = ''
    if bid is not None:
        a += f' id="{bid}"'
    if ctype is not None:
        a += f' content-type="{ctype}"'
    return f'<binary{a}>{data}</binary>'
for i in range(160):
    r = c.r
    nl = '\n' if r.random() < 0.6 else ''
    desc = (f'<description>{nl}<title-info>{nl}<genre>prose</genre>{nl}<author><first-name>{esc(c.words(1, 1))}</first-name>'
            f'<last-name>{esc(c.words(1, 1))}</last-name></author>{nl}<book-title>{esc(c.words())}</book-title>{nl}'
            f'<annotation><p>{esc(c.words(3, 12))}</p></annotation>{nl}<lang>en</lang>{nl}</title-info>{nl}'
            f'<document-info><author><nickname>x</nickname></author><date value="2020-01-01">2020</date><id>{i}</id><version>1.0</version></document-info>{nl}</description>')
    secs = []
    for _ in range(r.randint(1, 4)):
        items = [f'<title><p>{esc(c.words(1, 4))}</p></title>']
        for _ in range(r.randint(1, 6)):
            k = r.randrange(8)
            if k < 3:
                items.append(f'<p>{esc(c.words(2, 15))}</p>')
            elif k == 3:
                items.append('<empty-line/>')
            elif k == 4:
                items.append(f'<poem><stanza><v>{esc(c.words())}</v><v>{esc(c.words())}</v></stanza></poem>')
            elif k == 5:
                items.append(f'<epigraph><p>{esc(c.words())}</p><text-author>{esc(c.words(1, 2))}</text-author></epigraph>')
            elif k == 6:
                items.append(f'<cite><p>{esc(c.words())}</p></cite><p><emphasis>{esc(c.words(1, 3))}</emphasis> <strong>{esc(c.words(1, 2))}</strong> <a l:href="#n1" type="note">[1]</a></p>')
            else:
                items.append('<image l:href="#img.png"/>')
        secs.append(f'<section>{nl}' + nl.join(items) + f'{nl}</section>')
    body = f'<body>{nl}' + nl.join(secs) + f'{nl}</body>'
    if r.random() < 0.3:
        body += f'{nl}<body name="notes"><section id="n1"><title><p>1</p></title><p>{esc(c.words())}</p></section></body>'
    bins = ''
    for _ in range(r.choice([0, 0, 1, 1, 2, 3])):
        bins += nl + fb_binary(r.choice(binaries))
    doc = DECL + f'<FictionBook {FBNS}>{nl}{desc}{nl}{body}{bins}{nl}</FictionBook>{nl}'
    c.add(f"b{i:03d}-fb2", doc)
    seeds.append(doc.encode('utf-8'))
for k, b in enumerate(binaries):
    c.add(f"e{k:03d}-bin", DECL + f'<FictionBook {FBNS}><body><section><p>before</p></section></body>{fb_binary(b)}</FictionBook>')
    c.add(f"e{k:03d}-bin-mid", DECL + f'<FictionBook {FBNS}><body><section><p>a</p></section></body>{fb_binary(b)}<body><p>after</p></body></FictionBook>')
c.add("e900-bin-nested", DECL + f'<FictionBook {FBNS}><binary id="a" content-type="text/plain"><p>x</p>{base64.b64encode(b"nested").decode()}</binary></FictionBook>')
c.add("e901-bin-nons", '<FictionBook><binary id="a" content-type="text/plain">' + base64.b64encode(b'no ns').decode() + '</binary></FictionBook>')
c.add("e902-bin-twice", DECL + f'<FictionBook {FBNS}>' + fb_binary(binaries[2]) + fb_binary(binaries[4]) + '</FictionBook>')
c.add("e903-bin-unclosed", DECL + f'<FictionBook {FBNS}><binary id="a" content-type="text/plain">' + base64.b64encode(b'unclosed').decode())
c.add("e904-bin-entity", DECL + f'<FictionBook {FBNS}><binary id="a&amp;b" content-type="text/plain">' + base64.b64encode(b'ent').decode() + '</binary></FictionBook>')
c.add("e905-big-text", DECL + f'<FictionBook {FBNS}><body><section>' + ''.join(f'<p>{esc(c.words(5, 20))}</p>\n' for _ in range(300)) + '</section></body></FictionBook>')
c.add("e906-bin-cdata", DECL + f'<FictionBook {FBNS}><binary id="c" content-type="text/plain"><![CDATA[' + base64.b64encode(b'cdata b64').decode() + ']]></binary></FictionBook>')
c.add("e907-p-after-binary-child", DECL + f'<FictionBook {FBNS}><binary id="c" content-type="text/plain"><x/>' + base64.b64encode(b'after child').decode() + '</binary><p>t</p></FictionBook>')
c.fuzz(110, seeds)
c.write()

# ------------------------------------------------------------------ dif
c = Corpus('dif', 'application/dif+xml', 2)
DIFNS = 'xmlns="http://gcmd.gsfc.nasa.gov/Aboutus/xml/dif/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"'
seeds = []
def dif_el(name, inner, ind, pretty):
    if pretty:
        return f'{ind}<{name}>{inner}</{name}>\n'
    return f'<{name}>{inner}</{name}>'
for i in range(170):
    r = c.r
    pretty = r.random() < 0.7
    ind = '  ' if pretty else ''
    nl = '\n' if pretty else ''
    els = [dif_el('Entry_ID', f'ID_{i}', ind, pretty)]
    if r.random() < 0.9:
        els.append(dif_el('Entry_Title', esc(c.words(2, 10)), ind, pretty))
    if r.random() < 0.6:
        els.append(f'{ind}<Data_Set_Citation>{nl}' + dif_el('Dataset_Creator', esc(c.words(1, 3)), ind * 2, pretty) +
                   dif_el('Dataset_Title', esc(c.words()), ind * 2, pretty) + dif_el('Dataset_Release_Date', '2020-01-01', ind * 2, pretty) + f'{ind}</Data_Set_Citation>{nl}')
    for _ in range(r.randint(0, 3)):
        els.append(f'{ind}<Parameters>{nl}' + dif_el('Category', 'EARTH SCIENCE', ind * 2, pretty) + dif_el('Topic', esc(c.words(1, 2)), ind * 2, pretty) + f'{ind}</Parameters>{nl}')
    for _ in range(r.randint(0, 2)):
        els.append(dif_el('Keyword', esc(c.words(1, 2)), ind, pretty))
    if r.random() < 0.7:
        coords = ''.join(dif_el(n, f'{r.uniform(-90, 90):.3f}', ind * 2, pretty) for n in
                         r.sample(['Southernmost_Latitude', 'Northernmost_Latitude', 'Westernmost_Longitude', 'Easternmost_Longitude',
                                   'Minimum_Altitude', 'Maximum_Altitude'], r.randint(1, 6)))
        els.append(f'{ind}<Spatial_Coverage>{nl}{coords}{ind}</Spatial_Coverage>{nl}')
    if r.random() < 0.6:
        els.append(f'{ind}<Summary>{nl}' + dif_el('Abstract', esc(c.words(5, 30)), ind * 2, pretty) + f'{ind}</Summary>{nl}')
    if r.random() < 0.3:
        els.append(dif_el('Entry_Title', esc(c.words()), ind, pretty))
    if r.random() < 0.2:
        els.append(dif_el('Entry_Title', esc(c.words(1, 2)) + '<![CDATA[ & cdata ]]>' + '&amp;more', ind, pretty))
    ns = DIFNS if r.random() < 0.6 else ''
    doc = (DECL if r.random() < 0.8 else '') + f'<DIF {ns}>{nl}' + ''.join(els) + '</DIF>\n'
    c.add(f"d{i:03d}-dif", doc)
    seeds.append(doc.encode('utf-8'))
extras = [
    '<DIF><Entry_Title>t</Entry_Title></DIF>', '<DIF>\n<Entry_Title>t</Entry_Title>\n</DIF>', '<DIF> </DIF>', '<DIF/>', '<Entry_Title>only</Entry_Title>',
    '<DIF>\n<Entry_Title></Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title>a<b>x</b>c</Entry_Title>\n</DIF>', '<DIF>\n<Spatial_Coverage></Spatial_Coverage>\n</DIF>',
    '<DIF>\n<Spatial_Coverage>\n<Southernmost_Latitude>1</Southernmost_Latitude>\n</Spatial_Coverage>\n</DIF>',
    '<DIF>\n<Southernmost_Latitude>no cov</Southernmost_Latitude>\n</DIF>', '<x:DIF xmlns:x="urn:x">\n<x:Entry_Title>ns</x:Entry_Title>\n</x:DIF>',
    '<DIF>\n<Entry_Title>a&amp;b&lt;c</Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title>line1\nline2</Entry_Title>\n</DIF>', '<DIF>text<Entry_ID>x</Entry_ID>\n</DIF>',
    '<DIF>\n<A>\n<B>\n<C>leaf</C>\n</B>\n</A>\n</DIF>', '<DIF>\n<A><B><C>leaf</C></B></A>\n</DIF>', '<DIF>\n<Entry_ID>1</Entry_ID>\n<Entry_ID>2</Entry_ID>\n</DIF>',
    '<DIF>\n<Entry_Title>' + 'long ' * 3000 + '</Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title>\U0001F600 supp</Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title>t</Entry_Title>',
    '<DIF>\n<Spatial_Coverage>\n<Northernmost_Latitude>1</Northernmost_Latitude>\n<Easternmost_Longitude>2</Easternmost_Longitude>\n<Westernmost_Longitude>3</Westernmost_Longitude>\n</Spatial_Coverage>\n</DIF>',
    '<DIF>\n<Entry_Title>t&#1;</Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title>t\u0085</Entry_Title>\n</DIF>', '<DIF>\n<Entry_Title><![CDATA[cd]]></Entry_Title>\n</DIF>',
]
for k, e in enumerate(extras):
    c.add(f"e{k:03d}-dif", e)
c.fuzz(110, seeds)
c.write()

# ------------------------------------------------------------------ wordml
c = Corpus('wordml', 'application/vnd.ms-wordml', 3)
WNS = ('xmlns:w="http://schemas.microsoft.com/office/word/2003/wordml" xmlns:v="urn:schemas-microsoft-com:vml" '
       'xmlns:w10="urn:schemas-microsoft-com:office:word" xmlns:sl="http://schemas.microsoft.com/schemaLibrary/2003/core" '
       'xmlns:aml="http://schemas.microsoft.com/aml/2001/core" xmlns:wx="http://schemas.microsoft.com/office/word/2003/auxHint" '
       'xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:dt="uuid:C2F41010-65B3-11d1-A29F-00AA00C14882"')
seeds = []
def wrun(c):
    k = c.r.randrange(10)
    t = esc(c.words(1, 6))
    if k < 5:
        return f'<w:r><w:t>{t}</w:t></w:r>'
    if k == 5:
        return f'<w:r><w:rPr><w:b/></w:rPr><w:t>{t}</w:t></w:r>'
    if k == 6:
        return f'<w:r><w:tab/><w:t>{t}</w:t><w:br/></w:r>'
    if k == 7:
        return f'<w:hlink w:dest="http://example.com/{c.r.randint(0, 99)}"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>{t}</w:t></w:r></w:hlink>'
    if k == 8:
        return f'<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:t>{t}</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>'
    return f'<w:r><w:footnote><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:footnote></w:r>'
pict_bins = [base64.b64encode(PNG).decode(), base64.b64encode(b'GIF89a not really').decode(), '', '***bad***', base64.b64encode(b'plain text in bin').decode()]
for i in range(170):
    r = c.r
    nl = '\n' if r.random() < 0.5 else ''
    props = ''
    if r.random() < 0.8:
        props = (f'<o:DocumentProperties><o:Title>{esc(c.words())}</o:Title><o:Author>{esc(c.words(1, 2))}</o:Author><o:LastAuthor>x</o:LastAuthor>'
                 f'<o:Revision>{r.randint(1, 9)}</o:Revision><o:TotalTime>{r.randint(0, 99)}</o:TotalTime><o:Created>2020-01-01T10:00:00Z</o:Created>'
                 f'<o:LastSaved>2020-01-02T10:00:00Z</o:LastSaved><o:Pages>1</o:Pages><o:Words>{r.randint(1, 999)}</o:Words><o:Characters>99</o:Characters>'
                 f'<o:Company>{esc(c.words(1, 2))}</o:Company><o:Lines>3</o:Lines><o:Paragraphs>2</o:Paragraphs><o:CharactersWithSpaces>120</o:CharactersWithSpaces>'
                 f'<o:Version>11.5606</o:Version></o:DocumentProperties>{nl}')
    paras = []
    for _ in range(r.randint(1, 8)):
        k = r.randrange(10)
        if k < 6:
            paras.append('<w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr>' + ''.join(wrun(c) for _ in range(r.randint(0, 4))) + '</w:p>')
        elif k == 6:
            rows = ''.join('<w:tr>' + ''.join(f'<w:tc><w:tcPr><w:tcW w:w="100" w:type="dxa"/></w:tcPr><w:p>{wrun(c)}</w:p></w:tc>' for _ in range(r.randint(1, 3))) + '</w:tr>'
                           for _ in range(r.randint(1, 3)))
            paras.append(f'<w:tbl><w:tblPr/>{rows}</w:tbl>')
        elif k == 7:
            b = r.choice(pict_bins)
            title = r.choice(['', ' o:title="photo"', ' o:title=""'])
            src = r.choice(['wordml://02000001.png', 'wordml://03000002.gif', 'noext', ''])
            paras.append(f'<w:p><w:r><w:pict><v:shapetype id="t75"/><w:binData w:name="{src}">{b}</w:binData>'
                         f'<v:shape id="s{i}" style="width:1pt"><v:imagedata src="{src}"{title}/></v:shape>{esc(c.words(0, 2))}</w:pict></w:r></w:p>')
        elif k == 8:
            paras.append(f'<w:p><w:listPr><w:ilvl w:val="0"/><w:ilfo w:val="1"/></w:listPr>{wrun(c)}</w:p>')
        else:
            paras.append(f'<w:p>{wrun(c)}<w:p>{wrun(c)}</w:p>{wrun(c)}</w:p>')
    sect = '<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:hdr w:type="odd"><w:p><w:r><w:t>header</w:t></w:r></w:p></w:hdr></w:sectPr>' if r.random() < 0.5 else ''
    docbin = ''
    if r.random() < 0.15:
        docbin = f'<w:docOleData><w:binData w:name="oledata.mso">{base64.b64encode(b"ole data").decode()}</w:binData></w:docOleData>'
    pi = '<?mso-application progid="Word.Document"?>\n' if r.random() < 0.7 else ''
    doc = (DECL.replace('UTF-8', 'UTF-8" standalone="yes') + pi + f'<w:wordDocument {WNS} w:macrosPresent="no" xml:space="preserve">{nl}{props}{docbin}'
           f'<w:fonts/><w:styles/>{nl}<w:body>{nl}<wx:sect>' + nl.join(paras) + f'{sect}</wx:sect>{nl}</w:body>{nl}</w:wordDocument>')
    c.add(f"w{i:03d}-wordml", doc)
    seeds.append(doc.encode('utf-8'))
extras = [
    f'<w:wordDocument {WNS}><w:body><w:p><w:r><w:t>simple</w:t></w:r></w:p></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:p><w:r><w:t>outside body</w:t></w:r></w:p><w:body><w:p><w:r><w:t>in</w:t></w:r></w:p></w:body><w:p><w:r><w:t>after body</w:t></w:r></w:p></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:P><w:r><w:t>caps P</w:t></w:r></w:P><w:BR/><w:Tbl><w:TR><w:TC>x</w:TC></w:TR></w:Tbl></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body>text directly<w:br/>after br</w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p></w:p><w:p/></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body></w:p><w:p>x</w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:hlink w:dest="http://a"><w:r><w:t>link text</w:t></w:r></w:hlink><w:hlink><w:r><w:t>nodest</w:t></w:r></w:hlink></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p><w:hlink w:dest="http://a" w:bookmark="b"><w:r><w:t>both</w:t></w:r></w:hlink></w:p></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p><w:hlink w:bookmark="bm"><w:r><w:t>bm only</w:t></w:r></w:hlink></w:p></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:binData w:name="wordml://x.png">{base64.b64encode(PNG).decode()}</w:binData></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:pict><w:binData w:name="wordml://x.txt">{base64.b64encode(b"txt").decode()}</w:binData>pict text</w:pict></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:pict>no bin</w:pict></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><o:DocumentProperties><o:Title>T</o:Title><o:Title>T2</o:Title></o:DocumentProperties><w:body/></w:wordDocument>',
    f'<w:wordDocument {WNS}><o:DocumentProperties><o:Pages>notanumber</o:Pages><o:Created>bad date</o:Created></o:DocumentProperties><w:body/></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p><w:r><w:t>' + 'long text ' * 2000 + '</w:t></w:r></w:p></w:body></w:wordDocument>',
    '<wordDocument><body><p>no ns</p></body></wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p><w:r><w:t>unclosed',
    f'<w:wordDocument {WNS}><w:body><w:tbl><w:tr><w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc></w:tr></w:tbl></w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body>' + '<w:p><w:r><w:t>p</w:t></w:r>' * 120 + '</w:p>' * 120 + '</w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body>' + '<w:tbl>' * 60 + '</w:tbl>' * 60 + '</w:body></w:wordDocument>',
    f'<w:wordDocument {WNS}><w:body><w:p><w:r><w:t>a\u0001b</w:t></w:r><w:r><w:t>c&#x85;d \U0001F600</w:t></w:r></w:p></w:body></w:wordDocument>',
]
for k, e in enumerate(extras):
    c.add(f"e{k:03d}-wordml", e)
c.fuzz(110, seeds)
c.write()

# ------------------------------------------------------------------ spreadsheetml
c = Corpus('spreadsheetml', 'application/vnd.ms-spreadsheetml', 4)
SNS = ('xmlns="urn:schemas-microsoft-com:office:spreadsheet" xmlns:o="urn:schemas-microsoft-com:office:office" '
       'xmlns:x="urn:schemas-microsoft-com:office:excel" xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet" xmlns:html="http://www.w3.org/TR/REC-html40"')
seeds = []
for i in range(170):
    r = c.r
    nl = '\n' if r.random() < 0.6 else ''
    props = ''
    if r.random() < 0.8:
        props = (f'<DocumentProperties xmlns="urn:schemas-microsoft-com:office:office"><Title>{esc(c.words())}</Title><Author>{esc(c.words(1, 2))}</Author>'
                 f'<LastAuthor>y</LastAuthor><Created>2021-03-04T05:06:07Z</Created><LastSaved>2021-03-05T05:06:07Z</LastSaved><Company>{esc(c.words(1, 2))}</Company>'
                 f'<Version>12.00</Version></DocumentProperties>{nl}')
    sheets = []
    for s in range(r.randint(1, 3)):
        rows = []
        for _ in range(r.randint(0, 5)):
            cells = []
            for _ in range(r.randint(0, 4)):
                k = r.randrange(8)
                href = f' ss:HRef="http://example.com/{r.randint(0, 9)}"' if r.random() < 0.15 else ''
                if k < 3:
                    cells.append(f'<Cell{href}><Data ss:Type="String">{esc(c.words(1, 4))}</Data></Cell>')
                elif k == 3:
                    cells.append(f'<Cell ss:Formula="=1+1"><Data ss:Type="Number">{r.randint(0, 999)}</Data></Cell>')
                elif k == 4:
                    cells.append(f'<Cell{href}><Data ss:Type="String">  {esc(c.words(1, 2))}  \n</Data><Comment ss:Author="a"><ss:Data><B>{esc(c.words(1, 3))}</B></ss:Data></Comment></Cell>')
                elif k == 5:
                    cells.append('<Cell/>')
                elif k == 6:
                    cells.append(f'<Cell><ss:Data ss:Type="String" xmlns="http://www.w3.org/TR/REC-html40"><B>{esc(c.words(1, 2))}</B><Font>{esc(c.words(1, 2))}</Font></ss:Data></Cell>')
                else:
                    cells.append(f'<Cell ss:Index="5"><Data ss:Type="DateTime">2020-01-01T00:00:00.000</Data></Cell>')
            rows.append('<Row>' + ''.join(cells) + '</Row>')
        name = f' ss:Name="{esc(c.words(1, 2))}"' if r.random() < 0.9 else ''
        opts = '<WorksheetOptions xmlns="urn:schemas-microsoft-com:office:excel"><Selected/></WorksheetOptions>' if r.random() < 0.5 else ''
        sheets.append(f'<Worksheet{name}>{nl}<Table ss:ExpandedColumnCount="5">{nl}' + nl.join(rows) + f'{nl}</Table>{opts}</Worksheet>')
    pi = '<?mso-application progid="Excel.Sheet"?>\n' if r.random() < 0.7 else ''
    doc = DECL + pi + f'<Workbook {SNS}>{nl}{props}<Styles><Style ss:ID="Default"/></Styles>{nl}' + nl.join(sheets) + f'{nl}</Workbook>'
    c.add(f"s{i:03d}-ssml", doc)
    seeds.append(doc.encode('utf-8'))
extras = [
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>x</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}>loose text<Worksheet>ws text<Table>tbl text<Row><Cell>cell text<Data>d</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Body>body text<Data>in body data</Data></Body></Workbook>',
    f'<Workbook {SNS}><WORKSHEET><TABLE><ROW><CELL><DATA>caps</DATA></CELL></ROW></TABLE></WORKSHEET></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell ss:HRef="http://a"><Data>link</Data><Data>two</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>  \t\n trim me \r\n </Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data></Data><Data/></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>a<Data>nested</Data>b</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>\u0001ctrl\u0085 \U0001F600</Data></Cell></Row></Table></Worksheet></Workbook>',
    '<Workbook><Worksheet><Table><Row><Cell><Data>no ns</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>unclosed',
    f'<Workbook {SNS}><Worksheet ss:Name="a&amp;b"><Table/></Worksheet></Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>' + 'big ' * 3000 + '</Data></Cell></Row></Table></Worksheet></Workbook>',
    f'<Workbook {SNS}><o:DocumentProperties><o:Title>pt</o:Title><o:Pages>2</o:Pages><o:Words>x</o:Words></o:DocumentProperties></Workbook>',
    f'<Workbook {SNS}>' + '<Table>' * 50 + '</Table>' * 50 + '</Workbook>',
    f'<Workbook {SNS}><Worksheet><Table><Row><Cell><Data>a</Data></Cell></Row></Table></Worksheet><Worksheet ss:Name=""><Table></Table></Worksheet></Workbook>',
]
for k, e in enumerate(extras):
    c.add(f"e{k:03d}-ssml", e)
c.fuzz(110, seeds)
c.write()

# ------------------------------------------------------------------ xliff
c = Corpus('xliff', 'application/x-xliff+xml', 5)
seeds = []
for i in range(170):
    r = c.r
    nl = '\n' if r.random() < 0.6 else ''
    files = []
    for f in range(r.randint(1, 3)):
        tus = []
        for t in range(r.randint(0, 5)):
            k = r.randrange(8)
            src = esc(c.words(1, 8))
            lang = ' xml:lang="en"' if r.random() < 0.3 else ''
            if k < 3:
                inner = f'<source{lang}>{src}</source>'
                if r.random() < 0.6:
                    inner += f'{nl}<target xml:lang="de" state="translated">{esc(c.words(1, 8))}</target>'
            elif k == 3:
                inner = f'<source>{src} <g id="1">{esc(c.words(1, 2))}</g> <x id="2"/> <bx id="3"/>{esc(c.words(1, 2))}<ex id="3"/></source><target>{esc(c.words())}</target>'
            elif k == 4:
                inner = (f'<source>{src}</source><seg-source><mrk mtype="seg" mid="1">{src}</mrk></seg-source>'
                         f'<target><mrk mtype="seg" mid="1">{esc(c.words())}</mrk></target>')
            elif k == 5:
                inner = f'<source>{src}</source><note from="dev">{esc(c.words())}</note>'
            elif k == 6:
                inner = f'<source>{src}</source><alt-trans match-quality="90"><source>{esc(c.words())}</source><target>{esc(c.words())}</target></alt-trans>'
            else:
                inner = f'<source>{src}<ph id="1">&lt;b&gt;</ph><it id="2" pos="open">&lt;i&gt;</it></source>'
            tu = f'<trans-unit id="{f}.{t}" resname="r{t}" translate="yes">{nl}{inner}{nl}</trans-unit>'
            if r.random() < 0.2:
                tu = f'<group id="g{t}" restype="x-menu">{nl}{tu}{nl}</group>'
            tus.append(tu)
        tgt = ' target-language="de-DE"' if r.random() < 0.6 else ''
        orig = f' original="{esc(c.words(1, 1))}.properties"' if r.random() < 0.9 else ''
        srcl = ' source-language="en-US"' if r.random() < 0.9 else ''
        hdr = f'<header><tool tool-id="t" tool-name="Tool"/><note>{esc(c.words())}</note></header>{nl}' if r.random() < 0.4 else ''
        files.append(f'<file{orig}{srcl}{tgt} datatype="plaintext">{nl}{hdr}<body>{nl}' + nl.join(tus) + f'{nl}</body>{nl}</file>')
    ns = ' xmlns="urn:oasis:names:tc:xliff:document:1.2"' if r.random() < 0.7 else ''
    doc = DECL + f'<xliff version="1.2"{ns}>{nl}' + nl.join(files) + f'{nl}</xliff>\n'
    c.add(f"x{i:03d}-xliff", doc)
    seeds.append(doc.encode('utf-8'))
extras = [
    '<xliff version="1.2"><file original="a" source-language="en"><body><trans-unit id="1"><source>s</source></trans-unit></body></file></xliff>',
    '<xliff version="1.2"><file><body><trans-unit id="1"><source>no langs</source></trans-unit></body></file></xliff>',
    '<xliff version="1.2"><trans-unit id="1">outside file<source>s</source>text in tu</trans-unit></xliff>',
    '<xliff version="1.2"><file original="a" source-language="en"><body><trans-unit id="1"><source>s</source></trans-unit>between<trans-unit id="2"><target>t</target></trans-unit></body></file></xliff>',
    '<xliff version="1.2"><file original="a" source-language="en"><body><trans-unit id="1"><trans-unit id="2"><source>nested</source></trans-unit>after</trans-unit>tail</body></file></xliff>',
    '<xliff version="1.2"><file original="" source-language="" target-language=""/></xliff>',
    '<xliff version="1.2"><file original="a" source-language="en"><file original="b" source-language="fr"></file></file></xliff>',
    '<x:xliff xmlns:x="urn:x"><x:file x:original="a" source-language="en"><x:trans-unit><x:source>ns prefixed</x:source></x:trans-unit></x:file></x:xliff>',
    '<xliff><file original="a" source-language="en"><body><trans-unit id="1" class="c" xml:lang="fr"><source xml:lang="en">attrs</source><target xml:lang="">t</target></trans-unit></body></file></xliff>',
    '<xliff><file original="a&amp;b" source-language="en"><body><trans-unit id="1"><source>a&amp;b&lt;c&#x1F600;\u0001</source></trans-unit></body></file></xliff>',
    '<xliff><file original="a" source-language="en"><body><trans-unit id="1"><source><![CDATA[cdata]]></source></trans-unit></body></file></xliff>',
    '<xliff><file original="a" source-language="en"><body><trans-unit id="1"><source>unclosed',
    '<xliff><file original="a" source-language="en"><body><trans-unit id="1"><source>' + 'long ' * 3000 + '</source></trans-unit></body></file></xliff>',
    '<xliff><TRANS-UNIT><SOURCE>caps</SOURCE></TRANS-UNIT></xliff>',
    '<xliff><file original="a" source-language="en"><body><trans-unit id="1"><source/><target/></trans-unit></body></file></xliff>',
    '<xliff>' + '<file original="f" source-language="en">' * 30 + '</file>' * 30 + '</xliff>',
    '<xliff><trans-unit>' + '<source>' * 60 + 'deep' + '</source>' * 60 + '</trans-unit></xliff>',
]
for k, e in enumerate(extras):
    c.add(f"e{k:03d}-xliff", e)
c.fuzz(110, seeds)
c.write()
