#!/usr/bin/env python3
"""Writes the analyzer cases GenVectors.java runs in the image.

Usage: make_cases.py <output directory> [family ...]

Every family is a list of cases: an analyzer node (properties, child nodes,
resource files) and the values it analyzes, in order, through one reused
analyzer. Inputs mix a fixed multilingual corpus with strings drawn from a
fixed-seed generator, so rerunning reproduces the same files.
"""
import os
import random
import sys

import deployment_refusals


def esc(text):
    """GenVectors.esc over UTF-16 units (text may hold lone surrogates as \\udXXX)."""
    out = []
    data = text.encode("utf-16-le", "surrogatepass")
    for i in range(0, len(data), 2):
        unit = data[i] | (data[i + 1] << 8)
        if unit == 0x5C:
            out.append("\\\\")
        elif unit == 0x09:
            out.append("\\t")
        elif unit == 0x0A:
            out.append("\\n")
        elif unit == 0x0D:
            out.append("\\r")
        elif 0x20 <= unit < 0x7F:
            out.append(chr(unit))
        else:
            out.append("\\u%04x" % unit)
    return "".join(out)


class Case:
    def __init__(self, ident):
        self.ident = ident
        self.lines = []

    def node(self, path):
        self.lines.append("node\t%s" % path)
        return self

    def prop(self, path, name, value, kind="String"):
        if kind == "Strings":
            value = "\u0001".join(value)
        self.lines.append("prop\t%s\t%s\t%s\t%s" % (path, esc(name), kind, esc(str(value))))
        return self

    def data(self, path, payload):
        if isinstance(payload, str):
            payload = payload.encode("utf-8", "surrogatepass")
        self.lines.append("data\t%s\t%s" % (path, payload.hex()))
        return self

    def field(self, name):
        self.lines.append("field\t%s" % esc(name))
        return self

    def inputs(self, values):
        for value in values:
            self.lines.append("input\t%s" % esc(value))
        return self

    def unsupported(self):
        self.lines.append("expect\tunsupported")
        return self

    def render(self):
        return "case\t%s\n%s\nend\n" % (self.ident, "\n".join(self.lines))


