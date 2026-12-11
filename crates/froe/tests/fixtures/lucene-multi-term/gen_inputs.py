"""Writes inputs.tsv for Oracle.java: the multi-term rewrite cases of plan
0013 task 1345. Deterministic: the random parts use a fixed seed."""
import itertools
import random
import struct
import sys

rng = random.Random(1345)
lines = []


def hx(data):
    if isinstance(data, str):
        data = data.encode("utf-8")
    return data.hex()


def fbits(value):
    return struct.unpack(">I", struct.pack(">f", value))[0]


def dbits(value):
    return "%016x" % struct.unpack(">Q", struct.pack(">d", value))[0]


def case(name):
    lines.append("case\t" + name)


def segment(field, items):
    lines.append("segment\t%s\t%s" % (field, " ".join(items)))


def empty(count):
    lines.append("empty\t%d" % count)


counter = itertools.count()


def query(kind, *args, boost=1.0):
    lines.append("\t".join(["query", "q%d" % next(counter), "%08x" % fbits(boost), kind] + [str(a) for a in args]))


def words(alphabet, longest):
    out = []
    for length in range(1, longest + 1):
        out += ["".join(p) for p in itertools.product(alphabet, repeat=length)]
    return out


ODD = [b"ab\xff", b"ab\xed\xa0\x80", b"\xff", b"a\xc0\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"ab\xc3",
       b"\xed\x9f\xbf", b"\xee\x80\x80", "\U0001d538".encode(), "a\U0001d538".encode(), "�".encode(), b"ab"]

# --- basic: one small segment (maxDoc < 1000: the auto rewrite always filters)
case("basic")
basic = ["", "a", "ab", "abc", "abd", "b", "ba", "bcd", "x", "\U0001d538", "\U0001d538b", "", "ab*", "a?c"]
segment("f", ["%s:%d" % (hx(t), 1 + i % 3) for i, t in enumerate(basic)] + ["%s:1" % hx(t) for t in ODD])
segment("g", ["%s:1" % hx("zz")])
for p in ["", "a", "ab", "abc", "x", "q", "\U0001d538", b"ab\xed"]:
    query("prefix", "f", hx(p))
query("prefix", "nofield", hx("a"))
query("prefix", "g", hx("a"))
for pattern in ["*", "**", "a*", "ab*", "ab**", "a?", "a*c", "?", "", "\\*", "a\\", "*b*", "a*?", "?*", "ab*c",
                "a\\*", "a\\?c", "\U0001d538*", "\U0001d538?", "*", "*?*", "x", "\\", "a**b", "a*\\"]:
    query("wildcard", "f", hx(pattern), boost=2.5)
query("wildcard", "f", b"ab\xff*".hex())
query("wildcard", "f", b"[61 ff]".hex())
for lower, upper, il, iu in [("-", "-", 1, 1), ("-", "-", 0, 0), ("", "-", 1, 1), ("", "-", 0, 1), ("a", "b", 1, 1),
                             ("a", "b", 0, 0), ("ab", "abd", 0, 1), ("b", "a", 1, 1), ("a", "a", 1, 1),
                             ("a", "a", 0, 1), ("-", "ab", 1, 0), ("ab", "-", 0, 1), ("x", "\U0001d538", 1, 1),
                             ("", "\U0001d538", 1, 1), (b"\xff".hex(), "-", 1, 1)]:
    lo = lower if lower == "-" or lower == b"\xff".hex() else hx(lower)
    up = upper if upper == "-" else hx(upper)
    query("range", "f", lo, up, il, iu, boost=0.5)

# --- auto: maxDoc large enough that few terms take the boolean path
case("auto")
segment("f", ["%s:%d" % (hx("t%03d" % i), 1) for i in range(0, 400)])
segment("f", ["%s:%d" % (hx("t%03d" % i), 2) for i in range(395, 420)] + ["%s:1" % hx("u%d" % i) for i in range(5)])
empty(3000)
segment("f", ["%s:3" % hx("v1"), "%s:1" % hx("v2"), "%s:1" % hx("w1")])
for p in ["t00", "t0", "t", "t39", "u", "v", "w", "v1", "z", "t1", "t2"]:
    query("prefix", "f", hx(p), boost=3.0)
