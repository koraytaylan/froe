"""Packs a fixture directory into `<dir>.pack.zip`, or expands one again.

    python3 pack_fixtures.py pack <dir>     # writes <dir>.pack.zip beside <dir>
    python3 pack_fixtures.py expand <dir>   # writes <dir>.pack.zip's files into <dir>
    python3 pack_fixtures.py verify <dir>   # checks <dir>.pack.zip against <dir>

The pack is a deflated zip (level 9) with one entry, `<dir>.zip`: a STORED
zip of every file under `<dir>` except `README.md`, by relative path,
sorted. Storing the inner archive and deflating it whole compresses the
files together (a "solid" archive): thousands of small, similar vectors
shrink far more than they would deflated one by one. Both levels are plain
zips that froe's own `ZipInputStream` port (`froe::tika::zip::read_archive`)
reads, which is how the tests read them; `unzip <dir>.pack.zip && unzip
<dir>.zip` expands one by hand. Timestamps and permissions are fixed, so
packing the same files twice gives the same bytes.

`pack` leaves the directory as it is; delete the packed files afterwards
(keeping `README.md`) — the tests read the pack whenever it exists.
"""
import io
import os
import sys
import zipfile

KEEP = {'README.md'}
STAMP = (1980, 1, 1, 0, 0, 0)


def files(directory):
    """Every packable file under `directory`: (relative path, bytes)."""
    found = []
    for root, _, names in os.walk(directory):
        for name in names:
            path = os.path.join(root, name)
            relative = os.path.relpath(path, directory).replace(os.sep, '/')
            if relative in KEEP or name == '.DS_Store':
                continue
            with open(path, 'rb') as handle:
                found.append((relative, handle.read()))
    return sorted(found)


def entry(name, method):
    info = zipfile.ZipInfo(name, STAMP)
    info.compress_type = method
    info.external_attr = 0o644 << 16
    return info


def pack(directory):
    name = os.path.basename(os.path.normpath(directory))
    inner = io.BytesIO()
    with zipfile.ZipFile(inner, 'w') as archive:
        for relative, data in files(directory):
            archive.writestr(entry(relative, zipfile.ZIP_STORED), data)
    target = os.path.normpath(directory) + '.pack.zip'
    with zipfile.ZipFile(target, 'w') as archive:
        archive.writestr(entry(name + '.zip', zipfile.ZIP_DEFLATED),
                         inner.getvalue(), compresslevel=9)
    print(target, os.path.getsize(target))


def unpack(directory):
    """The pack's files: (relative path, bytes), in archive order."""
    with zipfile.ZipFile(os.path.normpath(directory) + '.pack.zip') as outer:
        (only,) = outer.namelist()
        inner = zipfile.ZipFile(io.BytesIO(outer.read(only)))
        return [(name, inner.read(name)) for name in inner.namelist()]


def expand(directory):
    for relative, data in unpack(directory):
        path = os.path.join(directory, relative)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'wb') as handle:
            handle.write(data)


def verify(directory):
    assert unpack(directory) == files(directory), directory
    print(directory, 'matches its pack')


if __name__ == '__main__':
    command, *directories = sys.argv[1:]
    for directory in directories:
        {'pack': pack, 'expand': expand, 'verify': verify}[command](directory)
