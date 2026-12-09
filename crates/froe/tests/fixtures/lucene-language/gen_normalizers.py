"""Writes the normalizers group's judge inputs and jobs, deterministically.

Usage: python3 -I gen_normalizers.py <langjudge work dir> <lucene-4.7.2 source tree>

The work dir is where normalizers/NormalizersJudge.java runs (see
normalizers/README.md); the source tree is the extracted
lucene-4.7.2-src.tgz, whose analysis test data supplies word lists. Two job
sets come out: jobs-normalizers.tsv, whose outputs are committed under
normalizers/, and jobs-normalizers-local.tsv, larger sweeps verified locally
only. Every random choice comes from a seeded random.Random.
"""

import io
import os
import random
import sys
import zipfile

WORK = sys.argv[1]
LUCENE = sys.argv[2]
TEST = os.path.join(LUCENE, "analysis/common/src/test/org/apache/lucene/analysis")
HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, "../../../src/index/lucene/analysis/custom/data/classpath/org/apache/lucene/analysis")


def escape(text):
    """The judge's escapes; text is a sequence of UTF-16 units."""
    out = []
    for unit in text:
        if unit == 0x5C:
            out.append("\\\\")
        elif unit == 0x09:
            out.append("\\t")
        elif unit == 0x0A:
            out.append("\\n")
        elif unit == 0x0D:
            out.append("\\r")
        elif unit <= 0x20 or unit >= 0x7F or unit == 0x40 or unit == 0x23 or unit == 0x21:
            # Non-ASCII, controls, space, and the marker characters @ # ! as
            # \u, so that no line ends in whitespace.
            out.append("\\u%04x" % unit)
        else:
            out.append(chr(unit))
    return "".join(out)


def units(text):
    data = text.encode("utf-16-le", "surrogatepass")
    return [int.from_bytes(data[i:i + 2], "little") for i in range(0, len(data), 2)]


def point_units(point):
    if point >= 0x10000:
        offset = point - 0x10000
        return [0xD800 + (offset >> 10), 0xDC00 + (offset & 0x3FF)]
    return [point]


def token(us, keyword=False, token_type=None, placed=None):
    text = ("!" if keyword else "") + escape(us)
    if placed is not None:
        text += "##%d,%d,%d" % placed
    if token_type is not None:
        text += "@@" + token_type
    return text


def write_lines(path, lines):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            # A trailing empty token would end the line in a TAB; it is
            # written as an empty keyword token instead.
            if line.endswith("\t"):
                line += "!"
            handle.write(line + "\n")


def sweep(points, per_line=48):
    """Every code point as its own one-point token."""
    lines = []
    for start in range(0, len(points), per_line):
        lines.append("\t".join(token(point_units(p)) for p in points[start:start + per_line]))
    return lines


def words_from(path):
    with open(path, encoding="utf-8") as handle:
        return [line.split("|")[0].strip() for line in handle if line.strip() and not line.startswith("#")]


def zip_words(path, member, column=0, limit=None):
    with zipfile.ZipFile(path) as archive:
        text = archive.read(member).decode("utf-8")
    words = []
    for line in text.splitlines():
        fields = line.split("\t") if "\t" in line else line.split()
        if fields and fields[0] and not line.startswith("#"):
            words.append(fields[min(column, len(fields) - 1)])
    return words[:limit] if limit else words


def vocab(language):
    path = os.path.join(TEST, "snowball/TestSnowballVocabData.zip")
    with zipfile.ZipFile(path) as archive:
        return archive.read(language + "/voc.txt").decode("utf-8").split()


def sample(rng, words, count):
    words = sorted(set(words))
    return words if len(words) <= count else sorted(rng.sample(words, count))


def word_lines(words, per_line=8, upper_ratio=0.0, rng=None):
    lines = []
    for start in range(0, len(words), per_line):
        chunk = []
        for word in words[start:start + per_line]:
            if rng is not None and rng.random() < upper_ratio:
                word = word.upper() if rng.random() < 0.5 else word.capitalize()
            chunk.append(token(units(word)))
        lines.append("\t".join(chunk))
    return lines


EDGE_UNITS = [0xD800, 0xDBFF, 0xDC00, 0xDFFF]  # lone surrogates
ASTRAL = [0x10400, 0x10428, 0x1D400, 0x1F600, 0x20000, 0x1E900, 0x1E922, 0x11103]


def fuzz(rng, alphabet, lines, max_tokens=6, max_length=12, keyword_ratio=0.1):
    """Random streams over an alphabet of code points (and lone surrogates)."""
    out = []
    for _ in range(lines):
        tokens = []
        for _ in range(rng.randint(1, max_tokens)):
            length = rng.choice([0, 1, 2, 3]) if rng.random() < 0.15 else rng.randint(1, max_length)
            us = []
            for _ in range(length):
                us.extend(point_units(rng.choice(alphabet)))
            tokens.append(token(us, keyword=rng.random() < keyword_ratio))
        out.append("\t".join(tokens))
    # Very long tokens, and an empty stream.
    long_token = []
    for _ in range(300):
        long_token.extend(point_units(rng.choice(alphabet)))
    out.append(token(long_token))
    out.append("")
    return out


