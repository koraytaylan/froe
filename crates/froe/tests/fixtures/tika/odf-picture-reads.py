"""The ODF picture read probes (odf-picture-reads.zip), whose outcomes the
pinned image decided (`OakParse`, scratch harness). Each picture ends where
its text ends, past the detector's 64 KiB prefix; a name without `-ok` has
its picture's CRC corrupted, so the zip stream throws at the read past the
picture's data. Also: CHM pictures (read whole, so `new HtmlParser()`'s
NoClassDefFoundError follows even a failing read) and ODTs holding them;
XLZ archives of 47 and 48 `.xlf` entries (the 48th nests
`SecureContentHandler` 100 deep); and an ODT whose picture is an ODT whose
own picture fails.

Run with Python 3.9: `python3 odf-picture-reads.py` (writes the zip beside it).
"""

import io, os, random, struct, sys, tempfile, zipfile
content = ('<?xml version="1.0" encoding="UTF-8"?>'
           '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
           'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
           '<office:body><office:text><text:p>Hi</text:p></office:text></office:body>'
           '</office:document-content>')

def package(path, name, picture, corrupt):
    with zipfile.ZipFile(path, 'w') as z:
        z.writestr(zipfile.ZipInfo('mimetype'), 'application/vnd.oasis.opendocument.text')
        z.writestr(zipfile.ZipInfo('content.xml'), content)
        info = zipfile.ZipInfo(name)
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, picture)
        z.writestr(zipfile.ZipInfo('after.txt'), 'x')
    if not corrupt:
        return
    data = bytearray(open(path, 'rb').read())
    at = 0
    while True:
        name_len, extra_len = struct.unpack_from('<HH', data, at + 26)
        size, = struct.unpack_from('<I', data, at + 18)
        if bytes(data[at + 30:at + 30 + name_len]) == name.encode():
            crc, = struct.unpack_from('<I', data, at + 14)
            struct.pack_into('<I', data, at + 14, crc ^ 1)
            break
        at += 30 + name_len + extra_len + size
    open(path, 'wb').write(bytes(data))


FIX = os.path.dirname(os.path.abspath(__file__))
out = tempfile.mkdtemp()
os.makedirs(out, exist_ok=True)
rng = random.Random(7)


def words(n):
    return ' '.join('w%05d%s' % (i, ''.join(rng.choice('abcdefghij') for _ in range(4))) for i in range(n))


def emit(name, ext, data, both=True):
    package(f'{out}/{name}.odt', f'Pictures/a.{ext}', data, True)
    if both:
        package(f'{out}/{name}-ok.odt', f'Pictures/a.{ext}', data, False)


# AFM: comments, ending with EndFontMetrics and one newline, or none.
afm = zipfile.ZipFile(FIX + '/afm.zip').read('0010-std.bin').decode('latin-1')
head, rest = afm.split('\n', 1)
comments = ''.join('Comment %s\n' % words(3) for _ in range(400))
body = head + '\n' + comments + rest
body = body[:body.rindex('EndFontMetrics')] + 'EndFontMetrics'
emit('afm-nl', 'afm', (body + '\n').encode('latin-1'))
emit('afm-nonl', 'afm', body.encode('latin-1'), both=False)
emit('afm-2nl', 'afm', (body + '\n\n').encode('latin-1'), both=False)

# MIDI: one track of text events, ending at the end-of-track event.
events = b''
i = 0
while len(events) < 70000:
    text = ('lyric %05d ' % i).encode() * 8
    events += b'\x00\xff\x01' + bytes([len(text)]) + text
    i += 1
events += b'\x00\xff\x2f\x00'
midi = b'MThd' + struct.pack('>IHHH', 6, 0, 1, 96) + b'MTrk' + struct.pack('>I', len(events)) + events
emit('midi', 'mid', midi)

# WordPerfect 5.1: the corpus document, then paragraphs to the end.
wp = zipfile.ZipFile(FIX + '/wordperfect.zip').read('0103.bin')
extra = b''
while len(wp) + len(extra) < 70000:
    extra += words(8).encode() + b'\x0a'
emit('wp-par', 'wpd', wp + extra)
emit('wp-text', 'wpd', wp + extra + b'tail', both=False)

# MIF: the corpus document, then strings to the end.
mif = zipfile.ZipFile(FIX + '/mif.zip').read('0454.bin')
lines = b''
while len(mif) + len(lines) < 70000:
    lines += b"<String `" + words(4).encode() + b"'>\r\n"
emit('mif-crlf', 'mif', mif + lines)
emit('mif-part', 'mif', mif + lines + b"<String `tail'>", both=False)

# ANPA: a Reuters message whose body runs to the given size.
seed = zipfile.ZipFile(FIX + '/anpa.zip').read('0411-long.bin')
body = seed[seed.index(b'\x02') + 1:seed.index(b'\x03')]


