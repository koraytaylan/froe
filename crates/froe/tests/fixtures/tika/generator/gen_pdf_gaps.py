"""Writes the pdf-gaps corpus: one-page PDFs exercising the extraction paths
froe closed (embedded files, attachments, form values, the AcroForm fixup,
octal-escaped metadata, COS toString, XFA, dates, XMP encodings). The image
then extracts them with `extract_values.jsp`.

    python3 gen_gaps.py <output directory>
"""
import os
import sys
import zlib

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)


def stream(data, extra=b'', flate=False):
    if flate:
        data = zlib.compress(data)
        extra += b' /Filter /FlateDecode'
    return b'<< /Length %d%s >>\nstream\n' % (len(data), extra) + data + b'\nendstream'


def build(objects, root=1, info=None, trailer_extra=b''):
    out = b'%PDF-1.7\n%\xe2\xe3\xcf\xd3\n'
    offsets = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += b'%d 0 obj\n' % number + objects[number] + b'\nendobj\n'
    xref = len(out)
    size = max(objects) + 1
    out += b'xref\n0 %d\n0000000000 65535 f \n' % size
    for number in range(1, size):
        if number in offsets:
            out += b'%010d 00000 n \n' % offsets[number]
        else:
            out += b'0000000000 65535 f \n'
    out += b'trailer\n<< /Size %d /Root %d 0 R' % (size, root)
    if info:
        out += b' /Info %d 0 R' % info
    out += trailer_extra + b' >>\nstartxref\n%d\n%%%%EOF\n' % xref
    return out


def write(name, data):
    with open(os.path.join(OUT, name + '.pdf'), 'wb') as handle:
        handle.write(data)


def page_doc(catalog_extra=b'', page_extra=b'', content=b'BT /F1 12 Tf 10 100 Td (Page text) Tj ET',
             resources=b'<< /Font << /F1 4 0 R >> >>', more=None, info=None, trailer_extra=b''):
    objects = {
        1: b'<< /Type /Catalog /Pages 2 0 R' + catalog_extra + b' >>',
        2: b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
        3: b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources ' + resources
           + b' /Contents 5 0 R' + page_extra + b' >>',
        4: b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
        5: stream(content),
    }
    if more:
        objects.update(more)
    return build(objects, info=info, trailer_extra=trailer_extra)




INNER = page_doc(content=b'BT /F1 12 Tf 10 100 Td (Inner pdf text) Tj ET')


def file_stream(data, subtype=b'/text#2Fplain', extra=b'', flate=False):
    if subtype is not None:
        extra = b' /Type /EmbeddedFile /Subtype ' + subtype + extra
    return stream(data, extra, flate)


# --- embedded files ------------------------------------------------------
write('embedded-text', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(a.txt) 10 0 R] >> >>',
    more={10: b'<< /Type /Filespec /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'hello embedded world\n', flate=True)}))

names = b''.join(b'(n%02d.txt) %d 0 R ' % (i, 20 + i) for i in range(24))
more = {}
for i in range(24):
    more[20 + i] = b'<< /Type /Filespec /F (file%02d.txt) /EF << /F %d 0 R >> >>' % (i, 60 + i)
    more[60 + i] = file_stream(b'content number %d\n' % i)
write('embedded-many', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Kids [12 0 R 13 0 R] >> >>',
    more={**more,
        12: b'<< /Names [' + names[:len(names) // 2] + b'] >>',
        13: b'<< /Kids [14 0 R] >>',
        14: b'<< /Names [' + names[len(names) // 2:] + b' (n03.txt) 21 0 R] >>'}))

write('embedded-octet', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(blob) 10 0 R] >> >>',
    more={10: b'<< /F (blob.bin) /EF << /F 11 0 R >> >>',
          11: file_stream(b'not parsed at all', subtype=None)}))

write('embedded-pdf', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(inner.pdf) 10 0 R] >> >>',
    more={10: b'<< /UF (inner.pdf) /EF << /F 11 0 R >> >>',
          11: file_stream(INNER, subtype=b'/application#2Fpdf')}))

write('embedded-badkey', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [/a 10 0 R] /Kids [12 0 R] >> >>',
    more={10: b'<< /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'never seen'),
          12: b'<< /Names [(b.txt) 13 0 R (c.txt) null] >>',
          13: b'<< /F (b.txt) /EF << /F 14 0 R >> >>',
          14: file_stream(b'seen from a kid')}))