def rng_for(name):
    return random.Random("normalizers:" + name)


COMMON = list(range(0x20, 0x7F)) + [0xA0, 0xAD, 0x200B, 0x200C, 0x200D, 0x2060, 0xFEFF, 0x0301, 0x0307] + ASTRAL


def alphabet(*ranges, extra=()):
    points = []
    for first, last in ranges:
        points.extend(range(first, last + 1))
    return points + list(extra) + COMMON + EDGE_UNITS


def scripts():
    """Per-filter inputs: (name, factory, params, committed sweep, fuzz alphabet, words)."""
    rng = rng_for("words")
    arabic_words = words_from(os.path.join(DATA, "ar", "stopwords.txt"))
    persian_words = words_from(os.path.join(DATA, "fa", "stopwords.txt"))
    sorani_words = words_from(os.path.join(DATA, "ckb", "stopwords.txt")) + sample(
        rng, zip_words(os.path.join(TEST, "ckb/ckbtestdata.zip"), "testdata.txt"), 600)
    hindi_words = words_from(os.path.join(DATA, "hi", "stopwords.txt"))
    german_words = sample(rng, vocab("german"), 800) + sample(
        rng, zip_words(os.path.join(TEST, "de/delighttestdata.zip"), "delight.txt"), 400)
    nordic_words = sample(rng, vocab("danish"), 300) + sample(rng, vocab("norwegian"), 300) + sample(
        rng, vocab("swedish"), 300) + sample(rng, vocab("finnish"), 100)
    greek_words = words_from(os.path.join(DATA, "el", "stopwords.txt"))
    turkish_words = words_from(os.path.join(DATA, "tr", "stopwords.txt")) + sample(rng, vocab("turkish"), 800)
    irish_words = words_from(os.path.join(DATA, "ga", "stopwords.txt")) + [
        "nAthair", "tUisce", "nÓg", "tÉan", "nathair", "n-athair", "Na", "tAa", "NÁ"]
    french_words = sample(rng, vocab("french"), 500)
    arabic_block = [(0x0600, 0x06FF), (0x0750, 0x077F), (0xFB50, 0xFDFF), (0xFE70, 0xFEFF)]
    indic_blocks = [(0x0900, 0x0D7F)]
    greek_block = [(0x0370, 0x03FF), (0x1F00, 0x1FFF)]
    latin = [(0x00, 0x24F), (0x0300, 0x036F), (0x1E00, 0x1EFF)]
    cf = [p for p in range(0x10000) if p in CF_POINTS]
    return [
        ("arabic", "arabicnormalization", "", arabic_block, alphabet(*arabic_block), arabic_words),
        ("persian", "persiannormalization", "", arabic_block, alphabet(*arabic_block), persian_words),
        ("sorani", "soraninormalization", "", arabic_block, alphabet(*arabic_block, extra=cf), sorani_words),
        ("hindi", "hindinormalization", "", [(0x0900, 0x097F)], alphabet((0x0900, 0x097F)), hindi_words),
        ("indic", "indicnormalization", "", indic_blocks, alphabet(*indic_blocks), hindi_words),
        ("german", "germannormalization", "", [(0x00, 0xFF)], alphabet((0x00, 0xFF), extra=[0x61, 0x6F, 0x75, 0x65] * 20 + [0xDF] * 5), german_words),
        ("scandinavian-folding", "scandinavianfolding", "", [(0x00, 0xFF)], alphabet((0x00, 0xFF), extra=[0x61, 0x41, 0x6F, 0x4F, 0x65, 0x45] * 20), nordic_words),
        ("scandinavian-normalization", "scandinaviannormalization", "", [(0x00, 0xFF)], alphabet((0x00, 0xFF), extra=[0x61, 0x41, 0x6F, 0x4F, 0x65, 0x45] * 20), nordic_words),
        ("greek", "greeklowercase", "", greek_block + latin, alphabet(*greek_block), greek_words),
        ("greek-lucene30", "greeklowercase", "luceneMatchVersion=LUCENE_30", greek_block, alphabet(*greek_block), greek_words),
        ("irish", "irishlowercase", "", latin, alphabet((0x41, 0x5A), (0xC0, 0xDF), extra=[0x6E, 0x74] * 30), irish_words),
        ("turkish", "turkishlowercase", "", latin, alphabet((0x41, 0x5A), (0x0300, 0x036F), extra=[0x49] * 40 + [0x0307] * 40 + [0x0130, 0x0131]), turkish_words),
        ("cjk-width", "cjkwidth", "", [(0xFF00, 0xFFEF), (0x30A0, 0x30FF)], alphabet((0xFF00, 0xFFEF), (0x30A0, 0x30FF)), []),
        ("elision-default", "elision", "", [(0x20, 0x7F), (0x2018, 0x201F)], elision_alphabet(), french_words),
        ("elision-file", "elision", "articles=normalizers-articles.txt", [(0x20, 0x7F)], elision_alphabet(), french_words),
        ("elision-file-ignore-case", "elision", "articles=normalizers-articles.txt, normalizers-articles-2.txt|ignoreCase=true", [(0x20, 0x7F)], elision_alphabet(), french_words),
    ]


