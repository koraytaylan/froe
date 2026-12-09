#!/usr/bin/env python3
"""Detection vectors for froe's port of the image's default detector.

Usage: gen_mime.py <tika-mimetypes.xml> <out-dir> [count]

Each NAME.bin is the resourceName on its first line (empty for none), a
newline, then the content; detect.jsp writes NAME.expected, the type the
running image's TikaConfig.getDefaultConfig().getDetector() gives. Seed
20261215. The inputs aim at every magic, root-XML element and glob of the
registry, the XML/HTML fallbacks, TextDetector, and the URI forms of the
name.
"""
import os, random, re, sys
import xml.etree.ElementTree as ET

SEED = 20261215

def decode_string(value, kind):
    if value.startswith('0x'):
        return bytes(int(value[2 + 2 * i:4 + 2 * i], 16) for i in range((len(value) - 2) // 2))
    out = []
    i = 0
    while i < len(value):
        c = value[i]
        if c == '\\' and i + 1 < len(value):
            n = value[i + 1]
            if n == '\\': out.append(92); i += 2; continue
            if n == 'x': out.append(int(value[i + 2:i + 4], 16)); i += 4; continue
            if n == 'r': out.append(13); i += 2; continue
            if n == 'n': out.append(10); i += 2; continue
            j = i + 1
            while j < i + 4 and j < len(value) and value[j].isdigit(): j += 1
            out.append(int('0' + value[i + 1:j], 8) & 0xFF if j > i + 1 else 0); i = j; continue
        out.append(ord(c) & 0xFF); i += 1
    data = bytes(out)
    if kind == 'unicodeLE':
        return b''.join(bytes([b, 0]) for b in data)
    if kind == 'unicodeBE':
        return b''.join(bytes([0, b]) for b in data)
    return data

def decode_value(value, kind):
    if value is None: return None
    digits, radix = (value[2:], 16) if value.startswith('0x') else (value, 8)
    if kind in ('string', 'regex', 'unicodeLE', 'unicodeBE'): return decode_string(value, kind)
    if kind == 'stringignorecase': return decode_string(value.lower(), kind)
    try:
        i = int(digits, radix)
    except ValueError:
        return b''
    if kind in ('host16', 'little16'): return bytes([i & 0xFF, (i >> 8) & 0xFF])
    if kind == 'big16': return bytes([(i >> 8) & 0xFF, i & 0xFF])
    if kind in ('host32', 'little32'): return i.to_bytes(4, 'little', signed=False) if i >= 0 else (i & 0xFFFFFFFF).to_bytes(4, 'little')
    if kind == 'big32': return (i & 0xFFFFFFFF).to_bytes(4, 'big')
    return digits.encode()

def place(buf, rng, match):
    kind = match.get('type', 'string')
    value = match.get('value')
    if value is None:
        return
    offset = match.get('offset', '0')
    begin, _, end = offset.partition(':')
    begin = int(begin); end = int(end) if end else begin
    at = rng.randint(begin, min(end, begin + 300))
    if kind == 'regex':
        text = regex_sample(value)
        pattern = text
    else:
        pattern = decode_value(value, kind) or b''
        mask = decode_value(match.get('mask'), kind)
        if mask:
            pattern = bytes((p & m) | (rng.randrange(256) & ~m & 0xFF) for p, m in zip(pattern.ljust(len(mask), b'\0'), mask))
        if kind == 'stringignorecase' and rng.random() < 0.5:
            pattern = pattern.upper()
    if len(buf) < at + len(pattern):
        buf.extend(rng.randrange(256) if rng.random() < 0.5 else 0 for _ in range(at + len(pattern) - len(buf)))
    buf[at:at + len(pattern)] = pattern

def regex_sample(value):
    samples = {
        'JAVA PROFILE': b'JAVA PROFILE 1.0.2\x00',
        'graph': b'digraph G { a -> b }',
        'function': b'function abc(x) {}',
        'DKIM': b'DKIM-Signature: v=1',
        'TRUEVISION': b'TRUEVISION-XFILE.\x00',
    }
    for key, sample in samples.items():
        if key in value or (key == 'TRUEVISION' and '\\x54\\x52\\x55' in value):
            return sample
    return b'\x03' + bytes(range(1, 60))

def walk(match, rng, buf):
    place(buf, rng, match)
    children = [c for c in match if c.tag == 'match']
    if children:
        if match.get('minShouldMatch'):
            for child in rng.sample(children, min(len(children), int(match.get('minShouldMatch')) + rng.randint(-1, 1))):
                walk(child, rng, buf)
        else:
            walk(rng.choice(children), rng, buf)

def main():
    rng = random.Random(SEED)
    root = ET.parse(sys.argv[1]).getroot()
    out = sys.argv[2]
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 1600
    os.makedirs(out, exist_ok=True)
    types = list(root.iter('mime-type'))
    magic_types = [t for t in types if t.find('magic') is not None]
    roots = [(t.get('type'), r.get('namespaceURI'), r.get('localName')) for t in types for r in t.findall('root-XML')]
    globs = [g.get('pattern') for t in types for g in t.findall('glob')]
    exts = [g[2:] for g in globs if g.startswith('*.') and '*' not in g[1:] and '?' not in g and '[' not in g]
    names = [g for g in globs if not any(c in g for c in '*?[')]

    def a_name():
        r = rng.random()
        ext = rng.choice(exts)
        if r < 0.25: return ''
        if r < 0.55: return 'Pictures/1000%04d.%s' % (rng.randrange(10000), ext)
        if r < 0.62: return 'Pictures/p.' + ext.upper()
        if r < 0.67: return 'Pictures/' + rng.choice(names)
        if r < 0.72: return rng.choice(['Pictures/a b.%s', 'Pictures/x%%41.%s', 'Pictures/%%E2%%82%%AC.%s', 'Pictures/q.%s?x=1',
                                        'Pictures/f.%s#frag', 'http:Pictures/a.%s', 'http:/Pictures/a.%s', 'x:Pictures/a.%s',
                                        'Pictures/bad%%zz.%s', 'Pictures/é.%s', 'Pictures/[1].%s', 'Pictures/', '1:Pictures/a.%s',
                                        'Pictures/a.%s/', 'Pictures/%%C3.%s']).replace('%s', ext)
        if r < 0.80: return 'Pictures/noext'
        if r < 0.90: return 'Pictures/x.' + rng.choice(['svg', 'xml', 'png', 'jpg', 'gif', 'wmf', 'emf', 'svm', 'bmp', 'tif', 'pdf', 'txt', 'html', 'odt', 'zip'])
        return 'Thumbnails/thumbnail.png'

    def content(i):
        r = rng.random()
        buf = bytearray()
        if r < 0.55:
            t = rng.choice(magic_types)
            magic = rng.choice(t.findall('magic'))
            matches = [m for m in magic if m.tag == 'match']
            walk(rng.choice(matches), rng, buf)
            if rng.random() < 0.7:
                buf.extend(rng.randrange(256) for _ in range(rng.randrange(64)))
            return bytes(buf)
        if r < 0.75:
            kind, ns, local = rng.choice(roots) if rng.random() < 0.8 else ('', rng.choice(['', 'urn:x']), rng.choice(['a', 'html', 'svg', 'rdf']))
            local = local or 'root'
            decl = rng.choice(['', '<?xml version="1.0"?>', '<?xml version="1.0" encoding="UTF-8"?>\n', '<?xml version="1.0" encoding="ISO-8859-1"?>', '<!-- c -->'])
            nsdecl = ' xmlns="%s"' % ns if ns else ''
            if ns and rng.random() < 0.3:
                nsdecl = ' xmlns:p="%s"' % ns; local = 'p:' + local
            body = rng.choice(['', 'text', '<b>x</b>', 'caf\xe9', '<title>T</title>'])
            doc = '%s<%s%s>%s</%s>' % (decl, local, nsdecl, body, local)
            data = doc.encode('utf-8')
            if rng.random() < 0.1: data = data[:rng.randrange(len(data))]
            if rng.random() < 0.08: data = data + b'\xff\xfe\x80'
            if rng.random() < 0.05: data = b'\xef\xbb\xbf' + data
            return data
        if r < 0.82:
            return rng.choice([b'<html><body>hi</body></html>', b'<!DOCTYPE html><p>x', b'<?xml version="1.0"?>\n<html xmlns="http://www.w3.org/1999/xhtml"/>',
                               b'<?xml version="1.0"?>', b'<?xml version="1.0"?><!-- only -->', b'<?xml ', b'<?xml version="1.0"?>\x80\x81'])
        if r < 0.92:
            alphabet = rng.choice([b'abc def\n\t', 'é€ab'.encode('utf-8'), bytes(range(0x20, 0x7F)), bytes(range(0, 0x20)), bytes(range(0x80, 0x100)), b'a\x00b'])
            return bytes(rng.choice(alphabet) for _ in range(rng.randrange(1, 2000)))
        return bytes(rng.randrange(256) for _ in range(rng.randrange(0, 600)))

    for i in range(count):
        name = a_name()
        data = content(i)
        with open(os.path.join(out, 'mime-%04d.bin' % i), 'wb') as f:
            f.write(name.encode('utf-8') + b'\n' + data)

if __name__ == '__main__':
    main()
