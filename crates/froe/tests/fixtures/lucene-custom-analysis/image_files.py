"""Reduces ImageFiles.java's listing of the pinned image's file system to the data the hyphenation
grammar reader embeds (src/index/lucene/analysis/custom/data/image/files/).

usage: python3 image_files.py <ImageFiles output dir> <data/image/files dir>

Only what the image ships with Oak is kept: the JDK (/opt/java/openjdk), the bundles
(/opt/sling/artifacts) and the directories above them. Every other path is the deployment's file
system, which the reader refuses by path. Of a kept file, all the bytes ImageFiles carried (up to
where a UTF-8 scan of it must stop, and a little more) are kept; the reader refuses to read past
them. When ImageFiles carried UTF8Reader's first eager failure (a four-byte sequence beyond
U+10FFFF), the entry ends with !<offset>:<the high surrogate bits found, hexadecimal>: the read that
meets it fails at once."""
import os
import sys

SHIPPED_TREES = ("/opt/java/openjdk", "/opt/sling/artifacts")


def unescape(text):
    out = []
    at = 0
    while at < len(text):
        if text[at] == "\\":
            if text[at + 1] == "s":
                out.append(" ")
                at += 2
            elif text[at + 1] == "\\":
                out.append("\\")
                at += 2
            else:
                out.append(chr(int(text[at + 2:at + 6], 16)))
                at += 6
        else:
            out.append(text[at])
            at += 1
    return "".join(out)


def shipped(path):
    return any(path == tree or path.startswith(tree + "/") for tree in SHIPPED_TREES)


def above_shipped(path):
    return path == "/" or any(tree.startswith(path + "/") for tree in SHIPPED_TREES)


def eager_utf8(data):
    """The offset of the first four-byte sequence UTF8Reader rejects at once (beyond U+10FFFF)."""
    for at in range(len(data) - 3):
        lead = data[at]
        if lead & 0xF8 != 0xF0 or any(byte & 0xC0 != 0x80 for byte in data[at + 1:at + 4]):
            continue
        if (((lead << 2) & 0x1C) | ((data[at + 1] >> 4) & 0x03)) > 0x10:
            return at
    return None


def eager_past(data, keep):
    """The first eager UTF-8 failure ImageFiles carried past the kept bytes (offset and the high
    surrogate bits found), which decides where the reads before it fail."""
    eager = eager_utf8(data)
    if eager is None or eager + 4 <= keep:
        return None
    return eager, ((data[eager] << 2) & 0x1C) | ((data[eager + 1] >> 4) & 0x03)


def escape(text):
    out = []
    for char in text:
        if char == " ":
            out.append("\\s")
        elif char == "\\":
            out.append("\\\\")
        elif ord(char) < 0x21 or ord(char) == 0x7F:
            out.append("\\u%04x" % ord(char))
        else:
            out.append(char)
    return "".join(out)


def front_code(entries):
    """The kept entries' lines, each path front-coded against the previous kept one."""
    lines = []
    previous = ""
    for path, parts in entries:
        shared = 0
        while shared < min(len(path), len(previous)) and path[shared] == previous[shared]:
            shared += 1
        lines.append(" ".join([str(shared), escape(path[shared:])] + parts[2:]))
        previous = path
    return lines


def main():
    source, target = sys.argv[1], sys.argv[2]
    lines = open(os.path.join(source, "filesystem.txt"), encoding="utf-8").read().split("\n")
    blob = open(os.path.join(source, "files.bin"), "rb").read()
    offset = 0
    previous = ""
    out_lines = []
    out_blob = bytearray()
    for line in lines:
        if not line:
            continue
        parts = line.split(" ")
        path = previous[:int(parts[0])] + unescape(parts[1])
        previous = path
        data = b""
        if parts[2] == "f" and len(parts) > 7:
            data = blob[offset:offset + int(parts[7])]
            offset += int(parts[7])
        if not shipped(path) and not above_shipped(path):
            continue
        if not shipped(path) and parts[2] != "d":
            continue
        if data or (parts[2] == "f" and len(parts) > 7):
            out_blob += data
            eager = eager_past(data, len(data))
            if eager is not None:
                parts.append("!%d:%x" % eager)
        out_lines.append((path, parts))
    assert offset == len(blob), (offset, len(blob))
    out_lines = front_code(out_lines)
    with open(os.path.join(target, "listing.txt"), "w", encoding="utf-8") as stream:
        stream.write("\n".join(out_lines) + "\n")
    with open(os.path.join(target, "contents.bin"), "wb") as stream:
        stream.write(out_blob)
    print(len(out_lines), "entries,", len(out_blob), "bytes carried")


if __name__ == "__main__":
    main()
