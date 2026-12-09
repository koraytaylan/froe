import sys
rows = {}
intl = None
for line in open(sys.argv[1]):
    f = line.split()
    if f[0] == 'INTL':
        intl = f[1:]
    else:
        rows[(f[0], int(f[1]))] = f[2:]
out = []
out.append('//! The character tables of Tika 1.28.5\'s `WP5Charsets` and `WP6Charsets`,')
out.append('//! dumped from the image\'s classes (`DumpWpCharsets.java` in the fixture')
out.append('//! directory): `EXTENDED_CHARSETS` per character set, and')
out.append('//! `DEFAULT_EXTENDED_INTL_CHARS`.')
out.append('')
def arr(name, vals, doc):
    out.append('/// ' + doc)
    out.append('const %s: &[u16] = &[' % name if name != 'INTL' else 'pub(super) const INTL: [u16; %d] = [' % len(vals))
    for i in range(0, len(vals), 12):
        out.append('    ' + ', '.join('0x' + v for v in vals[i:i+12]) + ',')
    out.append('];')
    out.append('')
arr('INTL', intl, '`WP6Charsets.DEFAULT_EXTENDED_INTL_CHARS`: the characters of codes 0–32 in a 6+ document area.')
for (cls, ver) in (('WP6Charsets', 6), ('WP5Charsets', 5)):
    names = []
    for i in range(100):
        if (cls, i) not in rows: break
        vals = rows[(cls, i)]
        if ver == 5 and vals == rows.get(('WP6Charsets', i)):
            names.append('WP6_%d' % i)
            continue
        arr('WP%d_%d' % (ver, i), vals, '`%s.EXTENDED_CHARSETS[%d]`.' % (cls, i))
        names.append('WP%d_%d' % (ver, i))
    out.append('/// `%s.EXTENDED_CHARSETS`.' % cls)
    out.append('pub(super) const WP%d: [&[u16]; %d] = [%s];' % (ver, len(names), ', '.join(names)))
    out.append('')
open(sys.argv[2], 'w').write('\n'.join(out).rstrip() + '\n')
