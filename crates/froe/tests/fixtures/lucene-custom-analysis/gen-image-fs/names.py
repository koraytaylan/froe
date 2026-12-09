#!/usr/bin/env python3
"""Writes the names FileExists.java asks about (escaped, one per line).

Usage: names.py <tree.txt> <odd-names.txt> <out>

Every name contains a comma or a backslash, or begins or ends with a
character up to U+0020: the names for which MappingCharFilterFactory's
`new File(mapping).exists()` decides between reading `mapping` whole and
splitting it. They walk the image's directories, symbolic links, `.` and
`..`, unsearchable directories and the host's mounts, from a fixed seed.
"""
import random
import sys


def esc(text):
    out = []
    for char in text:
        unit = ord(char)
        if char == "\\":
            out.append("\\\\")
        elif char == "\n":
            out.append("\\n")
        elif char == "\t":
            out.append("\\t")
        elif char == "\r":
            out.append("\\r")
        elif 0x20 <= unit < 0x7F:
            out.append(char)
        else:
            out.append("\\u%04x" % unit)
    return "".join(out)


def main():
    tree = [line.split("\t") for line in open(sys.argv[1], encoding="utf-8").read().splitlines()]
    odd = [line.split("\t")[4] for line in open(sys.argv[2], encoding="utf-8").read().splitlines()]
    paths = [fields[4] for fields in tree]
    rng = random.Random(4242)
    names = set()
    for name in odd:
        parent, _, leaf = name.rpartition("/")
        names.update([
            name, name + "/", name + "//", name + "/.", name + "/..", "/" + name, name.replace("/", "//"),
            parent + "/./" + leaf, parent + "/../" + parent.rpartition("/")[2] + "/" + leaf,
            "/lib/../share" + name[len("/usr/share"):] if name.startswith("/usr/share") else name,
            "../.." + name, "../../.." + name, name[1:], " " + name, name + " ", name + "\t", name + ",",
            "," + name, name.replace(",", "\\,"), name + "\u0000", name[:-1], name + "x",
            "/bin/../.." + name, "/usr/bin/../.." + name, "/opt/sling/launcher/../../.." + name,
        ])
    fixed = [
        ",", " ", "\t", "a,b", ",a", "a,", "a\\,b", "/etc/passwd,/etc/hosts", "/etc/passwd,", " /etc/passwd",
        "/etc/passwd ", "/etc ", "/etc/ ", " ", "launcher,", "launcher ", " launcher", "./launcher,",
        "/opt/sling/launcher,", "/opt/sling/launcher/,", "/root/a,b", "/root/,", "/home/ubuntu/a,b",
        "/proc/self/a,b", "/sys/bus/platform/drivers/fsl,imx8dxl-iomuxc", "/dev/a,b", "/etc/hosts,",
        "/etc/hostname ", "/run/secrets/a,b", "/run/.containerenv,", "/tmp/a,b", "/tmp ", "/ ", " /",
        "\u0000,", "a\u0000,", "中,文", "/中,", "\\", "\\\\,", "/usr/share/i18n/charmaps/ISO_8859-1,GL.gz",
    ]
    names.update(fixed)
    for _ in range(600):
        base = rng.choice(paths)
        roll = rng.random()
        if roll < 0.3:
            name = base + "," + rng.choice(["", "x", "a,b", "/"])
        elif roll < 0.5:
            name = rng.choice([" ", "\t", "\u0001"]) + base
        elif roll < 0.7:
            name = base + rng.choice([" ", "\t", "/ ", "/.,", "/..,"])
        elif roll < 0.85:
            name = base + "/" + "/".join(rng.choice(["..", ".", "x", "bin"]) for _ in range(rng.randint(1, 4))) + ","
        else:
            name = base.lstrip("/") + rng.choice([",", " "])
        names.add(name)
    with open(sys.argv[3], "w", encoding="utf-8") as out:
        for name in sorted(names):
            out.write(esc(name) + "\n")
    print(len(names))


if __name__ == "__main__":
    main()