def elision_alphabet():
    letters = [ord(c) for c in "lLmMtTqQuUnNsSjJdDcC"] * 6
    return letters + [0x27, 0x2019, 0x2018, 0x60, 0xB4] * 10 + COMMON + EDGE_UNITS


def load_cf_points():
    path = os.path.join(HERE, "normalizers/jvm-categories.txt")
    points = set()
    with open(path) as handle:
        for line in handle:
            if line.startswith("#"):
                continue
            first, last, name = line.split()
            if name == "Cf":
                points.update(range(int(first, 16), int(last, 16) + 1))
    return points


CF_POINTS = load_cf_points()


def elision_words(rng, words):
    """French words behind every article, apostrophe and case."""
    articles = ["l", "L", "m", "t", "qu", "QU", "Qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu",
                "lorsqu", "puisqu", "dell", "DELL", "sull", "all", "un", "x", "", "ll", "l'l"]
    out = []
    for word in words:
        article = rng.choice(articles)
        apostrophe = rng.choice(["'", "’", "‘", "`", "''"])
        out.append(article + apostrophe + word)
    return out


CJK_TYPES = ["<IDEOGRAPHIC>", "<HIRAGANA>", "<KATAKANA>", "<HANGUL>", "<ALPHANUM>", "<NUM>", "word"]
CJK_TEXT = {
    "<IDEOGRAPHIC>": list(range(0x4E00, 0x4E40)) + [0x20000, 0x2A6D6],
    "<HIRAGANA>": list(range(0x3041, 0x3060)),
    "<KATAKANA>": list(range(0x30A1, 0x30C0)),
    "<HANGUL>": list(range(0xAC00, 0xAC20)),
    "<ALPHANUM>": [ord(c) for c in "abcXYZ"],
    "<NUM>": [ord(c) for c in "0123"],
    "word": [ord(c) for c in "wq"] + EDGE_UNITS,
}


def cjk_stream(rng):
    """A stream of CJK-typed tokens, mostly adjacent, sometimes not."""
    tokens = []
    offset = 0
    for _ in range(rng.randint(0, 14)):
        token_type = rng.choice(CJK_TYPES[:4] * 3 + CJK_TYPES[4:])
        length = rng.choice([1] * 8 + [0, 2, 3])
        us = []
        for _ in range(length):
            us.extend(point_units(rng.choice(CJK_TEXT[token_type])))
        roll = rng.random()
        start = offset if roll < 0.75 else offset + rng.randint(1, 2)
        end = start + len(us)
        if rng.random() < 0.05:
            end = start + len(us) + rng.choice([1, 3])  # offsets that do not span the text
        increment = rng.choice([1] * 9 + [0, 2])
        tokens.append(token(us, keyword=rng.random() < 0.1, token_type=token_type,
                            placed=(start, end, increment)))
        offset = end
    return "\t".join(tokens)


def cjk_jobs(commit, local):
    flags = ["han", "hiragana", "katakana", "hangul"]
    rng = rng_for("cjk")
    long_run = "\t".join(token([0x4E00 + i], token_type="<IDEOGRAPHIC>", placed=(i, i + 1, 1)) for i in range(150))
    for mask in range(16):
        for unigrams in (False, True):
            params = [f + "=" + ("true" if mask >> i & 1 else "false") for i, f in enumerate(flags)]
            params.append("outputUnigrams=" + ("true" if unigrams else "false"))
            name = "cjk-bigram-%02d%s" % (mask, "-unigrams" if unigrams else "")
            committed = 60 if mask in (0, 1, 15) or unigrams and mask in (5, 10) else 15
            lines = [cjk_stream(rng) for _ in range(committed)] + [long_run, ""]
            commit.append((name, "cjkbigram", "|".join(params), lines))
            local.append((name, "cjkbigram", "|".join(params), [cjk_stream(rng) for _ in range(1500)]))


