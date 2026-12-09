"""Writes the English-filter judge inputs and jobs, deterministically.

Usage: python3 -I gen_english.py <judge-work-dir> <source-dir> [full]

<source-dir> holds the Lucene 4.7.2 test word lists, unzipped from the
lucene-4.7.2-src.tgz release (analysis/common/src/test/org/apache/lucene/
analysis/):  porter/voc.txt (en/porterTestData.zip), kstem/
kstem_examples.txt (en/kstemTestData.zip), snowball/english/voc.txt and
snowball/porter/voc.txt (snowball/TestSnowballVocabData.zip).

Without `full`, every word list is sampled (every n-th word, fixed seed
for the fuzz); with `full`, all words go in (the local full-list check,
not committed). Inputs land in <work>/in/english/, outputs in
<work>/out/english/, jobs in <work>/jobs-english[-full].tsv.
"""

import os
import random
import sys


def escape(text):
    """The judge's escapes: \\\\, \\t, \\n, \\r and \\uXXXX per UTF-16 unit."""
    out = []
    for unit in utf16_units(text):
        if unit == 0x5C:
            out.append("\\\\")
        elif unit == 0x09:
            out.append("\\t")
        elif unit == 0x0A:
            out.append("\\n")
        elif unit == 0x0D:
            out.append("\\r")
        elif 0x20 <= unit < 0x7F and unit != 0x40 and unit != 0x21:
            out.append(chr(unit))
        else:
            out.append("\\u%04x" % unit)
    return "".join(out)


def utf16_units(text):
    """UTF-16 units of a str that may hold lone surrogates as code points."""
    units = []
    for ch in text:
        point = ord(ch)
        if point >= 0x10000:
            point -= 0x10000
            units.append(0xD800 + (point >> 10))
            units.append(0xDC00 + (point & 0x3FF))
        else:
            units.append(point)
    return units


def read_words(path, column=0):
    with open(path, encoding="utf-8") as handle:
        return [line.rstrip("\n").split("\t")[column] for line in handle if line.strip()]


def sample(words, count):
    if count is None or len(words) <= count:
        return list(words)
    step = len(words) / count
    return [words[int(i * step)] for i in range(count)]


LETTERS = "abcdefghijklmnopqrstuvwxyz"
SUFFIXES = ["s", "es", "ies", "ed", "ied", "ing", "ity", "ness", "ion", "ation",
            "ization", "ition", "ication", "er", "or", "ier", "eer", "izer", "ly",
            "ally", "ably", "ily", "al", "ical", "ial", "ive", "ative", "ize",
            "ment", "able", "ible", "ism", "ic", "ency", "ancy", "ence", "ance",
            "ational", "tional", "enci", "anci", "bli", "alli", "entli", "eli",
            "ousli", "ator", "alism", "iveness", "fulness", "ousness", "aliti",
            "iviti", "biliti", "logi", "icate", "alize", "iciti", "ful", "ant",
            "ement", "ent", "ou", "ous", "ate", "iti", "sses", "eed", "y", "e",
            "'s", "’s", "＇s", "'S", "’S", "ʼs", "s'", "us", "ss"]
EXOTIC = ["é", "ß", "İ", "Σ", "ж", "中", "\U0001d49c",
          "\ud800", "\udc00", "0", "7", "-", "'", "’", "＇", "Y", "A", "Z"]


def fuzz_word(rng):
    """A random word: an English-like stem, a suffix, now and then exotica."""
    stem = "".join(rng.choice(LETTERS + "aeiouy") for _ in range(rng.randint(0, 9)))
    word = stem + rng.choice(SUFFIXES + [""])
    if rng.random() < 0.2:
        at = rng.randint(0, len(word))
        word = word[:at] + rng.choice(EXOTIC) + word[at:]
    if rng.random() < 0.1:
        word = word.upper()
    if rng.random() < 0.05:
        word = word * rng.randint(3, 12)
    return word