write('embedded-cycle', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles 12 0 R >>',
    more={12: b'<< /Names [(a.txt) 10 0 R] /Kids [12 0 R] >>',
          10: b'<< /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'cycle text')}))

write('embedded-names-array', page_doc(catalog_extra=b' /Names [1 2]'))

write('embedded-multios', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(display) 10 0 R] >> >>',
    more={10: b'<< /F (  ) /UF (unicode.txt) /DOS (dos.txt) /Mac () /EF << /F 11 0 R /DOS 12 0 R /Mac 13 0 R /Unix 14 0 R >> >>',
          11: file_stream(b'from F'),
          12: file_stream(b'from DOS'),
          13: file_stream(b'from Mac'),
          14: file_stream(b'from Unix')}))

write('embedded-badstream', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(a.txt) 10 0 R (b.txt) 12 0 R] >> >>',
    more={10: b'<< /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'this is not flate data', extra=b' /Filter /FlateDecode'),
          12: b'<< /F (b.txt) /EF << /F 13 0 R >> >>',
          13: file_stream(b'second file')}))

write('embedded-params', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(a.txt) 10 0 R] >> >>',
    more={10: b'<< /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'params', extra=b' /Params [1 2]')}))

write('embedded-subtype-params', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [(a.txt) 10 0 R (b.txt) 12 0 R] >> >>',
    more={10: b'<< /F (a.txt) /EF << /F 11 0 R >> >>',
          11: file_stream(b'caf\xe9 latin', subtype=b'(Text/Plain; Charset=ISO-8859-1)', extra=b' /Params << /Size 11 >>'),
          12: b'<< /F (b.txt) /EF << /F 13 0 R >> >>',
          13: file_stream(b'charset first', subtype=b'(charset=UTF-8;text/plain)')}))

# --- file attachment annotations -----------------------------------------
write('attachment', page_doc(
    page_extra=b' /Annots [10 0 R 13 0 R]',
    more={10: b'<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 10 10] /Name /Paperclip /Contents (after the file) /FS 11 0 R >>',
          11: b'<< /Type /Filespec /EF << /F 12 0 R >> >>',
          12: file_stream(b'attached text'),
          13: b'<< /Type /Annot /Subtype /Text /Rect [0 0 10 10] /Contents (second note) >>'}))

write('attachment-simple', page_doc(
    page_extra=b' /Annots [<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 1 1] /FS (x.txt) /Contents (simple spec) >>]'))

write('attachment-unknown', page_doc(
    page_extra=b' /Annots [<< /Type /Annot /Subtype /FileAttachment /Rect [0 0 1 1] /FS [1 2.50 /N] /Contents (lost) >> << /Type /Annot /Subtype /Text /Rect [0 0 1 1] /Contents (also lost) >>]'))

# --- form values -----------------------------------------------------------
def form_doc(fields, more, form_extra=b''):
    return page_doc(catalog_extra=b' /AcroForm << /Fields [' + fields + b']' + form_extra + b' >>', more=more)

write('form-stream-value', form_doc(b'10 0 R 12 0 R', {
    10: b'<< /FT /Tx /T (streamed) /V 11 0 R >>',
    11: stream(b'value from a stream', flate=True),
    12: b'<< /FT /Tx /T (broken) /V 13 0 R >>',
    13: stream(b'garbage', b' /Filter /FlateDecode')}))

write('form-button-digits', form_doc(b'10 0 R 11 0 R 12 0 R', {
    10: b'<< /FT /Btn /T (arabic) /V /#D9#A3 /Opt [(a) (b) (c) (d)] >>',
    11: b'<< /FT /Btn /T (fullwidth) /V /#EF#BC#91 /Opt [(a) (b) (c)] >>',
    12: b'<< /FT /Btn /T (letters) /V /#C3#A9 /Opt [(a)] >>'}))

