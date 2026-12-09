"""Writes the Hunspell judge inputs, resources and jobs, deterministically.

Usage: python3 -I gen_hunspell.py <judge-work-dir> <fixture-dir> <lucene-test-dir> [count prefix]

The optional count and prefix (default 40 and "s") make a larger stress
set under another name, from a seed that depends on the prefix — the
local check that is not committed.

<fixture-dir> is tests/fixtures/lucene-language (resources go to its
resources/ as hunspell-*.aff / hunspell-*.dic); <lucene-test-dir> is
analysis/common/src/test/org/apache/lucene/analysis/hunspell of the
lucene-4.7.2-src.tgz release, whose test.aff, test.dic, testCompressed.*,
testOverride.dic and testWrongAffixRule.aff are copied in unchanged.
Inputs land in <work>/in/hunspell/, outputs in <work>/out/hunspell/, the
jobs in <work>/jobs-hunspell.tsv. Every random choice comes from one
fixed seed.
"""

import os
import random
import shutil
import sys

SEED = 0x48554E5350454C4C


def escape(text):
    out = []
    for ch in text:
        point = ord(ch)
        units = [point] if point < 0x10000 else [
            0xD800 + ((point - 0x10000) >> 10), 0xDC00 + ((point - 0x10000) & 0x3FF)]
        for unit in units:
            if unit == 0x5C:
                out.append("\\\\")
            elif 0x20 <= unit < 0x7F and unit not in (0x21, 0x40):
                out.append(chr(unit))
            else:
                out.append("\\u%04x" % unit)
    return "".join(out)


# Java charset name (as the SET line writes it) -> Python codec, and the
# letters each can carry beyond ASCII.
ENCODINGS = [
    ("UTF-8", "utf-8", "éßжσΣİ中\U0001d49c"),
    ("ISO8859-1", "latin-1", "éèßÉñ"),
    ("ISO8859-2", "iso8859_2", "ščŠą"),
    ("KOI8-R", "koi8_r", "жаЖя"),
    ("ISO8859-7", "iso8859_7", "σΣας"),
    ("windows-1250", "cp1250", "šžŠ"),
    ("utf-8", "utf-8", "éİ"),
]


