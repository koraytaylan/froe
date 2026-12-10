"""An ODF text document with a 300 MiB picture of zeros (deflated)."""
import sys, zipfile, zlib
out = sys.argv[1]
content = ('<?xml version="1.0" encoding="UTF-8"?>'
           '<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
           'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">'
           '<office:body><office:text><text:p>Hello big</text:p></office:text></office:body>'
           '</office:document-content>')
with zipfile.ZipFile(out, 'w') as z:
    z.writestr(zipfile.ZipInfo('mimetype'), 'application/vnd.oasis.opendocument.text')
    z.writestr(zipfile.ZipInfo('content.xml'), content)
    info = zipfile.ZipInfo('Pictures/zero.bin')
    info.compress_type = zipfile.ZIP_DEFLATED
    with z.open(info, 'w', force_zip64=True) as f:
        chunk = b'\0' * (1 << 20)
        for _ in range(300):
            f.write(chunk)
    z.writestr(zipfile.ZipInfo('after.txt'), 'x')
