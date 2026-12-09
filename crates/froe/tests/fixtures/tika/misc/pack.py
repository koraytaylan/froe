"""Packs a corpus directory into the deflated zip tests/tika_leaf reads.
Usage: python3 pack.py <vector-dir> <out.zip> [<kind>=<stride> ...]
Takes every NNNN-KIND.bin with its .type, .encoding and .expected (flat
names, sorted, fixed timestamps, so the archive is reproducible). A
<kind>=<stride> argument thins that kind (the stem after NNNN-) to every
stride-th vector, its first included; the corpus README records the
strides used."""
import os
import sys
import zipfile

src, out = sys.argv[1], sys.argv[2]
strides = dict((k, int(v)) for k, v in (a.split("=") for a in sys.argv[3:]))
stems = sorted(f[:-4] for f in os.listdir(src) if f.endswith(".bin"))
seen, keep = {}, []
for stem in stems:
    kind = stem.split("-", 1)[1] if "-" in stem else stem
    ordinal = seen.get(kind, 0)
    seen[kind] = ordinal + 1
    if ordinal % strides.get(kind, 1) == 0:
        keep.append(stem)
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
    for stem in keep:
        for extension in ("bin", "encoding", "expected", "type"):
            path = os.path.join(src, stem + "." + extension)
            if not os.path.exists(path):
                continue
            info = zipfile.ZipInfo(stem + "." + extension, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            with open(path, "rb") as f:
                archive.writestr(info, f.read(), compresslevel=9)
print(out, len(keep), os.path.getsize(out))