class Variant:
    """One synthetic affix/dictionary pair and the words to stem with it."""

    def __init__(self, rng, index):
        self.rng = rng
        self.index = index
        self.java_name, self.codec, extra = rng.choice(ENCODINGS)
        self.letters = "abcdeo" + extra
        self.flag_type = rng.choice(["single", "single", "long", "num", "utf8"])
        self.use_aliases = rng.random() < 0.25
        self.flag_pool = self.make_flags()
        self.classes = []
        self.words = []

    def make_flags(self):
        if self.flag_type == "long":
            return [a + b for a in "AB" for b in "xyz"]
        if self.flag_type == "num":
            return [str(n) for n in (1, 2, 7, 13, 99, 65537)]
        return list("ABCDEF")

    def flag_text(self, flags):
        if self.flag_type == "num":
            return ",".join(flags)
        return "".join(flags)

    def word(self, low, high):
        return "".join(self.rng.choice(self.letters) for _ in range(self.rng.randint(low, high)))

    def build(self):
        rng = self.rng
        for flag in rng.sample(self.flag_pool, rng.randint(2, len(self.flag_pool))):
            kind = rng.choice(["PFX", "SFX", "SFX"])
            rules = []
            for _ in range(rng.randint(1, 4)):
                strip = rng.choice(["0", "0", self.word(1, 2)])
                append = rng.choice([self.word(1, 3), self.word(1, 2), "0"])
                if rng.random() < 0.4:
                    append += "/" + self.flag_text(rng.sample(self.flag_pool, rng.randint(1, 2)))
                condition = rng.choice([".", ".", "[^ae]", "[ab]", "o", self.word(1, 2), "[^o]e"])
                rules.append((strip, append, condition))
            self.classes.append((kind, flag, rng.choice("YN"), rules))
        for _ in range(rng.randint(10, 40)):
            flags = rng.sample(self.flag_pool, rng.randint(0, 3))
            self.words.append((self.word(1, 6), flags, rng.random() < 0.1))
        if rng.random() < 0.5:
            self.words.append((self.words[0][0], [], False))

    def affix_text(self):
        lines = ["# synthetic %d" % self.index, "", "SET " + self.java_name,
                 "TRY abc"]
        if self.flag_type == "long":
            lines.append("FLAG long")
        elif self.flag_type == "num":
            lines.append("FLAG num")
        elif self.flag_type == "utf8":
            lines.append("FLAG UTF-8")
        alias_sets = []
        if self.use_aliases:
            alias_sets = [self.flag_text(self.rng.sample(self.flag_pool, 2)) for _ in range(3)]
            lines.append("AF %d" % len(alias_sets))
            lines += ["AF %s # alias %d" % (alias, n + 1) for n, alias in enumerate(alias_sets)]
        for kind, flag, cross, rules in self.classes:
            lines.append("%s %s %s %d" % (kind, flag, cross, len(rules)))
            for strip, append, condition in rules:
                if self.use_aliases and "/" in append:
                    append = append.split("/")[0] + "/" + str(self.rng.randint(1, len(alias_sets)))
                lines.append("%s %s   %s\t%s %s" % (kind, flag, strip, append, condition))
        return "\n".join(lines) + "\n"

    def dictionary_text(self):
        lines = [str(len(self.words))]
        for word, flags, morph in self.words:
            entry = word
            if flags:
                if self.use_aliases:
                    entry += "/" + str(self.rng.randint(1, 3))
                else:
                    entry += "/" + self.flag_text(flags)
            if morph:
                entry += "\tpo:noun"
            lines.append(entry)
        return "\n".join(lines) + "\n"

    def inputs(self):
        rng = self.rng
        cases = []
        stems = [word for word, _, _ in self.words]
        for _ in range(60):
            word = rng.choice(stems)
            for kind, _, _, rules in rng.sample(self.classes, min(len(self.classes), rng.randint(1, 2))):
                strip, append, _ = rng.choice(rules)
                append = append.split("/")[0]
                strip = "" if strip == "0" else strip
                if kind == "SFX":
                    word = (word[: len(word) - len(strip)] if strip and word.endswith(strip) else word) + append
                else:
                    word = append + (word[len(strip):] if strip and word.startswith(strip) else word)
            if rng.random() < 0.2:
                word = word.upper()
            cases.append(escape(word))
        for _ in range(15):
            cases.append(escape(self.word(0, 8)))
        cases.append("!" + escape(rng.choice(stems)))
        cases.append("\t".join(escape(rng.choice(stems)) for _ in range(4)))
        cases.append("")
        return cases


def write_bytes(path, data):
    with open(path, "wb") as handle:
        handle.write(data)


def write_lines(path, lines):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            handle.write(line + "\n")