def anpa(total, etx_at=None):
    head = b'\x01hdr Reuters\x02'
    tail = b'\x03x\x04'
    fill = (body * (total // len(body) + 2))
    if etx_at is None:
        data = head + fill[:total - len(head) - len(tail)] + tail
    else:
        data = head + fill[:etx_at - len(head)] + tail
        data += fill[:total - len(data)]
    assert len(data) == total, (len(data), total)
    return data


emit('anpa-70k', 'anpa', anpa(70000))
emit('anpa-600k', 'anpa', anpa(600000))
emit('anpa-512k', 'anpa', anpa(524288))
emit('anpa-etx', 'anpa', anpa(600000, etx_at=520000))

# Nested containers: one large entry last, then a small central directory.
def nested_zip(entries):
    import io
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as z:
        for name, data, method in entries:
            info = zipfile.ZipInfo(name)
            info.compress_type = method
            z.writestr(info, data)
    return buf.getvalue()


nested_content = ('<?xml version="1.0" encoding="UTF-8"?>'
           '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
           'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text>'
           + ''.join('<text:p>%s</text:p>' % words(6) for _ in range(1500))
           + '</office:text></office:body></office:document-content>')
odt = nested_zip([('mimetype', b'application/vnd.oasis.opendocument.text', zipfile.ZIP_STORED),
                  ('content.xml', nested_content.encode(), zipfile.ZIP_STORED)])
emit('nested-odt', 'odt', odt)
xlf = ('<?xml version="1.0"?><xliff version="1.2" xmlns="urn:oasis:names:tc:xliff:document:1.2">'
       '<file original="f" source-language="en" datatype="plaintext"><body>'
       + ''.join('<trans-unit id="%d"><source>%s</source></trans-unit>' % (i, words(6)) for i in range(1200))
       + '</body></file></xliff>')
xlz = nested_zip([('a.xlf', xlf.encode(), zipfile.ZIP_STORED)])
emit('nested-xlz', 'xlz', xlz)


# XLZ archives of n .xlf entries.
xlf_doc = ('<?xml version="1.0"?><xliff version="1.2" xmlns="urn:oasis:names:tc:xliff:document:1.2">'
           '<file original="f" source-language="en" datatype="plaintext"><body>'
           '<trans-unit id="1"><source>x</source></trans-unit></body></file></xliff>')
for n in (47, 48):
    with zipfile.ZipFile(f'{out}/xlz-{n}.xlz', 'w') as z:
        for i in range(n):
            z.writestr(zipfile.ZipInfo(f'e{i:03}.xlf'), xlf_doc)

# An ODT whose picture is an ODT whose text picture fails.
def inner_odt(text, picture_name, picture, bad):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as z:
        z.writestr(zipfile.ZipInfo('mimetype'), 'application/vnd.oasis.opendocument.text')
        z.writestr(zipfile.ZipInfo('content.xml'), content.replace('>Hi<', '>%s<' % text))
        info = zipfile.ZipInfo(picture_name)
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, picture)
        z.writestr(zipfile.ZipInfo('after.txt'), 'x')
    path = os.path.join(out, 'inner.tmp')
    open(path, 'wb').write(buf.getvalue())
    if bad:
        package_corrupt(path, picture_name)
    return open(path, 'rb').read()


def package_corrupt(path, name):
    data = bytearray(open(path, 'rb').read())
    at = 0
    while True:
        name_len, extra_len = struct.unpack_from('<HH', data, at + 26)
        size, = struct.unpack_from('<I', data, at + 18)
        if bytes(data[at + 30:at + 30 + name_len]) == name.encode():
            crc, = struct.unpack_from('<I', data, at + 14)
            struct.pack_into('<I', data, at + 14, crc ^ 1)
            break
        at += 30 + name_len + extra_len + size
    open(path, 'wb').write(bytes(data))


text_lines = ''.join('line %06d of the failing text picture\n' % i for i in range(4000)).encode()
inner = inner_odt('Inner', 'Pictures/a.txt', text_lines, True)
open(f'{out}/odt-in-odt.odt', 'wb').write(inner_odt('Outer', 'Pictures/b.odt', inner, False))

# DBF: more than 20 bytes of character data in the first ten rows.
rows = 8000
header = bytes([3, 100, 1, 1]) + struct.pack('<IHH', rows, 32 + 32 + 1, 1 + 16) + bytes(20)
field = b'WORD'.ljust(11, b'\0') + b'C' + bytes(4) + bytes([16, 0]) + bytes(14)
dbf = header + field + b'\r' + b''.join(b' ' + (b'word%05d' % i).ljust(16) for i in range(rows)) + b'\x1a'
emit('dbf', 'dbf', dbf, both=False)

# CHM: a file the extractor reads, after which `new HtmlParser()` throws
# NoClassDefFoundError, and one whose ITSF version it refuses; and ODTs
# holding the refused one's packages as their picture.
chm = zipfile.ZipFile(FIX + '/chm.zip').read('0000.bin') + bytes(range(256)) * 300
emit('chm', 'chm', chm)
emit('chm-v9', 'chm', chm[:4] + bytes([9, 0, 0, 0]) + chm[8:])
for name in ('chm-v9', 'chm-v9-ok'):
    package(f'{out}/{name}-in-odt.odt', 'Pictures/a.odt', open(f'{out}/{name}.odt', 'rb').read(), False)

KEEP = ['dbf.odt', 'afm-nl.odt', 'afm-nonl.odt', 'anpa-70k.odt', 'anpa-70k-ok.odt', 'anpa-512k-ok.odt',
        'anpa-600k.odt', 'midi.odt', 'mif-crlf.odt', 'wp-par.odt', 'nested-xlz.odt',
        'xlz-47.xlz', 'xlz-48.xlz', 'odt-in-odt.odt', 'chm.odt', 'chm-ok.odt', 'chm-v9.odt',
        'chm-v9-ok.odt', 'chm-v9-in-odt.odt', 'chm-v9-ok-in-odt.odt']
target = os.path.join(FIX, 'odf-picture-reads.zip')
with zipfile.ZipFile(target, 'w') as z:
    for name in KEEP:
        z.writestr(zipfile.ZipInfo(name), open(os.path.join(out, name), 'rb').read())
