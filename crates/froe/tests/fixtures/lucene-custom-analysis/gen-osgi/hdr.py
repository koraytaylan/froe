import re
import sys


def headers(path):
    text = open(path, encoding="utf-8").read().replace("\r\n", "\n")
    text = re.sub(r"\n ", "", text)
    result = {}
    for line in text.split("\n"):
        if ":" in line:
            key, value = line.split(":", 1)
            result[key] = value.strip()
    return result


def clauses(value):
    out = []
    quoted = False
    current = ""
    for ch in value:
        if ch == '"':
            quoted = not quoted
        if ch == "," and not quoted:
            out.append(current)
            current = ""
        else:
            current += ch
    if current:
        out.append(current)
    return out


if __name__ == "__main__":
    h = headers(sys.argv[1])
    for key in sys.argv[2:]:
        print("==", key)
        for clause in clauses(h.get(key, "")):
            print(" ", re.sub(r';uses:="[^"]*"', "", clause))