CORPUS = [
    "",
    " ",
    "Hello World",
    "The quick brown fox jumps over the lazy dog.",
    "  leading and trailing  ",
    "tab\tseparated\nnew line\r\ncrlf",
    "e-mail: john.doe@example.com, web: http://www.example.org/path?q=1&r=2#frag",
    "Wi-Fi O'Reilly's don't can't 3.14 1,000,000 $100 50% x86_64 C++ C# .NET",
    "IBM I.B.M. U.S.A. AT&T Yahoo! foo_bar foo-bar foo/bar foo\\bar",
    "\u00c9t\u00e9 \u00e0 l'\u00e9cole, na\u00efve caf\u00e9 cr\u00e8me br\u00fbl\u00e9e",
    "Stra\u00dfe GROSS \u1e9e M\u00fcller \u00d6sterreich \u00c4rger",
    "\u0130stanbul \u0131s\u0131k ISIK I\u0307 i\u0307",
    "\u039f\u0394\u03a5\u03a3\u03a3\u0395\u03a5\u03a3 \u03cc\u03b4\u03c5\u03c3\u03c3\u03b5\u03cd\u03c2 \u03a3\u03af\u03c3\u03c5\u03c6\u03bf\u03c2",
    "\u041c\u043e\u0441\u043a\u0432\u0430 \u2014 \u0441\u0442\u043e\u043b\u0438\u0446\u0430 \u0420\u043e\u0441\u0441\u0438\u0438 2024",
    "\u0627\u0644\u0639\u0631\u0628\u064a\u0629 \u0643\u0650\u062a\u064e\u0627\u0628\u064c \u0661\u0662\u0663",
    "\u05e2\u05d1\u05e8\u05d9\u05ea \u05e9\u05dc\u05d5\u05dd \u05d3\u05f4\u05e8",
    "\u0939\u093f\u0928\u094d\u0926\u0940 \u092d\u093e\u0937\u093e \u0967\u0968\u0969",
    "\u4e2d\u6587\u5206\u8bcd\u6d4b\u8bd5 \u6f22\u5b57\u304b\u306a\u30ab\u30ca \u3072\u3089\u304c\u306a",
    "\ud55c\uad6d\uc5b4 \ud14d\uc2a4\ud2b8 \u1100\u1161\u11a8",
    "\u0e20\u0e32\u0e29\u0e32\u0e44\u0e17\u0e22\u0e07\u0e48\u0e32\u0e22\u0e19\u0e34\u0e14\u0e40\u0e14\u0e35\u0e22\u0e27",
    "\u1781\u17d2\u1798\u17c2\u179a \u101e\u102c\u101e\u102c \u0ea5\u0eb2\u0ea7",
    "emoji \U0001F600\U0001F601 x\U0001F44Dy \U0001D400\U0001D401 \U00020000\U00020001",
    "\U00010400\U00010401 \U00010428 deseret",
    "lone \ud800 high \udc00 low \ud800\ud800 pair\udbff\udfff",
    "nbsp\u00a0figure\u2007narrow\u202fideo\u3000ogham\u1680nel\u0085sep\u2028para\u2029",
    "fs\u001cgs\u001dus\u001fx\u000bvt\u000cff",
    "zero\u200bwidth\u200djoiner\u200cnon soft\u00adhyphen",
    "combining e\u0301 a\u0300 \u0301start n\u0303",
    "\uff21\uff22\uff23\uff11\uff12\uff13 \uff76\uff9e\uff8e\uff9f \uff8a\uff9d\uff76\uff78",
    "<p>Some <b>bold</b> &amp; &lt;escaped&gt; text&#x41;&#66;</p><!-- comment --><script>x</script>",
    "123 456.789 1e10 0x1F -5 +7 12:30 2024-01-01",
    "a" * 300,
    ("word " * 900) + "end",
    "x" * 4094 + "\U0001F600" + "yz",
    "ab\ud83d",
    "\ud83d\ude00" * 130,
    "UPPER lower MiXeD camelCase PowerShot j2se SD500 500-42 wi-fi-4",
    "\u2160\u2161 \u2170 \u00bd \u00b2 \u0663\u0664 \u06f5 \u0e51\u0e52",
    "\u0391\u03b8\u03ae\u03bd\u03b1 \u0386\u0388\u0389 \u03c2\u03c3",
    "file:///C:/Program%20Files/x.txt ftp://u:p@h:21/d mailto:a@b.co",
    "/usr/local/bin/../share/./man //double\\\\back",
]


def fuzz_inputs(seed, count, max_length=60):
    rng = random.Random(seed)
    pools = [
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ",
        "0123456789",
        " \t\n\r.,;:!?-_'\"/\\@#$%&*()[]{}<>=+~^`|",
        "\u00e9\u00e0\u00df\u0130\u0131\u00c6\u00f8\u00e5\u0153\u00ff",
        "\u4e2d\u6587\u65e5\u672c\u8a9e\u3072\u3089\u30ab\u30ca\ud55c\uad6d",
        "\u0627\u0644\u0639\u064e\u064f\u05d0\u05d1\u0915\u093f\u0e01\u0e32\u0e48",
        "\u00a0\u2007\u3000\u0085\u2028\u200b\u00ad\u0301\u0300",
        "\uff21\uff41\uff10\uff76\uff9e",
    ]
    astral = ["\U0001F600", "\U0001D400", "\U00020000", "\U00010400", "\U0001F1E6"]
    surrogates = ["\ud800", "\udc00", "\udbff"]
    out = []
    for _ in range(count):
        length = rng.randint(0, max_length)
        chars = []
        for _ in range(length):
            roll = rng.random()
            if roll < 0.04:
                chars.append(rng.choice(astral))
            elif roll < 0.05:
                chars.append(rng.choice(surrogates))
            else:
                pool = rng.choice(pools)
                chars.append(rng.choice(pool))
        out.append("".join(chars))
    return out