def handmade():
    """Resources for specific directives and refusals: (name, affix, dic)."""
    plain_dic = b"3\nwalk/S\ntalk/SP\nfly\n"
    plain_aff = b"SET UTF-8\nSFX S Y 2\nSFX S 0 s .\nSFX S 0 ed [^y]\nPFX P Y 1\nPFX P 0 re .\n"
    return [
        ("plain", plain_aff, plain_dic),
        ("bom", b"\xef\xbb\xbfSET UTF-8\n", plain_dic),
        ("crlf", plain_aff.replace(b"\n", b"\r\n"), plain_dic.replace(b"\n", b"\r\n")),
        ("cr", plain_aff.replace(b"\n", b"\r"), plain_dic.replace(b"\n", b"\r")),
        ("comments", b"# a\n\n   \n#SET x\nSET   UTF-8  \n" + plain_aff[10:], plain_dic),
        ("noset", b"TRY abc\nSET UTF-8\n", plain_dic),
        ("shortset", b"SET\n", plain_dic),
        ("emptyaffix", b"", plain_dic),
        ("onlycomments", b"# x\n\n", plain_dic),
        ("eofset", b"SET UTF-8", plain_dic),
        ("unknowncharset", b"SET X-NOPE-1\n", plain_dic),
        ("emptycharset", b"SET \n", plain_dic),
        ("badflag", b"SET UTF-8\nFLAG bogus\n", plain_dic),
        ("shortflag", b"SET UTF-8\nFLAG\n", plain_dic),
        ("flagnoarg", b"SET UTF-8\nFLAG \n", plain_dic),
        ("oddlong", b"SET UTF-8\nFLAG long\nSFX ABC Y 1\nSFX ABC 0 s .\n", b"1\nwalk/ABC\n"),
        ("longdic", b"SET UTF-8\nFLAG long\nSFX Ab Y 1\nSFX Ab 0 s .\n", b"2\nwalk/AbCd\ntalk/Ab\n"),
        ("numbad", b"SET UTF-8\nFLAG num\nSFX x Y 1\nSFX x 0 s .\n", b"1\nwalk/1\n"),
        ("numdic", b"SET UTF-8\nFLAG num\nSFX 7 Y 1\nSFX 7 0 s .\n", b"3\nwalk/7,8\ntalk/ 65543 \nrun/x7y\n"),
        ("numempty", b"SET UTF-8\nFLAG num\nSFX 7 Y 1\nSFX 7 0 s .\n", b"1\nwalk/\n"),
        ("shortrule", b"SET UTF-8\nSFX S Y 2\nSFX S 0 s .\nSFX S 0 ed\n", plain_dic),
        ("leadingspace", b"SET UTF-8\nSFX S Y 1\n  SFX S 0 s .\n", plain_dic),
        ("truncated", b"SET UTF-8\nSFX S Y 3\nSFX S 0 s .\n", plain_dic),
        ("headershort", b"SET UTF-8\nSFX S Y\n", plain_dic),
        ("headercount", b"SET UTF-8\nSFX S Y x\n", plain_dic),
        ("badregex", b"SET UTF-8\nSFX S Y 1\nSFX S 0 s [a\n", plain_dic),
        ("aliasover", b"SET UTF-8\nAF 1\nAF S\nAF P\n", plain_dic),
        ("aliasrange", b"SET UTF-8\nAF 1\nAF S\nSFX S Y 1\nSFX S 0 s .\n", b"1\nwalk/2\n"),
        ("aliasnull", b"SET UTF-8\nAF 2\nAF S\nSFX S Y 1\nSFX S 0 s .\n", b"1\nwalk/2\n"),
        ("aliasneg", b"SET UTF-8\nAF -1\n", plain_dic),
        ("aliasword", b"SET UTF-8\nAFFIX 1\nAF S\nSFX S Y 1\nSFX S 0 s .\n", b"1\nwalk/1\n"),
        ("dicnocount", plain_aff, b"walk/S\n"),
        ("dicempty", plain_aff, b""),
        ("dicspacecount", plain_aff, b" 3\nwalk/S\n"),
        ("dicbom", plain_aff, b"\xef\xbb\xbf1\nwalk/S\n"),
        ("malformed", b"SET UTF-8\nSFX S Y 1\nSFX S 0 \xff .\n", plain_dic),
        ("unmappable", b"SET windows-1252\nSFX S Y 1\nSFX S 0 \x81 .\n", plain_dic),
        ("latin1", b"SET ISO-8859-1\nSFX S Y 1\nSFX S 0 \xe9 .\n", b"1\ncaf/S\n"),
        ("zeroappend", b"SET UTF-8\nSFX S Y 1\nSFX S 0 0 .\nPFX P Y 1\nPFX P 0 /S .\n", b"2\nwalk/SP\nwalk0/S\n"),
        ("emptyprefix", b"SET UTF-8\nPFX P Y 1\nPFX P 0 /Q .\nPFX Q N 1\nPFX Q x 0 .\n", b"2\nwalk/PQ\nxwalk/Q\n"),
        ("selfsuffix", b"SET UTF-8\nSFX Z Y 1\nSFX Z s s .\n",
         b"4\nabcdefghijklmnos/Z\nabcs/Z\nabcdefghijklmnopqrs/Z\nabcdefghijklmnopqrstuvws/Z\n"),
        ("dup", plain_aff, b"3\nwalk/S\nwalk\nWalk/S\n"),
        ("recursion", b"SET UTF-8\nSFX A Y 1\nSFX A 0 a/AB .\nSFX B Y 1\nSFX B 0 b/A .\nPFX C Y 1\nPFX C 0 c/AC .\n",
         b"2\nx/ABC\ny/A\n"),
        ("greek", "SET UTF-8\nSFX S Y 1\nSFX S 0 σ .\n".encode("utf-8"),
         "4\nΟΔΟΣ/S\nİSTANBUL/S\nΣ\nΑΣΑ/S\n".encode("utf-8")),
        ("astral", "SET UTF-8\nSFX S Y 1\nSFX S 0 \U0001d49c .\n".encode("utf-8"),
         "2\n\U00010400a/S\n\U0001d49c/S\n".encode("utf-8")),
        ("morph", plain_aff, b"2\nwalk/S\tst:walk\nrun\tst:run/x\n"),
        ("slashword", plain_aff, b"2\na/b/S\nc//S\n"),
    ]


