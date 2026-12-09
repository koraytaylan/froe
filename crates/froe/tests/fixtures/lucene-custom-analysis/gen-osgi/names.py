"""Writes a probe input: lines "R|C <hex UTF-16 name>" from a plain list (kind<TAB>name per line, \\uXXXX escapes)."""
import sys


def hexname(name):
    data = name.encode("utf-16-be", "surrogatepass")
    return data.hex()


def main(source, target):
    out = []
    for line in open(source, encoding="utf-8"):
        line = line.rstrip("\n")
        if not line or line.startswith("#"):
            continue
        kind, name = line[0], line[2:]
        name = name.encode("ascii", "backslashreplace").decode("unicode_escape") if "\\u" in name else name
        out.append("%s %s" % (kind, hexname(name)))
    open(target, "w").write("\n".join(out) + "\n")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
