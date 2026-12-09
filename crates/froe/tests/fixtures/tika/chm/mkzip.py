"""Packs a vector directory's NAME.bin/.type/.encoding/.expected into a deflated zip.

Usage: mkzip.py DIR OUT.zip  (sorted names, fixed timestamps: reproducible)."""
import os, sys, zipfile
d, out = sys.argv[1], sys.argv[2]
names = sorted(n for n in os.listdir(d) if n.rsplit('.', 1)[-1] in ('bin', 'type', 'encoding', 'expected'))
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for n in names:
        info = zipfile.ZipInfo(n, date_time=(2026, 12, 9, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = 0o644 << 16
        with open(os.path.join(d, n), 'rb') as f:
            z.writestr(info, f.read(), compresslevel=9)
