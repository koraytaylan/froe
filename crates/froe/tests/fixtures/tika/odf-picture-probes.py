"""ODF text documents for crates/froe/src/tika/odf/tests.rs, each with one
deflated picture between content.xml and a last entry:

- bomb.odt: 3 000 022 chars of text, which meet SecureContentHandler;
- crc.odt: 150 022 bytes of text whose entry fails its CRC;
- svgcrc.odt: an SVG of 198 067 bytes whose entry fails its CRC;
- mbox.odt, rtf.odt: an mbox of 250 messages (233 250 bytes) and an RTF
  document (180 013 bytes) whose entries fail their CRC;
- band-ok.odt, band-bomb.odt: 20 000 hex digits then 1 540 972 (1 540 974)
  'a's, either side of the point where SecureContentHandler's ratio
  fires as the parser reads the entry.

Usage: python3 -I odf-picture-probes.py OUT (then rename to
odf-picture-*.odt)."""
import os, random, struct, sys, zipfile
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
content = ('<?xml version="1.0" encoding="UTF-8"?>'
           '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
           'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
           '<office:body><office:text><text:p>Hi</text:p></office:text></office:body>'
           '</office:document-content>')


def package(path, name, picture, corrupt=False):
    with zipfile.ZipFile(path, 'w') as z:
        z.writestr(zipfile.ZipInfo('mimetype'), 'application/vnd.oasis.opendocument.text')
        z.writestr(zipfile.ZipInfo('content.xml'), content)
        info = zipfile.ZipInfo(name)
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, picture)
        z.writestr(zipfile.ZipInfo('after.txt'), 'x')
    if not corrupt:
        return
    # Flip a bit of the picture's CRC in its local header.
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


meta = b'<meta charset="UTF-8">'
package(os.path.join(out, 'bomb.odt'), 'Pictures/a.txt', meta + b'a' * 3_000_000)
words = meta + b''.join(b'word%05d ' % i for i in range(15_000))
package(os.path.join(out, 'crc.odt'), 'Pictures/a.txt', words, corrupt=True)
svg = (b'<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg">'
       + b''.join(b'<text>word%05d</text>' % i for i in range(9000)) + b'</svg>')
package(os.path.join(out, 'svgcrc.odt'), 'Pictures/a.svg', svg, corrupt=True)
rng = random.Random(7)
noise = ''.join(rng.choice('0123456789abcdef') for _ in range(20_000)).encode()
for name, count in (('band-ok', 1_540_972), ('band-bomb', 1_540_974)):
    package(os.path.join(out, name + '.odt'), 'Pictures/a.txt', meta + noise + b'a' * count)
mbox = b''.join(
    b'From a@b.c Mon Jan  1 00:00:00 2000\nSubject: s%04d\n\n' % i
    + b''.join(b'line %05d of message\n' % j for j in range(40)) + b'\n'
    for i in range(250))
package(os.path.join(out, 'mbox.odt'), 'Pictures/a.mbox', mbox, corrupt=True)
rtf = b'{\\rtf1\\ansi ' + b''.join(b'word%05d \\par\n' % i for i in range(12000)) + b'}'
package(os.path.join(out, 'rtf.odt'), 'Pictures/a.rtf', rtf, corrupt=True)
