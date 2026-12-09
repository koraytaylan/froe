import sys
sup, iana = [], []
for line in open(sys.argv[1]):
    a, b = line.split()
    (iana.append(b) if a == 'iana' else sup.append((a, b)))
sup.sort(key=lambda t: t[0].encode())
iana = sorted(set(iana), key=lambda s: s.encode())
out = ['//! The names `HtmlEncodingDetector` can resolve in the image, dumped there',
       '//! with `DumpHtmlCharsets.java` (see `tests/fixtures/tika/mif/README.md`):',
       '//! every name or alias of `Charset.availableCharsets()` of Temurin 21.0.10',
       '//! that a `charset=` value can spell (`[-_:.a-z0-9]+`, lower-cased, since the',
       '//! JDK\'s lookup ignores case) with the charset Tika\'s',
       '//! `CharsetUtils.forName` resolves it to.', '',
       '/// `(name, canonical name)`, sorted by name.',
       'pub(super) const SUPPORTED: &[(&str, &str)] = &[']
out += ['    ("%s", "%s"),' % t for t in sup]
out.append('];')
open(sys.argv[2], 'w').write('\n'.join(out) + '\n')
out = ['//! tika-parsers 1.28.5\'s `StandardCharsets_unsupported_by_IANA.txt`,',
       '//! lower-cased, as `HtmlEncodingDetector` reads it (dumped with',
       '//! `DumpHtmlCharsets.java`).', '',
       '/// The names `HtmlEncodingDetector` skips, sorted.',
       'pub(super) const UNSUPPORTED_BY_IANA: &[&str] = &[']
for i in range(0, len(iana), 6):
    out.append('    ' + ' '.join('"%s",' % s for s in iana[i:i+6]))
out.append('];')
open(sys.argv[3], 'w').write('\n'.join(out) + '\n')