write('form-tostring', form_doc(b'10 0 R', {
    10: b'<< /T (parent) /V [1 2.50 -.5 /N (s) true null 12 0 R 001.50 --3.5 0.00 1e2] /Kids [11 0 R] >>',
    11: b'<< /T (kid) /FT /Tx /V (k) >>',
    12: b'<< /A 1 >>'}))

write('form-tostring-dict', form_doc(b'10 0 R', {
    10: b'<< /T (parent) /V << /B [2 3 << /C (x) >>] /R 12 0 R /S 13 0 R >> /Kids [11 0 R] >>',
    11: b'<< /T (kid) /FT /Tx /V (k) >>',
    12: b'<< /A 1 /Z 99 0 R >>',
    13: stream(b'abc')}))

write('form-tostring-cycle', form_doc(b'10 0 R', {
    10: b'<< /T (parent) /V 12 0 R /Kids [11 0 R] >>',
    11: b'<< /T (kid) /FT /Tx /V (k) >>',
    12: b'<< /Self 12 0 R >>'}))

# --- the AcroForm fixup ---------------------------------------------------
write('fixup-shared-resources', page_doc(
    catalog_extra=b' /AcroForm << /Fields [] /DR 6 0 R >>',
    resources=b'6 0 R',
    content=b'BT /F1 12 Tf 10 100 Td (Before) Tj /ZaDb 12 Tf (abc) Tj ET',
    more={6: b'<< /Font << /F1 4 0 R >> >>'}))

write('fixup-shared-fonts', page_doc(
    catalog_extra=b' /AcroForm << /Fields [] /DR << /Font 7 0 R >> >>',
    resources=b'<< /Font 7 0 R >>',
    content=b'BT /F1 12 Tf 10 100 Td (Before) Tj /ZaDb 12 Tf (abc) Tj ET',
    more={7: b'<< /F1 4 0 R >>'}))

write('fixup-info', page_doc(
    catalog_extra=b' /AcroForm 8 0 R',
    info=8,
    more={8: b'<< /Fields [] /Title (shared form and info) /DA 5 >>'}))

write('fixup-font-integer', page_doc(
    catalog_extra=b' /AcroForm << /Fields [] /DR 6 0 R >>',
    resources=b'6 0 R',
    content=b'BT /ZaDb 12 Tf 10 100 Td (abc) Tj ET',
    more={6: b'<< /Font 3 >>'}))

# --- octal-escaped metadata -----------------------------------------------
write('octal-metadata', page_doc(info=8, more={
    8: b'<< /Title (\\\\376\\\\377\\\\000H\\\\000i) /Author (\\\\357\\\\273\\\\277abc) '
       b'/Subject (\\\\377\\\\376A\\\\000\\(x) /Keywords (\\\\376\\\\377\\\\000\\\\101\\\\000\\) tail) '
       b'/Custom (\\\\376\\\\377\\\\000Z) /Creator (\\\\376\\\\377) >>'}))


# --- XFA -------------------------------------------------------------------
def xfa_doc(xfa_obj, more=None):
    objects = {10: xfa_obj}
    if more:
        objects.update(more)
    return page_doc(catalog_extra=b' /AcroForm << /Fields [] /XFA 10 0 R >>', more=objects)


TEMPLATE = (b'<template xmlns="http://www.xfa.org/schema/xfa-template/2.8/">'
            b'<subform name="form1"><field name="TextField1"><caption><value><text>Name</text></value></caption>'
            b'<ui><textEdit/></ui></field>'
            b'<field name="Check"><ui><checkButton/></ui><items><integer>1</integer></items></field>'
            b'<draw name="d"><value><text>drawn</text></value></draw></subform></template>')
DATASETS = (b'<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data>'
            b'<form1><TextField1>Alice &amp; Bob</TextField1><Check>1</Check></form1>'
            b'</xfa:data></xfa:datasets>')
GOOD = b'<?xml version="1.0"?><xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">' + TEMPLATE + DATASETS + b'</xdp:xdp>'