for pattern in ["t00?", "t3*", "*", "u*", "v?", "t39?", "t4??"]:
    query("wildcard", "f", hx(pattern))
query("range", "f", hx("t100"), hx("t448"), 1, 1)
query("range", "f", hx("t396"), hx("t399"), 1, 1)
query("range", "f", hx("u"), "-", 1, 1)
query("regexp", "f", hx("t0[0-3][0-9]"))
query("regexp", "f", hx("v.|w1"))

# --- docs: the document-count cutoff, summed across segments in leaf order
case("docs")
segment("f", ["%s:%d" % (hx("a%d" % i), 1) for i in range(4)])
segment("f", ["%s:%d" % (hx("a%d" % i), 1) for i in range(2, 6)])
empty(1997)
for p in ["a", "a0", "a1", "a2", "a3", "a4", "a5"]:
    query("prefix", "f", hx(p))
query("wildcard", "f", hx("a[01]"))
query("regexp", "f", hx("a[01]"))
query("regexp", "f", hx("a[23]"))
query("regexp", "f", hx("a[45]"))
query("regexp", "f", hx("a[2]"))

# --- termcount: so many documents that only the 350-term cutoff applies
case("termcount")
segment("f", ["%s:1" % hx("p%03d" % i) for i in range(400)])
empty(400000)
query("prefix", "f", hx("p0"))
query("prefix", "f", hx("p"))
query("range", "f", hx("p000"), hx("p348"), 1, 1)
query("range", "f", hx("p000"), hx("p349"), 1, 1)
query("range", "f", hx("p000"), hx("p350"), 1, 0)
query("wildcard", "f", hx("p[0-2]*"))
query("regexp", "f", hx("p[0-2].*|p3[0-4]."))

# --- clauses: the scoring rewrite's clause limit
for name, count in [("clauses1024", 1024), ("clauses1025", 1025)]:
    case(name)
    segment("f", ["%s:1" % hx("c%04d" % i) for i in range(count)])
    query("prefix", "f", hx("c"))
    query("wildcard", "f", hx("*"))
    query("regexp", "f", hx("c.*"))
    query("range", "f", "-", "-", 1, 1)
    query("fuzzy", "f", hx("c0000"), 2, 0, 2000, 1)

# --- numeric trie terms
case("numeric")
longs = [-(2 ** 63), -5, -1, 0, 1, 2, 15, 16, 17, 255, 256, 1000, 4096, 2 ** 40, 2 ** 63 - 1]
segment("n", ["long:%d:%d" % (v, 1 + i % 2) for i, v in enumerate(longs)])
segment("n", ["long:%d:1" % v for v in [3, 16, 70000]])
doubles = [float("-inf"), -1.0, -0.0, 0.0, 5e-324, 2.5, 1e300, 1.7976931348623157e308, float("inf"), float("nan")]
segment("d", ["double:%s:1" % dbits(v) for v in doubles])
ints = [-(2 ** 31), -1, 0, 1, 3, 4, 15, 16, 100, 2 ** 31 - 1]
segment("i", ["int:%d:1" % v for v in ints])
segment("s", ["%s:1" % hx(t) for t in ["a", "b", "\x20\x00", "`"]])
empty(1500)
for lo, hi, li, hii in [("-", "-", 1, 1), (0, 16, 1, 1), (0, 16, 0, 0), (1, 1, 1, 1), (1, 1, 0, 1), (5, 3, 1, 1),
                        (-5, 300, 1, 1), (2 ** 63 - 1, "-", 0, 1), ("-", -(2 ** 63), 1, 0), (2 ** 63 - 1, "-", 1, 1),
                        (-3, -3, 1, 1), (17, 4095, 1, 0), (100, 69999, 0, 1), ("-", 15, 1, 1), (16, "-", 1, 1),
                        (-(2 ** 63), 2 ** 63 - 1, 1, 1)]:
    query("numeric", "n", "long", lo, hi, li, hii)