def chinese_lines(rng, count):
    pool = ["and", "the", "AND", "a", "ab", "Ab", "中", "中文", "1", "１", "ǅ", "ǅx", "Ⅻ", "ⅻ", "", "", "x",
            "ª", "ʰ", "\U00020000", "\U00010428x", "\ud800x", "ab!", "あ", "अ", "with",
            "With", "  ", "ǅ"]
    lines = []
    for _ in range(count):
        tokens = []
        for _ in range(rng.randint(1, 8)):
            word = rng.choice(pool)
            tokens.append(token(units(word) if "\ud800" not in word else [0xD800, 0x78],
                                keyword=rng.random() < 0.1))
        lines.append("\t".join(tokens))
    return lines


def persian_char_lines(rng, count):
    lines = []
    for _ in range(count):
        us = [rng.choice([0x200C, 0x200C, 0x0645, 0x06CC, 0x20, 0x61, 0x200D, 0xD800, 0x09])
              for _ in range(rng.randint(0, 30))]
        lines.append(escape(us))
    return lines + [escape([0x200C] * 300), ""]


def main():
    commit, local = [], []
    for name, factory, params, ranges, alpha, words in scripts():
        rng = rng_for(name)
        swept = []
        for first, last in ranges:
            swept.extend(range(first, last + 1))
        lines = sweep(swept)
        if factory == "elision":
            words = elision_words(rng, words)
        lines += word_lines(words, upper_ratio=0.2, rng=rng)
        lines += fuzz(rng, alpha, 300)
        commit.append((name, factory, params, lines))
        full = sweep(list(range(0x10000)) + list(range(0x10000, 0x110000, 97)) + ASTRAL)
        local.append((name, factory, params, full + fuzz(rng, alpha, 6000)))
    cjk_jobs(commit, local)
    rng = rng_for("chinese")
    commit.append(("chinese", "chinese", "", chinese_lines(rng, 400) + sweep(list(range(0x10000))[::61])))
    local.append(("chinese", "chinese", "", chinese_lines(rng, 5000) + sweep(list(range(0x10000)))))
    # Refusals and edges of the factories themselves.
    plain_line = [token(units("l'avion")), ""]
    for name, factory, params in [
        ("refuse-arabic-unknown", "arabicnormalization", "bogus=1"),
        ("refuse-greek-no-version", "greeklowercase", "luceneMatchVersion=<absent>"),
        ("refuse-greek-unknown", "greeklowercase", "lowercase=true"),
        ("refuse-elision-missing-file", "elision", "articles=normalizers-no-such-file.txt"),
        ("refuse-elision-malformed-file", "elision", "articles=normalizers-articles-malformed.txt"),
        ("refuse-elision-no-version", "elision", "articles=normalizers-articles.txt|luceneMatchVersion=<absent>"),
        ("elision-default-no-version", "elision", "luceneMatchVersion=<absent>|ignoreCase=false"),
        ("elision-classpath-file", "elision", "articles=org/apache/lucene/analysis/snowball/french_stop.txt"),
        ("refuse-cjk-unknown", "cjkbigram", "outputunigrams=true"),
        ("cjk-bigram-odd-booleans", "cjkbigram", "han=TRUE|hiragana=yes|katakana=|hangul=False"),
        ("refuse-chinese-unknown", "chinese", "x=y"),
        ("refuse-bad-version", "turkishlowercase", "luceneMatchVersion=4.7.2"),
        ("name-case-insensitive", "TurkishLowerCase", ""),
        ("name-kelvin-sign", "cj\u212awidth", ""),
    ]:
        commit.append((name, factory, params, plain_line))
    persian = persian_char_lines(rng_for("persian-char"), 300)
    write_jobs("commit", commit, persian)
    write_jobs("local", local, persian_char_lines(rng_for("persian-char-local"), 5000))


def write_jobs(kind, jobs, persian_lines):
    jobs_path = os.path.join(WORK, "jobs-normalizers%s.tsv" % ("" if kind == "commit" else "-local"))
    rows = []
    for name, factory, params, lines in jobs:
        input_path = "in/normalizers/%s/%s.txt" % (kind, name)
        write_lines(os.path.join(WORK, input_path), lines)
        rows.append("\t".join(["out/normalizers/%s/%s.tsv" % (kind, name), "filter", factory, params, input_path]))
    input_path = "in/normalizers/%s/persian-charfilter.txt" % kind
    write_lines(os.path.join(WORK, input_path), persian_lines)
    rows.append("\t".join(["out/normalizers/%s/persian-charfilter.tsv" % kind, "charfilter", "persian", "", input_path]))
    rows.append("\t".join(["out/normalizers/%s/refuse-persian-charfilter-unknown.tsv" % kind, "charfilter", "persian", "x=1", input_path]))
    os.makedirs(os.path.join(WORK, "out/normalizers", kind), exist_ok=True)
    write_lines(jobs_path, rows)


if __name__ == "__main__":
    main()