write('xfa-good', xfa_doc(stream(GOOD)))
write('xfa-malformed', xfa_doc(stream(b'<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template><subform></xdp:xdp>')))
write('xfa-entity', xfa_doc(stream(b'<!DOCTYPE x [<!ENTITY e "ent">]><xdp>&e;' + TEMPLATE + b'</xdp>')))
write('xfa-array', xfa_doc(b'[(preamble) 11 0 R (template) 12 0 R (postamble) 13 0 R]', more={
    11: stream(b'<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">'),
    12: stream(TEMPLATE + DATASETS),
    13: stream(b'</xdp:xdp>'),
}))
write('xfa-empty', xfa_doc(stream(b'')))
write('xfa-string', xfa_doc(b'(not a stream)'))
T = b'http://www.xfa.org/schema/xfa-template/3.3/'
D = b'xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"'


def xdp(body):
    return stream(b'<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">' + body + b'</xdp:xdp>')


def expansions(n):
    return stream(b'<!DOCTYPE x [<!ENTITY a "a">]><x><text>' + b'&a;' * n + b'</text></x>')


write('xfa-expand-21', xfa_doc(expansions(21)))
write('xfa-expand-2600', xfa_doc(expansions(2600)))
write('xfa-expand-64001', xfa_doc(expansions(64001)))
write('xfa-external-dtd', xfa_doc(stream(b'<!DOCTYPE x SYSTEM "missing.dtd"><x><text>after</text></x>')))
write('xfa-external-entity', xfa_doc(stream(
    b'<!DOCTYPE x [<!ENTITY e SYSTEM "missing.txt">]><x><text>a&e;b</text></x>')))
write('xfa-undeclared', xfa_doc(stream(b'<x><text>a&nope;b</text></x>')))
write('xfa-element-content', xfa_doc(stream(
    b'<!DOCTYPE x [<!ELEMENT x (text)*><!ELEMENT text (#PCDATA|p)*><!ELEMENT p (#PCDATA)>]>'
    b'<x>\n <text>one <p>two</p> three</text>\n</x>')))
write('xfa-rich', xfa_doc(xdp(
    b'<template xmlns="' + T + b'"><subform>'
    b'<field name="A"><assist><toolTip>Tip <b>A</b></toolTip><speak>said</speak></assist></field>'
    b'<field name="B"><assist><toolTip>  </toolTip></assist><?PDF_OBJR 5 0 R?></field>'
    b'<field><caption/></field>'
    b'<field name="A"><assist><toolTip>second</toolTip></assist></field>'
    b'<exData contentType="text/html"><body xmlns="http://www.w3.org/1999/xhtml"><p>first</p>'
    b'<p>sec<![CDATA[ond & <cdata>]]></p>tail<!-- c --> end</body></exData>'
    b'<draw><value><text>   </text></value></draw>'
    b'<contents-richtext>r1<p>r2</p></contents-richtext>'
    b'</subform></template>'
    b'<xfa:datasets ' + D + b'><xfa:data><root><A>va<x>lue</x></A><B></B><C>c</C>'
    b'<A>again</A></root></xfa:data><other><A>outside</A></other></xfa:datasets>')))
write('xfa-old-template', xfa_doc(xdp(
    b'<template xmlns="http://www.xfa.org/schema/xfa-template/2.1/"><field name="F"/></template>'
    b'<t2 xmlns="xhttp://www.xfa.org/schema/xfa-template/2.1/"><field name="G"/></t2>'
    b'<field name="H"/>')))
write('xfa-broken-after-text', xfa_doc(xdp(
    b'<template xmlns="' + T + b'"><field name="F"/><text>kept<p>para</p>lost</text>'
    b'<text>unterminated</template>')))
write('xfa-utf16', xfa_doc(stream(
    '<?xml version="1.0" encoding="UTF-16"?><x><text>été 中</text></x>'.encode('utf-16'))))
write('xfa-latin1', xfa_doc(stream(
    b'<?xml version="1.0" encoding="ISO-8859-1"?><x><text>caf\xe9</text></x>')))