HANDMADE_INPUTS = [
    "walk\twalks\twalked\treWalks\tWALKS\ttalks\tretalk\tretalked\tfly\tflies",
    "!walks\twalks\ta\t\twalk0\twalk00\tPwalk\txwalk\twalk0s",
    "abcs\tabcdefghijklmnos\tabcdefghijklmnopqrs\tabcdefghijklmnos",
    "abcdefghijklmnopqrstuvws\tabcdefghijklmnos\tabcs",
    "x\txa\txab\txaba\tcx\tcxa\tccxab\ty\tyab\tyb\txbab",
    "caf\\u00e9\tcaf\tCAF\\u00c9",
    "\\u039f\\u0394\\u039f\\u03a3\\u03c3\t\\u03bf\\u03b4\\u03bf\\u03c3\\u03c3\t\\u03bf\\u03b4\\u03bf\\u03c3\t\\u0130STANBUL\t\\u0130STANBUL\\u03c3\t\\u0131stanbul\t\\u03c3\t\\u0391\\u03a3\\u0391\\u03c3",
    "\\ud801\\udc00a\\ud835\\udc9c\t\\ud801\\udc28a\t\\ud835\\udc9c\\ud835\\udc9c\t\\ud835\\udc9c\t\\ud835",
    "a/b\ta/bs\tc/\tc/s\tc\trun\truns",
    "",
]


# Multi-byte charsets: (resource name, SET name, Python codec, words,
# suffix, mark bytes put before the rest of each file).
LATIN_WORDS = ["walk", "\u00e9t\u00e9", "\u03bb\u03cc\u03b3\u03bf\u03c2", "\U0001d49cx"]
JAPANESE_WORDS = ["\u98df\u3079", "\u8d70\u308b", "\u672c", "\u30ab\u30bf"]
CHINESE_WORDS = ["\u4e2d\u6587", "\u5b57", "\u66f8", "\u8a9e\u8a00"]
KOREAN_WORDS = ["\ud55c\uad6d", "\ub9d0", "\uae00"]
CHARSET_PAIRS = [
    ("utf16le", "UTF-16LE", "utf-16-le", LATIN_WORDS, "s", b""),
    ("utf16be", "UTF-16BE", "utf-16-be", LATIN_WORDS, "s", b""),
    ("utf16bom", "UTF-16", "utf-16-le", LATIN_WORDS, "s", b"\xff\xfe"),
    ("utf16nobom", "UTF-16", "utf-16-be", LATIN_WORDS, "s", b""),
    ("utf16lebom", "x-UTF-16LE-BOM", "utf-16-le", LATIN_WORDS, "s", b"\xff\xfe"),
    ("utf32", "UTF-32", "utf-32-be", LATIN_WORDS, "s", b""),
    ("utf32le", "UTF-32LE", "utf-32-le", LATIN_WORDS, "s", b"\xff\xfe\x00\x00"),
    ("big5", "Big5", "big5", CHINESE_WORDS, "\u7684", b""),
    ("gb18030", "GB18030", "gb18030", CHINESE_WORDS + ["\U00020000"], "\u7684", b""),
    ("gbk", "GBK", "gbk", CHINESE_WORDS, "\u7684", b""),
    ("sjis", "Shift_JIS", "shift_jis", JAPANESE_WORDS, "\u305f", b""),
    ("eucjp", "EUC-JP", "euc_jp", JAPANESE_WORDS, "\u305f", b""),
    ("iso2022jp", "ISO-2022-JP", "iso2022_jp", JAPANESE_WORDS, "\u305f", b""),
    ("iso2022kr", "ISO-2022-KR", "iso2022_kr", KOREAN_WORDS, "\ub4e4", b""),
    ("euckr", "EUC-KR", "euc_kr", KOREAN_WORDS, "\ub4e4", b""),
]