VERSIONS = ["3.0", "LUCENE_31", "4.0", "LUCENE_44", "4.7", "LUCENE_CURRENT"]


def analyzer(ident, tokenizer, tokenizer_props=None, filters=(), char_filters=(), inputs=CORPUS):
    case = Case(ident)
    case.prop("tokenizer", "name", tokenizer)
    for key, value in (tokenizer_props or {}).items():
        case.prop("tokenizer", key, value)
    for path_kind, items in (("charFilters", char_filters), ("filters", filters)):
        for index, (name, props, files) in enumerate(items):
            path = "%s/%s" % (path_kind, "%s_%d" % (name, index))
            case.prop(path, "name", name)
            for key, value in props.items():
                case.prop(path, key, value)
            for file_name, content in files.items():
                case.data(path + "/" + file_name, content)
    case.inputs(inputs)
    return case


def family_construction():
    cases = []
    c = Case("no-tokenizer-node")
    c.node("filters/LowerCase")
    cases.append(c.inputs(["x"]))
    cases.append(Case("tokenizer-without-name").node("tokenizer").inputs(["x"]))
    cases.append(Case("unknown-tokenizer").prop("tokenizer", "name", "nosuch").inputs(["x"]))
    cases.append(Case("tokenizer-name-cased").prop("tokenizer", "name", "WhiteSpace").inputs(["A b"]))
    cases.append(Case("tokenizer-name-kelvin").prop("tokenizer", "name", "\u212aeyword").inputs(["A b"]))
    cases.append(Case("tokenizer-name-not-string").prop("tokenizer", "name", "whitespace", "Name").inputs(["A b"]))
    cases.append(Case("unknown-param").prop("tokenizer", "name", "whitespace").prop("tokenizer", "foo", "bar").inputs(["x"]))
    c = Case("unknown-params-order").prop("tokenizer", "name", "letter")
    for key in ["zeta", "alpha", "maxTokenLength", "b", "aa", "jcr:created", "Zz", "q1", "q2", "mixin"]:
        c.prop("tokenizer", key, key.upper())
    cases.append(c.inputs(["x"]))
    c = Case("unknown-params-many").prop("tokenizer", "name", "whitespace")
    for index in range(30):
        c.prop("tokenizer", "p%d" % (index * 7), str(index))
    cases.append(c.inputs(["x"]))
    for version in ["4.7", "LUCENE_47", "lucene_36", "3.0", "4.10", "LUCENE_CURRENT", " 4.7", "4.7 ", "Lucene_4_7", "", "47", "2.9", "5.0", "LUCENE_30", "luceNE_current"]:
        cases.append(Case("version-%s" % esc(version).replace(" ", "_")).prop("tokenizer", "name", "letter")
                     .prop("tokenizer", "luceneMatchVersion", version).inputs(["ab\U0001D400cd"]))
    cases.append(Case("version-long").prop("tokenizer", "name", "letter").prop("tokenizer", "luceneMatchVersion", "47", "Long").inputs(["x"]))
    c = Case("ignored-properties").prop("tokenizer", "name", "whitespace")
    c.prop("tokenizer", "jcr:primaryType", "nt:unstructured", "Name")
    c.prop("tokenizer", "jcr:mixinTypes", ["mix:title"], "Strings")
    c.prop("tokenizer", "blob", "00ff", "Binary")
    c.prop("tokenizer", ":hidden", "x")
    c.prop("tokenizer", "class", "whatever")
    cases.append(c.inputs(["a b"]))
    cases.append(Case("long-typed-param").prop("tokenizer", "name", "whitespace").prop("tokenizer", "foo", "3", "Long").inputs(["x"]))
    cases.append(Case("double-typed-param").prop("tokenizer", "name", "whitespace").prop("tokenizer", "foo", "2.5", "Double").inputs(["x"]))
    cases.append(Case("boolean-typed-param").prop("tokenizer", "name", "whitespace").prop("tokenizer", "foo", "true", "Boolean").inputs(["x"]))
    c = Case("unknown-filter").prop("tokenizer", "name", "whitespace").node("filters/NoSuchThing")
    cases.append(c.inputs(["x"]))
    c = Case("unknown-char-filter").prop("tokenizer", "name", "whitespace").node("charFilters/NoSuch")
    cases.append(c.inputs(["x"]))
    c = Case("stemmer-is-part-b").prop("tokenizer", "name", "whitespace").node("filters/PorterStem")
    cases.append(c.unsupported().inputs(["running"]))
    c = Case("hidden-filter-child").prop("tokenizer", "name", "whitespace").node("filters/:hidden").prop("filters/:hidden", "name", "NoSuch")
    cases.append(c.inputs(["a b"]))
    c = Case("filter-name-property-wins").prop("tokenizer", "name", "whitespace").prop("filters/foo", "name", "nosuchfilter")
    cases.append(c.inputs(["x"]))
    c = Case("multiple-inputs-fields").prop("tokenizer", "name", "whitespace")
    c.inputs(["a b", ""]).field("g").inputs(["c"]).field("f").inputs(["d e f"])
    cases.append(c)
    return cases


