"""Writes the ConcurrentHashSet differential-test operation scripts."""
import random
import sys

out = sys.argv[1]


def lucene_names():
    names = []
    for seg in range(60):
        base = "_" + format(seg, "x") if seg < 36 else "_" + chr(ord("a") + seg - 36)
        for ext in [".cfs", ".cfe", ".si", "_1.del", "_2.del", ".fdt", ".fdx", ".fnm",
                    "_Lucene41_0.doc", "_Lucene41_0.tim", "_Lucene41_0.tip", "_Lucene41_0.pos"]:
            names.append(base + ext)
    names += ["segments_%s" % format(i, "x") for i in range(1, 40)] + ["segments.gen"]
    return names


def colliding_names():
    # "Aa" and "BB" share String.hashCode, so every word of n such pairs
    # hashes alike: 2^n strings in one bin.
    words = [""]
    for _ in range(5):
        words = [w + p for w in words for p in ("Aa", "BB")]
    other = ["C%d" % i for i in range(80)]
    return words + other


def script(rng, names, ops, every, bias):
    lines = []
    present = []
    for step in range(ops):
        if present and rng.random() > bias:
            name = rng.choice(present)
            present.remove(name)
            lines.append("-" + name)
        else:
            name = rng.choice(names)
            if name not in present:
                present.append(name)
            lines.append("+" + name)
        if step % every == every - 1:
            lines.append("=")
    lines.append("=")
    return lines


rng = random.Random(20261210)
scripts = {
    "lucene": script(rng, lucene_names(), 3000, 60, 0.62),
    "growing": script(rng, lucene_names(), 1200, 40, 0.9),
    "colliding": script(rng, colliding_names(), 3000, 60, 0.6),
}
for name, lines in scripts.items():
    with open("%s/%s.ops" % (out, name), "w") as f:
        f.write("\n".join(lines) + "\n")