def charset_pair(set_name, codec, words, suffix, mark):
    """An affix file and a dictionary in the charset: the SET line in
    ASCII, then everything else encoded (after `mark`)."""
    affix = "SFX S Y 2\nSFX S 0 %s .\nSFX S 0 %s%s .\nPFX P Y 1\nPFX P 0 %s .\n" % (
        suffix, suffix, suffix, words[0])
    dic = "%d\n" % len(words) + "".join("%s/%s\n" % (word, "SP" if n % 2 == 0 else "S")
                                        for n, word in enumerate(words))
    return (("SET %s\n" % set_name).encode("ascii") + mark + affix.encode(codec),
            mark + dic.encode(codec))


def charset_inputs(words, suffix):
    cases = []
    for word in words:
        cases.append(word + suffix)
        cases.append(word + suffix + suffix)
        cases.append(words[0] + word)
        cases.append(word)
    return "\t".join(escape(case) for case in cases)


def jobs_for(fixture, rng, work, count=40, prefix="s"):
    rows = []
    write_lines(os.path.join(work, "in/hunspell/handmade.txt"), HANDMADE_INPUTS)
    resources = os.path.join(fixture, "resources")
    for name, affix, dic in handmade():
        write_bytes(os.path.join(resources, "hunspell-%s.aff" % name), affix)
        write_bytes(os.path.join(resources, "hunspell-%s.dic" % name), dic)
        for ignore_case in ("false", "true"):
            params = "dictionary=hunspell-%s.dic|affix=hunspell-%s.aff|ignoreCase=%s" % (
                name, name, ignore_case)
            rows.append(("h-%s-%s" % (name, ignore_case[0]), params, "handmade"))
    extra = [
        ("lenient", "dictionary=hunspell-shortrule.dic|affix=hunspell-shortrule.aff|strictAffixParsing=false"),
        ("lenient2", "dictionary=hunspell-leadingspace.dic|affix=hunspell-leadingspace.aff|strictAffixParsing=FALSE"),
        ("cap0", "dictionary=hunspell-recursion.dic|affix=hunspell-recursion.aff|recursionCap=0"),
        ("cap1", "dictionary=hunspell-recursion.dic|affix=hunspell-recursion.aff|recursionCap=1"),
        ("cap4", "dictionary=hunspell-recursion.dic|affix=hunspell-recursion.aff|recursionCap=4"),
        ("capneg", "dictionary=hunspell-recursion.dic|affix=hunspell-recursion.aff|recursionCap=-1"),
        ("capbad", "dictionary=hunspell-recursion.dic|affix=hunspell-recursion.aff|recursionCap=x"),
        ("multi", "dictionary=hunspell-plain.dic,hunspell-dup.dic,hunspell-zeroappend.dic|affix=hunspell-plain.aff"),
        ("multitrail", "dictionary=hunspell-plain.dic,|affix=hunspell-plain.aff"),
        ("nodic", "dictionary=,|affix=hunspell-plain.aff"),
        ("spacedic", "dictionary=hunspell-plain.dic, hunspell-dup.dic|affix=hunspell-plain.aff"),
        ("missingdic", "dictionary=hunspell-none.dic|affix=hunspell-plain.aff"),
        ("missingaff", "dictionary=hunspell-plain.dic|affix=hunspell-none.aff"),
        ("noaffix", "dictionary=hunspell-plain.dic"),
        ("nodictionary", "affix=hunspell-plain.aff"),
        ("unknownparam", "dictionary=hunspell-plain.dic|affix=hunspell-plain.aff|dedup=false"),
        ("noversion", "dictionary=hunspell-plain.dic|affix=hunspell-plain.aff|luceneMatchVersion=<absent>"),
        ("v30", "dictionary=hunspell-astral.dic|affix=hunspell-astral.aff|ignoreCase=true|luceneMatchVersion=LUCENE_30"),
        ("lucene-test", "dictionary=hunspell-test.dic|affix=hunspell-test.aff"),
        ("lucene-test-i", "dictionary=hunspell-test.dic|affix=hunspell-test.aff|ignoreCase=true"),
        ("lucene-compressed", "dictionary=hunspell-testCompressed.dic|affix=hunspell-testCompressed.aff"),
        ("lucene-override", "dictionary=hunspell-test.dic,hunspell-testOverride.dic|affix=hunspell-test.aff"),
        ("lucene-wrong", "dictionary=hunspell-test.dic|affix=hunspell-testWrongAffixRule.aff"),
        ("lucene-wrong-lenient", "dictionary=hunspell-test.dic|affix=hunspell-testWrongAffixRule.aff|strictAffixParsing=false"),
    ]
    rows += [(name, params, "handmade" if not name.startswith("lucene") else "lucene") for name, params in extra]
    for name, set_name, codec, words, suffix, mark in CHARSET_PAIRS:
        affix, dic = charset_pair(set_name, codec, words, suffix, mark)
        write_bytes(os.path.join(resources, "hunspell-cs-%s.aff" % name), affix)
        write_bytes(os.path.join(resources, "hunspell-cs-%s.dic" % name), dic)
        write_lines(os.path.join(work, "in/hunspell/cs-%s.txt" % name), [charset_inputs(words, suffix)])
        rows.append(("cs-%s" % name, "dictionary=hunspell-cs-%s.dic|affix=hunspell-cs-%s.aff" % (name, name),
                     "cs-%s" % name))
    write_lines(os.path.join(work, "in/hunspell/lucene.txt"), [
        "lucene\tlucenes\tmahoute\tmahouts\tsolr\tolr\tab\tabc\tabcd\tabd\tApache\tapache",
        "foo\tfoos\tfood\tFoo\tFoos\tFood\tmoo\tMood\tbar\tbare\tlucen\tlucened",
        "LUCENE\tLucene\tFOOS\tsolrs\tabcs"])
    if prefix != "s":
        rows = []
    for index in range(count):
        variant = Variant(rng, index)
        variant.build()
        name = "%s%02d" % (prefix, index)
        write_bytes(os.path.join(resources, "hunspell-%s.aff" % name),
                    variant.affix_text().encode(variant.codec))
        write_bytes(os.path.join(resources, "hunspell-%s.dic" % name),
                    variant.dictionary_text().encode(variant.codec))
        write_lines(os.path.join(work, "in/hunspell/%s.txt" % name), variant.inputs())
        params = "dictionary=hunspell-%s.dic|affix=hunspell-%s.aff|ignoreCase=%s|recursionCap=%d" % (
            name, name, rng.choice(["true", "false"]), rng.choice([0, 1, 2, 2, 3]))
        if rng.random() < 0.15:
            params += "|luceneMatchVersion=LUCENE_30"
        rows.append((name, params, name))
    return rows


def main():
    work, fixture, lucene = sys.argv[1:4]
    count = int(sys.argv[4]) if len(sys.argv) > 4 else 40
    prefix = sys.argv[5] if len(sys.argv) > 5 else "s"
    rng = random.Random(SEED if prefix == "s" else "%d-%s" % (SEED, prefix))
    for name in ("test.aff", "test.dic", "testCompressed.aff", "testCompressed.dic",
                 "testOverride.dic", "testWrongAffixRule.aff"):
        shutil.copyfile(os.path.join(lucene, name),
                        os.path.join(fixture, "resources", "hunspell-" + name))
    rows = jobs_for(fixture, rng, work, count, prefix)
    os.makedirs(os.path.join(work, "out/hunspell"), exist_ok=True)
    jobs = "jobs-hunspell.tsv" if prefix == "s" else "jobs-hunspell-%s.tsv" % prefix
    write_lines(os.path.join(work, jobs), [
        "\t".join(["out/hunspell/%s.tsv" % name, "filter", "hunspellstem", params,
                   "in/hunspell/%s.txt" % input_name])
        for name, params, input_name in rows])


if __name__ == "__main__":
    main()
