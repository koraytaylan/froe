"""OneNote sections whose objects share references, so the walk revisits them
exponentially often: a chain of objects each referring to the next twice."""
import os, random, sys

sys.path.insert(0, sys.argv[1])
import gen_onenote as g

P, J = g.P, g.J


def build(seed, depth, leaf, flags, middle_text=None):
    original = g.build_objects

    def build_objects(doc, rng):
        objects, section = original(doc, rng)
        return objects, section

    def patched(doc, rng):
        objects = g.Objects(doc)
        if leaf == "author":
            node = objects.declare(J["Author"], [(P["Author"], g.raw(g.utf16("Dag Author")))])
        else:
            node = objects.declare(J["RichText"], [(P["TextExtendedAscii"], g.raw(b"dag leaf text"))])
        for level in range(depth):
            props = [(P["ContentChildNodes"], g.u32(2))]
            if flags:
                props.insert(0, (P["AuthorMostRecent"], b""))
            if middle_text is not None and level == middle_text:
                props.insert(0, (P["TextExtendedAscii"], g.raw(b"middle words")))
            node = objects.declare(J["OutlineElement"], props, (node, node))
        page = objects.declare(J["Page"], [(P["ElementChildNodes"], g.u32(1))], (node,))
        manifest = objects.declare(J["PageManifest"], [(P["ContentChildNodes"], g.u32(1))], (page,))
        series = objects.declare(J["PageSeries"], [(P["ElementChildNodes"], g.u32(1))], (manifest,))
        section = objects.declare(J["Section"], [(P["ElementChildNodes"], g.u32(1))], (series,))
        return objects, section

    g.build_objects = patched
    try:
        return g.build_section(seed)
    finally:
        g.build_objects = original


def main():
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    depths = [int(d) for d in sys.argv[3].split(",")]
    cases = {}
    for depth in depths:
        cases["a%02d" % depth] = build(5, depth, "author", True)
        cases["m%02d" % depth] = build(8, depth, "author", True, middle_text=depth - 2)
        cases["t%02d" % depth] = build(7, depth, "text", False)
    for name, data in cases.items():
        with open(os.path.join(out, name + ".bin"), "wb") as f:
            f.write(data)


main()