write('xfa-unbound-prefix', xfa_doc(stream(b'<x><text>t</text><y:z/></x>')))
write('xfa-flate-array', xfa_doc(b'[(a) 11 0 R (b) 12 0 R (c)]', more={
    11: stream(b'<x><text>flate', flate=True),
    12: b'(not a stream)',
}))
write('xfa-data-nested', xfa_doc(xdp(
    b'<template xmlns="' + T + b'"><field name="N1"/><field name="N2"/></template>'
    b'<xfa:datasets ' + D + b'><xfa:data><N1>v1</N1><xfa:data><N2>inner</N2></xfa:data>'
    b'<N2>v2</N2></xfa:data></xfa:datasets>')))
write('xfa-xml11', xfa_doc(stream(b'<?xml version="1.1"?><x><text>eleven\x85x</text></x>')))
write('xfa-trailing-junk', xfa_doc(stream(b'<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="' + T
    + b'"><field name="F"/><text>t</text></template></xdp:xdp>junk')))

def inner(text):
    return page_doc(content=b'BT /F1 12 Tf 10 100 Td (' + text + b') Tj ET')


# --- a HashMap bin that becomes a tree: 2^4 keys with one String hash ---
keys = []
for n in range(16):
    key = b''.join(b'Aa' if n >> bit & 1 else b'BB' for bit in range(4))
    keys.append(key)
order = [5, 12, 0, 9, 3, 14, 7, 1, 10, 6, 15, 2, 11, 4, 13, 8]
names = b''
more = {}
for position, k in enumerate(order):
    key = keys[k]
    names += b'(' + key + b') %d 0 R ' % (20 + position)
    more[20 + position] = b'<< /UF (' + key + b'.pdf) /EF << /F %d 0 R >> >>' % (60 + position)
    more[60 + position] = stream(inner(b'doc ' + key), b' /Type /EmbeddedFile /Subtype /application#2Fpdf')
write('embedded-tree', page_doc(
    catalog_extra=b' /Names << /EmbeddedFiles << /Names [' + names + b'] >> >>', more=more))


# --- XMP packets ---------------------------------------------------------
def xmp_body(title, extra=''):
    return ('<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF '
            'xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
            '<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" '
            'xmlns:xmp="http://ns.adobe.com/xap/1.0/">'
            '<dc:title><rdf:Alt><rdf:li xml:lang="x-default">' + title + '</rdf:li></rdf:Alt></dc:title>'
            + extra + '</rdf:Description></rdf:RDF></x:xmpmeta>')


def xmp_doc(packet):
    return page_doc(catalog_extra=b' /Metadata 10 0 R',
                      more={10: stream(packet, b' /Type /Metadata /Subtype /XML')})


write('xmp-utf16be', xmp_doc('<?xml version="1.0" encoding="UTF-16"?>'.encode('utf-16-be')
                             + xmp_body('café 中').encode('utf-16-be')))
write('xmp-utf16le-bom', xmp_doc(b'\xff\xfe' + ('<?xml version="1.0" encoding="UTF-16"?>'
                                                + xmp_body('le é')).encode('utf-16-le')))
write('xmp-latin1', xmp_doc(('<?xml version="1.0" encoding="ISO-8859-1"?>'
                             + xmp_body('café')).encode('latin-1')))
write('xmp-cp1252', xmp_doc(('<?xml version="1.0" encoding="windows-1252"?>'
                             + xmp_body('quote “x” €')).encode('cp1252')))
write('xmp-cp037', xmp_doc(('<?xml version="1.0" encoding="CP037"?>' + xmp_body('ebcdic')).encode('cp037')))
write('xmp-ucs4', xmp_doc(('<?xml version="1.0" encoding="UTF-32"?>' + xmp_body('four')).encode('utf-32-be')))
write('xmp-entity', xmp_doc(('<!DOCTYPE x [<!ENTITY e "entity text">]>'
                             + xmp_body('before &e; after')).encode()))
write('xmp-entity-only', xmp_doc(('<!DOCTYPE x [<!ENTITY e "entity text">]>'
                                  + xmp_body('&e;')).encode()))