def edge_lines():
    """Hand-picked boundaries: lengths around KStem's limits, keywords,
    types, empty tokens, multi-token streams."""
    lines = ["", "a", "is", "ies", "ing", "eed", "sses", "y", "ys", "yes"]
    for length in (48, 49, 50, 51):
        lines.append(("ab" * 30)[: length - 3] + "ing")
        lines.append(("ab" * 30)[: length - 1] + "s")
    lines += ["!running", "!cats\tcats", "cats\t!cats\t\tponies@@<ALPHANUM>",
              "john's\tJOHN'S\tjohn’s\tjohn＇s\tjohnʼs\t's\t'S\ts",
              "uses\tused\tgoes\tdoes\tdoing\tfled\tmiscarriage",
              "italians\tamericans\tchinese\tnetherlands\taides\taided",
              "hopping\thoping\tbackfilled\tmicrocoded\tunderlined\tunfilled"]
    return lines


def write(path, lines):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            handle.write(line + "\n")


def main():
    work, source = sys.argv[1], sys.argv[2]
    full = len(sys.argv) > 3 and sys.argv[3] == "full"
    count = None if full else 2500
    rng = random.Random(0x4B5354454D)
    porter_voc = read_words(os.path.join(source, "porter/voc.txt"))
    kstem_voc = read_words(os.path.join(source, "kstem/kstem_examples.txt"))
    english_voc = read_words(os.path.join(source, "snowball/english/voc.txt"))
    snowball_porter_voc = read_words(os.path.join(source, "snowball/porter/voc.txt"))
    fuzz = [escape(fuzz_word(rng)) for _ in range(800)]
    multi = ["\t".join(escape(fuzz_word(rng)) for _ in range(rng.randint(2, 6)))
             for _ in range(100)]
    edges = ["\t".join(escape(token) for token in line.split("\t")) if line else line
             for line in edge_lines()]
    # Keyword marks and types are syntax, so restore them after escaping.
    edges = [line.replace("\\u0021", "!").replace("\\u0040\\u0040", "@@") for line in edges]

    def words(*lists):
        merged = []
        for word_list in lists:
            merged += [escape(word) for word in sample(word_list, count)]
        return merged

    suffix = "-full" if full else ""
    inputs = {
        "porter": words(porter_voc, snowball_porter_voc) + edges + fuzz + multi,
        "kstem": words(kstem_voc, english_voc) + edges + fuzz + multi,
        "minimal": words(english_voc) + edges + fuzz + multi,
        "possessive": edges + fuzz + multi + words(sample(english_voc, 300)),
        "refusal": ["cats"],
    }
    for name, lines in inputs.items():
        write(os.path.join(work, "in/english/%s%s.txt" % (name, suffix)), lines)
    jobs = [
        ("porterstem", "", "porter"),
        ("kstem", "", "kstem"),
        ("englishminimalstem", "", "minimal"),
        ("englishpossessive", "", "possessive"),
        ("englishpossessive", "luceneMatchVersion=LUCENE_35", "possessive"),
        ("englishpossessive", "luceneMatchVersion=3.6", "possessive"),
        ("englishpossessive", "luceneMatchVersion=<absent>", "refusal"),
        ("porterstem", "bogus=1", "refusal"),
        ("KStem", "", "refusal"),
        ("englishminimalstem", "luceneMatchVersion=4.7.2", "refusal"),
    ]
    rows = []
    for index, (factory, params, input_name) in enumerate(jobs):
        output = "out/english/%02d-%s%s.tsv" % (index, factory.lower(), suffix)
        rows.append("\t".join([output, "filter", factory, params,
                               "in/english/%s%s.txt" % (input_name, suffix)]))
    os.makedirs(os.path.join(work, "out/english"), exist_ok=True)
    write(os.path.join(work, "jobs-english%s.tsv" % suffix), rows)


if __name__ == "__main__":
    main()