def family_char_tokenizers():
    cases = []
    fuzz = fuzz_inputs(7101, 40)
    for name in ["letter", "lowercase", "whitespace", "arabicletter", "russianletter"]:
        for version in VERSIONS:
            props = {"luceneMatchVersion": version}
            cases.append(analyzer("%s-%s" % (name, version), name, props, inputs=CORPUS + fuzz))
    cases.append(analyzer("letter-long-runs", "letter", inputs=["a" * n for n in (254, 255, 256, 257, 510, 511, 4095, 4096, 4097, 8193)]
                          + ["a" * 254 + "\U0001D400" + "b", "a" * 4095 + "\U0001D400" + "b" * 300, " " * 4095 + "\U0001D400", "\ud800" * 4097]))
    return cases


FAMILIES = {
    "construction": family_construction,
    "char-tokenizers": family_char_tokenizers,
}


def load_plugins():
    """Adds the families of every families_*.py beside this file."""
    import importlib.util
    here = os.path.dirname(os.path.abspath(__file__))
    for file_name in sorted(os.listdir(here)):
        if file_name.startswith("families_") and file_name.endswith(".py"):
            spec = importlib.util.spec_from_file_location(file_name[:-3], os.path.join(here, file_name))
            module = importlib.util.module_from_spec(spec)
            try:
                spec.loader.exec_module(module)
            except Exception as error:  # another family's file mid-edit must not block this one
                print("skipping %s: %s" % (file_name, error), file=sys.stderr)
                continue
            for name, function in module.FAMILIES.items():
                assert name not in FAMILIES, name
                FAMILIES[name] = function


def main():
    sys.modules.setdefault("make_cases", sys.modules[__name__])
    load_plugins()
    out_dir = sys.argv[1]
    names = sys.argv[2:] or list(FAMILIES)
    for name in names:
        cases = FAMILIES[name]()
        refused = deployment_refusals.DEPLOYMENT_FILE_SYSTEM.get(name, set())
        for case in cases:
            if case.ident in refused and "expect\tunsupported" not in case.lines:
                case.unsupported()
        idents = [case.ident for case in cases]
        assert len(idents) == len(set(idents)), name
        with open(os.path.join(out_dir, name + ".cases.txt"), "w", encoding="utf-8") as out:
            out.write("# Generated by make_cases.py; see README.md.\n")
            for case in cases:
                out.write(case.render())
        print(name, len(cases))


if __name__ == "__main__":
    main()
