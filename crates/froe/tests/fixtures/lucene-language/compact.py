"""Stores this fixture tree compactly, or restores it in full.

Usage: python3 -I compact.py pack   <directory>
       python3 -I compact.py unpack <directory>

`pack` bundles, for each subdirectory of <directory>, every data file in
it (recursively; all but *.py, *.java, *.md and .gitattributes) into that
subdirectory's `data.z`: a zlib stream (level 9) of, per file in sorted
path order, `<relative path> TAB <byte length> LF` and the bytes. The
files are removed. The tests read a file or, failing that, its entry in
the nearest `data.z` (`tests/lucene_language/inflate.rs`), so the vectors
stay whole — every token, end state and message the image produced.
`unpack` restores the plain files, which is also what the judges and
generators write: regenerate, then `pack`.
"""

import os
import sys
import zlib

KEPT = (".py", ".java", ".md")
BUNDLE = "data.z"


def data_files(directory):
    found = []
    for parent, _, names in os.walk(directory):
        for name in names:
            path = os.path.join(parent, name)
            if name.endswith(KEPT) or name in (".gitattributes", BUNDLE):
                continue
            found.append(os.path.relpath(path, directory))
    return sorted(found)


def pack(root):
    for entry in sorted(os.listdir(root)):
        directory = os.path.join(root, entry)
        if not os.path.isdir(directory):
            continue
        names = data_files(directory)
        if not names:
            continue
        archive = bytearray()
        for name in names:
            with open(os.path.join(directory, name), "rb") as source:
                data = source.read()
            archive += b"%s\t%d\n" % (name.encode("utf-8"), len(data))
            archive += data
        with open(os.path.join(directory, BUNDLE), "wb") as out:
            out.write(zlib.compress(bytes(archive), 9))
        for name in names:
            os.remove(os.path.join(directory, name))


def unpack(root):
    for entry in sorted(os.listdir(root)):
        bundle = os.path.join(root, entry, BUNDLE)
        if not os.path.isfile(bundle):
            continue
        with open(bundle, "rb") as source:
            archive = zlib.decompress(source.read())
        at = 0
        while at < len(archive):
            newline = archive.index(b"\n", at)
            name, length = archive[at:newline].decode("utf-8").split("\t")
            start = newline + 1
            path = os.path.join(root, entry, name)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "wb") as out:
                out.write(archive[start : start + int(length)])
            at = start + int(length)
        os.remove(bundle)


{"pack": pack, "unpack": unpack}[sys.argv[1]](sys.argv[2])
