"""ODF text documents for crates/froe/src/tika/odf/tests.rs: bomb.odt, whose
picture's text meets SecureContentHandler, and crc.odt, whose picture entry
(150 022 bytes of text, deflated) fails its CRC after the detector's prefix.
Usage: python3 -I odf-picture-probes.py OUT (then rename to odf-picture-*.odt)."""
import struct, sys, zipfile, zlib, os
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
content = ('<?xml version="1.0" encoding="UTF-8"?>'
           '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
           'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
           '<office:body><office:text><text:p>Hi</text:p></office:text></office:body>'
           '</office:document-content>')

def package(path, picture):
    with zipfile.ZipFile(path, 'w') as z:
        z.writestr(zipfile.ZipInfo('mimetype'), 'application/vnd.oasis.opendocument.text')
        z.writestr(zipfile.ZipInfo('content.xml'), content)
        info = zipfile.ZipInfo('Pictures/a.txt')
        info.compress_type = zipfile.ZIP_DEFLATED
        z.writestr(info, picture)
        z.writestr(zipfile.ZipInfo('after.txt'), 'x')

package(os.path.join(out, 'bomb.odt'), b'<meta charset="UTF-8">' + b'a' * 3_000_000)
words = b'<meta charset="UTF-8">' + b''.join(b'word%05d ' % i for i in range(15_000))
path = os.path.join(out, 'crc.odt')
package(path, words)
data = bytearray(open(path, 'rb').read())
# Corrupt the picture's CRC in its local header.
at = 0  # the first local header
while True:
    name_len, = struct.unpack_from('<H', data, at + 26)
    extra_len, = struct.unpack_from('<H', data, at + 28)
    name = bytes(data[at + 30:at + 30 + name_len])
    size, = struct.unpack_from('<I', data, at + 18)
    if name == b'Pictures/a.txt':
        crc, = struct.unpack_from('<I', data, at + 14)
        struct.pack_into('<I', data, at + 14, crc ^ 1)
        break
    at = at + 30 + name_len + extra_len + size
open(path, 'wb').write(bytes(data))
print(len(words))
