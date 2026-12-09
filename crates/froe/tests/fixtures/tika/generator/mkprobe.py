"""Writes one small, well-formed probe input per text-capable parser, plus a
garbage input for every other parser, into work/probe with .type sidecars."""
import io, os, re, sys, zipfile, collections

root = sys.argv[1]
registry = sys.argv[2]
out = os.path.join(root, "work", "probe")
os.makedirs(out, exist_ok=True)

def put(stem, ext, data, mime):
    with open(os.path.join(out, stem + "." + ext), "wb") as f:
        f.write(data if isinstance(data, bytes) else data.encode("utf-8"))
    with open(os.path.join(out, stem + ".type"), "w") as f:
        f.write(mime)

def zipped(entries):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in entries:
            z.writestr(name, data)
    return buffer.getvalue()

ODT_CONTENT = ('<?xml version="1.0" encoding="UTF-8"?><office:document-content '
    'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" '
    'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text>'
    '<text:p>hello odt</text:p></office:text></office:body></office:document-content>')
put("a01-plain", "bin", "hello plain\nsecond line\n", "text/plain")
put("a02-csv", "bin", "a,b\n1,2\n", "text/csv")
put("a03-xml", "bin", '<?xml version="1.0"?><root><p>hello xml</p></root>', "application/xml")
put("a04-svg", "bin", '<svg xmlns="http://www.w3.org/2000/svg"><title>t</title><text>hello svg</text></svg>', "image/svg+xml")
put("a05-odt", "bin", zipped([("mimetype", "application/vnd.oasis.opendocument.text"), ("content.xml", ODT_CONTENT)]),
    "application/vnd.oasis.opendocument.text")
put("a06-fodt", "bin", ODT_CONTENT.replace("office:document-content", "office:document"),
    "application/vnd.oasis.opendocument.flat.text")
put("a07-mbox", "bin", "From a@b Mon Jan  1 00:00:00 2024\nSubject: hi\nFrom: a@b\n\nhello mbox\n", "application/mbox")
put("a08-fb2", "bin", '<?xml version="1.0"?><FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><body><section><p>hello fb</p></section></body></FictionBook>',
    "application/x-fictionbook+xml")
put("a09-xliff", "bin", '<?xml version="1.0"?><xliff version="1.2"><file source-language="en"><body><trans-unit id="1"><source>hello xliff</source></trans-unit></body></file></xliff>',
    "application/x-xliff+xml")
put("a10-afm", "bin", "StartFontMetrics 4.1\nFontName Probe\nFullName Probe Font\nComment hello afm\nStartCharMetrics 1\nC 32 ; WX 250 ; N space ; B 0 0 0 0 ;\nEndCharMetrics\nEndFontMetrics\n",
    "application/x-font-adobe-metric")
put("a11-dif", "bin", '<?xml version="1.0"?><DIF><Entry_ID>x</Entry_ID><Entry_Title>hello dif</Entry_Title></DIF>', "application/dif+xml")
put("a12-wordml", "bin", '<?xml version="1.0"?><w:wordDocument xmlns:w="http://schemas.microsoft.com/office/word/2003/wordml"><w:body><w:p><w:r><w:t>hello wordml</w:t></w:r></w:p></w:body></w:wordDocument>',
    "application/vnd.ms-wordml")
put("a13-sml", "bin", '<?xml version="1.0"?><Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"><Worksheet><Table><Row><Cell><Data>hello sml</Data></Cell></Row></Table></Worksheet></Workbook>',
    "application/vnd.ms-spreadsheetml")
put("a14-anpa", "bin", "\x16\x16\x01hello anpa\x02body text\x03", "text/vnd.iptc.anpa")
put("a15-tsv", "bin", "a\tb\n1\t2\n", "text/tsv")

text = open(registry).read()
pairs = re.findall(r'\("([^"]+)", "([^"]+)"\)', text)
first = collections.OrderedDict()
for mime, parser in pairs:
    first.setdefault(parser, mime)
for index, (parser, mime) in enumerate(first.items()):
    put("z%02d-%s" % (index, parser.replace(".", "_")), "bin", "hello garbage\n", mime)
print(len(os.listdir(out)))