write('xmp-cdata', xmp_doc(xmp_body('a<![CDATA[ <b> & ]]>c').encode()))
write('xmp-cdata-last', xmp_doc(xmp_body('text<![CDATA[cdata]]>').encode()))
write('xmp-comment', xmp_doc(xmp_body('one<!-- c -->two<?pi x?>three').encode()))
write('xmp-dates', xmp_doc(xmp_body('dates',
    '<xmp:CreateDate>٢٠٠١-02-03T04:05:06Z</xmp:CreateDate>'
    '<xmp:ModifyDate>0099-01-01T00:00:00Z</xmp:ModifyDate>'
    '<xmp:MetadataDate>12345-01-01</xmp:MetadataDate>'
    '<xmp:Rating>٣</xmp:Rating>').encode()))
write('xmp-date-format', xmp_doc(xmp_body('dates',
    '<xmp:CreateDate>Saturday, Feb 03, 2001</xmp:CreateDate>'
    '<xmp:ModifyDate>02/03/2001 04:05:06</xmp:ModifyDate>').encode()))


# --- info and signature dates ---------------------------------------------
def info_dates(created, modified):
    return page_doc(info=8, more={8: b'<< /CreationDate (' + created + b') /ModDate (' + modified + b') >>'})


write('info-date-zone', info_dates(b"D:20010203040506+15'00'", b'D:20010703040506 Australia/Lord_Howe'))
write('info-date-alpha', info_dates(b'Saturday, 03 Feb 01 04:05:06 PM', b'Sat Feb 03 04:05:06 EST 01'))
write('info-date-old', info_dates(b'D:15820101', b'D:0001'))
write('info-date-bad', info_dates(b'D:2001x', b'garbage'))
write('signature-date', page_doc(
    catalog_extra=b' /AcroForm << /Fields [10 0 R] >>',
    more={10: b'<< /FT /Sig /T (sig) /V << /Type /Sig /Name (n) /M (D:20010703040506 Pacific/Kiritimati) >> >>'}))
write('signature-date-alpha', page_doc(
    catalog_extra=b' /AcroForm << /Fields [10 0 R] >>',
    more={10: b'<< /FT /Sig /T (sig) /V << /Type /Sig /M (Saturday, Feb 03, 01 at 04:05PM) >> >>'}))

# --- XFA element-content whitespace inside a text element -------------------
write('xfa-space', page_doc(
    catalog_extra=b' /AcroForm << /Fields [] /XFA 10 0 R >>',
    more={10: stream(b'<!DOCTYPE x [<!ELEMENT x (text)*><!ELEMENT text (p)*><!ELEMENT p (#PCDATA)>]>'
                       b'<x><text>\n <p>one</p>\n <p>two</p>\n</text></x>')}))
# --- XFA names a fresh StAX reader's scanner fails to scan (XML 1.1) ---------
def xfa_text(name, body, encoding='utf-8'):
    write(name, page_doc(
        catalog_extra=b' /AcroForm << /Fields [] /XFA 10 0 R >>',
        more={10: stream(body.encode(encoding, 'surrogatepass'))}))


xfa_text('xfa11-colon-root', '<?xml version="1.1"?><:x><text>never</text></:x>')
xfa_text('xfa11-colon-element', '<?xml version="1.1"?><x><text>a</text><:b/></x>')
xfa_text('xfa11-colon-after-end', '<?xml version="1.1"?><x><y><text>a</text></y><:b/></x>')
xfa_text('xfa11-colon-attribute', '<?xml version="1.1"?><x><text>a</text><y :b="1"/></x>')
xfa_text('xfa11-colon-second-attribute', '<?xml version="1.1"?><x><text>a</text><y c="2" :b="1"/></x>')
xfa_text('xfa11-surrogate-element',
         '<?xml version="1.1" encoding="UTF-16BE"?><x><text>a</text><\ud800x/></x>', 'utf-16-be')
xfa_text('xfa11-surrogate-attribute',
         '<?xml version="1.1" encoding="UTF-16BE"?><x><text>a</text><y \ud800x="1"/></x>', 'utf-16-be')
print('written to', OUT)
