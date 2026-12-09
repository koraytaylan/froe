#!/usr/bin/env python3
"""Packs a corpus directory's flat vector files into the deflated archive
tests/tika_leaf reads: python3 zip_vectors.py DIR OUT.zip

Every NAME.bin/.type/.encoding/.expected/.meta file of DIR goes in, sorted
by name, with a fixed timestamp so that the archive is reproducible."""
import os
import sys
import zipfile

KINDS = ("bin", "type", "encoding", "expected", "meta")


def main(directory, out):
    names = sorted(n for n in os.listdir(directory) if n.rsplit(".", 1)[-1] in KINDS)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        for name in names:
            info = zipfile.ZipInfo(name, (2026, 12, 9, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            with open(os.path.join(directory, name), "rb") as f:
                archive.writestr(info, f.read(), compresslevel=9)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
