"""Classifies how the flat-classpath vectors differ from the OSGi ones, case by case."""
import collections
import re
import sys


def cases(path):
    result = collections.OrderedDict()
    ident = None
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("case\t"):
            ident = line[5:]
            result[ident] = []
        elif ident is not None:
            result[ident].append(line)
    return result


flat, osgi = cases(sys.argv[1]), cases(sys.argv[2])
kinds = collections.Counter()
examples = {}
for ident, lines in osgi.items():
    other = flat.get(ident)
    if other == lines:
        kinds["same"] += 1
        continue
    a, b = "\n".join(other or []), "\n".join(lines)
    if re.sub(r" not found by [^|\n]*\[\d+\]", "", b) == a:
        kind = "CNFE message gains ' not found by <bundle> [id]'"
    elif "Unable to load class" in b:
        kind = "accessor-name rule ('Unable to load class')"
    elif "IOException: Resource not found" in b and "IOException" not in a:
        kind = "resource found flat, absent in OSGi"
    elif "IOException: Resource not found" in a and "IOException" not in b:
        kind = "resource absent flat, found in OSGi"
    elif "ClassNotFoundException" in b and "ClassNotFoundException" not in a:
        kind = "class found flat, not in OSGi"
    elif "ClassNotFoundException" in a and "ClassNotFoundException" not in b:
        kind = "class found in OSGi, not flat"
    else:
        kind = "other"
    kinds[kind] += 1
    examples.setdefault(kind, []).append((ident, a[:300], b[:300]))
for kind, count in kinds.most_common():
    print(count, kind)
for kind, items in examples.items():
    print("==", kind)
    for ident, a, b in items[:4]:
        print(" ", ident, "\n    flat:", a.replace("\n", " / "), "\n    osgi:", b.replace("\n", " / "))