for lo, hi, li, hii in [(5e-324, 1.7976931348623157e308, 1, 1), (-0.0, 0.0, 1, 1), (0.0, -0.0, 1, 1),
                        (-0.0, 0.0, 0, 0), ("-", "-", 1, 1), (float("nan"), float("nan"), 1, 1),
                        (1.0, float("nan"), 1, 1), (float("nan"), 1.0, 1, 1), (float("-inf"), 2.5, 1, 0),
                        (2.5, "-", 0, 1), (float("inf"), "-", 0, 1)]:
    query("numeric", "d", "double", dbits(lo) if lo != "-" else "-", dbits(hi) if hi != "-" else "-", li, hii)
for lo, hi, li, hii in [(0, 15, 1, 1), ("-", "-", 1, 1), (-1, 3, 0, 1), (2 ** 31 - 1, "-", 0, 1), (4, 100, 1, 1)]:
    query("numeric", "i", "int", lo, hi, li, hii)
query("numeric", "s", "long", "-", "-", 1, 1)
query("numeric", "s", "int", "-", "-", 1, 1)
query("numeric", "n", "int", "-", "-", 1, 1)

# --- fuzzy over every word of {a,b,c} up to five letters
case("fuzzy")
dictionary = words("abc", 5)
segment("f", ["%s:1" % hx(w) for w in dictionary[: len(dictionary) // 2]])
segment("f", ["%s:1" % hx(w) for w in dictionary[len(dictionary) // 3:]] + ["%s:1" % t.hex() for t in ODD])
for word in ["a", "ab", "ca", "abc", "abcab", "bca", "aaaa", "acb", "cab", "abcabc", "cc"]:
    for edits in [1, 2]:
        for transpositions in [0, 1]:
            for prefix in [0, 1, 2]:
                query("fuzzy", "f", hx(word), edits, prefix, 50, transpositions, boost=1.5)
    query("fuzzy", "f", hx(word), 2, 0, 1000, 1)
    query("fuzzy", "f", hx(word), 0, 0, 50, 1)
    query("fuzzy", "f", hx(word), 1, 0, 3, 1)
query("fuzzy", "f", hx("ab"), 2, 5, 50, 1)
query("fuzzy", "f", hx(""), 2, 0, 50, 1)
query("fuzzy", "f", hx("zz"), 2, 0, 50, 1)

# --- fuzzy over code points outside the BMP and malformed bytes
case("fuzzyunicode")
unicode_terms = ["\U0001d538", "\U0001d538b", "b\U0001d538", "\U0001d538\U0001d539", "ab", "a", "b", "�",
                 "b", "\U0001d538bc", "xb", ""]
segment("f", ["%s:1" % hx(t) for t in unicode_terms] + ["%s:1" % t.hex() for t in ODD])
for word, prefix in [("\U0001d538b", 0), ("\U0001d538b", 1), ("\U0001d538b", 2), ("\U0001d538b", 3),
                     ("\U0001d538", 1), ("\U0001d538", 2), ("ab", 2), ("ab", 1), ("�b", 0)]:
    query("fuzzy", "f", hx(word), 1, prefix, 50, 1)
    query("fuzzy", "f", hx(word), 2, prefix, 50, 0)
query("fuzzy", "f", b"a\xff".hex(), 2, 0, 50, 1)
query("fuzzy", "f", b"ab\xed\xa0\x80".hex(), 1, 0, 50, 1)

# --- regular expressions over every word of {a,b,c} up to four letters,
# digit strings and malformed bytes
case("regexp")
digits = ["0", "1", "01", "001", "5", "9", "09", "10", "12", "13", "012", "123", "0012", "100"]
regexp_terms = words("abc", 4) + digits + ["\U0001d538", "a\U0001d538", "", "\""]
segment("f", ["%s:1" % hx(t) for t in regexp_terms] + ["%s:1" % t.hex() for t in ODD])
fixed = ["a", "ab", "", "()", "a|b", "ab|ac", "a*", "a+", "a?", "a{2}", "a{1,}", "a{1,2}", "a{2,1}", "a{0}", ".",
         ".*", "@", "#", "a#", "a|#", "ab.*", "ab@", "a.*b", "~a", "~(ab)", "~(.*)", "~@", "[ab]", "[^ab]", "[a-c]",
         "[c-a]", "[a-]", "[]", "[^]", "a&b", "a.*&.*b", "(a|b)*&~(.*aa.*)", "<1-12>", "<01-10>", "<12-1>",
         "<1-1>", "<0-100>", "<00-012>", "<a>", "<1-2-3>", "<-1>", "<1->", "<+1-12>", "\"ab\"", "\"a", "a\"b\"c",
         "\\a\\.", "\\", "a\\", "(a", "a)", "a|", "|a", "&a", "a&", "~", "*", "a**", "a{", "a{x}", "a{1", "a{1,x}",
         "a{99999999999}", "[a", "[a-", "\\\U0001d538*", "\U0001d538", ".\U0001d538", "a{,2}", "(a|b|c){3}&.*c",
         "~(a.*)&a.*", "a~b", "(ab)*", "ab(c|)", "a.?", "..", "~(.)", "[-\U0001d538]", "<1-1000000000000>",
         "ab~(c)", "ab(.*|a)", "ab.*.*", "(ab|ab).*", "a(b.*|b)", "~(~(ab.*))", "[\"]", "<>", "<5>", "ab@|ab",
         "(ab@)&(a.*)", ".*&.*", "~#", "@a", "a@"]
for pattern in fixed:
    query("regexp", "f", hx(pattern))


def random_regexp(depth):
    if depth == 0 or rng.random() < 0.3:
        return rng.choice(["a", "b", "c", ".", "[ab]", "[^a]", "[a-b]", "\"ab\"", "()", "@", "#", "<1-12>", "<0-9>"])
    op = rng.choice(["cat", "cat", "or", "and", "not", "star", "plus", "opt", "rep", "paren"])
    if op == "cat":
        return random_regexp(depth - 1) + random_regexp(depth - 1)
    if op == "or":
        return random_regexp(depth - 1) + "|" + random_regexp(depth - 1)
    if op == "and":
        return "(" + random_regexp(depth - 1) + ")&(" + random_regexp(depth - 1) + ")"
    if op == "not":
        return "~(" + random_regexp(depth - 1) + ")"
    if op == "paren":
        return "(" + random_regexp(depth - 1) + ")"
    inner = "(" + random_regexp(depth - 1) + ")"
    if op == "star":
        return inner + "*"
    if op == "plus":
        return inner + "+"
    if op == "opt":
        return inner + "?"
    low = rng.randint(0, 2)
    return inner + rng.choice(["{%d}" % low, "{%d,}" % low, "{%d,%d}" % (low, low + rng.randint(0, 2))])


seen = set(fixed)
while len(seen) < len(fixed) + 150:
    pattern = random_regexp(4)
    if pattern not in seen:
        seen.add(pattern)
        query("regexp", "f", hx(pattern))
noise = set()
while len(noise) < 120:
    pattern = "".join(rng.choice("abc|&~*+?{},.#@[]^-()\"<>\\0123") for _ in range(rng.randint(1, 7)))
    if pattern not in seen and pattern not in noise:
        noise.add(pattern)
        query("regexp", "f", hx(pattern))
wild = set()
while len(wild) < 80:
    pattern = "".join(rng.choice("ab*?\\c") for _ in range(rng.randint(1, 5)))
    if pattern not in wild:
        wild.add(pattern)
        query("wildcard", "f", hx(pattern))

with open(sys.argv[1], "w", encoding="utf-8") as out:
    out.write("\n".join(lines) + "\n")
print(len(lines))
