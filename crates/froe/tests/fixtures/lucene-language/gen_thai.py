"""Deterministic inputs for the Thai vectors (README: thai/README.md).

    python3 -I gen_thai.py <work-dir>

Writes <work-dir>/in/thai/*.txt and two jobs files: <work-dir>/jobs-thai.tsv
for LanguageJudge (thaiword factory jobs) and <work-dir>/jobs-thai-judge.tsv
for thai/ThaiJudge.java (raw boundaries, explicit-offset streams). Outputs go
to <work-dir>/out/thai/. Words come from the image JDK's own Thai word list,
which froe embeds (crates/froe/src/java/break_iterator/thai-words.txt).
"""

import os
import random
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
DICT = os.path.join(
    HERE, "..", "..", "..", "src", "java", "break_iterator", "thai-words.txt"
)


def decode_dictionary():
    """The image's Thai word list (froe's `src/java/break_iterator/thai-words.txt`)
    and its alphabet, in code point order."""
    with open(DICT, encoding="utf-8") as listed:
        words = sorted(line for line in listed.read().split("\n") if line and not line.startswith("#"))
    return words, sorted({ch for word in words for ch in word})


SAFE = set(range(0x20, 0x7F)) - {ord("\\"), ord("~"), ord("@"), ord("!")}


def escape(text):
    """LanguageJudge's escapes, by UTF-16 unit; Thai kept literal."""
    units = text.encode("utf-16-be", "surrogatepass")
    out = []
    for at in range(0, len(units), 2):
        unit = (units[at] << 8) | units[at + 1]
        if unit in SAFE or 0x0E01 <= unit <= 0x0E5B:
            out.append(chr(unit))
        else:
            out.append("\\u%04x" % unit)
    return "".join(out)


THAI_CHARS = [chr(c) for c in range(0x0E01, 0x0E3B)] + [chr(c) for c in range(0x0E3F, 0x0E5C)]
NOISE = (
    list(" .,-'\"?!()") + list("0123456789") + list("abcXYZ")
    + [chr(c) for c in range(0x0E50, 0x0E5A)]
    + ["ๆ", "ฯ", "่", "้", "๊", "๋", "็", "์", "ั", "ิ"]
    + ["​", " ", "　", "￿", "￾", "฀", "๿", "๜", "฻"]
    + ["\ud800", "\udc00", "\U0001f600", "\U00020000", "́", "中", "ا"]
)


def thai_text(rng, words, alphabet):
    """One text: dictionary words with noise, random syllables, or both."""
    shape = rng.random()
    parts = []
    count = rng.choice([1, 1, 2, 3, 4, 6, 10])
    for _ in range(count):
        roll = rng.random()
        if roll < 0.6:
            parts.append(rng.choice(words))
        elif roll < 0.8:
            parts.append("".join(rng.choice(THAI_CHARS) for _ in range(rng.randint(1, 6))))
        elif roll < 0.9:
            parts.append("".join(rng.choice(alphabet) for _ in range(rng.randint(1, 4))))
        else:
            parts.append("".join(rng.choice(NOISE) for _ in range(rng.randint(1, 3))))
        if shape < 0.15:
            parts.append(rng.choice(NOISE))
    text = "".join(parts)
    if shape > 0.97:
        text = text * rng.randint(5, 40)
    return text


def boundary_texts(rng, words, alphabet, count):
    texts = ["", "ภาษาไทย", "ภาษาไทยเป็นภาษาราชการ", "￿", "ก￿ก", "ก\ud800", "\udc00ก"]
    texts += words[:: max(1, len(words) // 800)]
    while len(texts) < count:
        texts.append(thai_text(rng, words, alphabet))
    return texts


def token(rng, words, alphabet):
    roll = rng.random()
    if roll < 0.6:
        text = thai_text(rng, words, alphabet)
    elif roll < 0.75:
        text = rng.choice(["hello", "ABC", "x" + rng.choice(words), "123", ""])
    else:
        text = rng.choice(NOISE) + rng.choice(words)
    keyword = "!" if rng.random() < 0.15 else ""
    kind = rng.choice(["", "", "@@<ALPHANUM>", "@@<SOUTHEAST_ASIAN>", "@@<NUM>"])
    return keyword + escape(text) + kind


def stream_lines(rng, words, alphabet, count):
    lines = ["", "ภาษาไทย", "ภาษาไทยเป็นภาษาราชการ\thello\tไทย"]
    while len(lines) < count:
        lines.append("\t".join(token(rng, words, alphabet) for _ in range(rng.randint(1, 5))))
    return lines


def explicit_lines(rng, words, alphabet, count):
    lines = []
    while len(lines) < count:
        offset, fields = rng.randint(0, 5), []
        for _ in range(rng.randint(1, 4)):
            text = thai_text(rng, words, alphabet) if rng.random() < 0.8 else "abc"
            length = len(text.encode("utf-16-le", "surrogatepass")) // 2
            span = length if rng.random() < 0.5 else rng.choice([0, 1, length + 3, max(0, length - 1)])
            increment = rng.choice([1, 1, 0, 2, 5])
            fields.append(
                "~".join([escape(text), str(offset), str(offset + span), str(increment),
                          rng.choice(["word", "<ALPHANUM>"]), rng.choice(["0", "0", "1"])])
            )
            offset += span + rng.randint(0, 2)
        lines.append("\t".join(fields) + "\tend=" + str(offset))
    return lines


def write(path, lines):
    with open(path, "w", encoding="utf-8", newline="\n") as out:
        for line in lines:
            out.write(line + "\n")


def main(work):
    words, alphabet = decode_dictionary()
    os.makedirs(os.path.join(work, "in", "thai"), exist_ok=True)
    os.makedirs(os.path.join(work, "out", "thai"), exist_ok=True)
    stopwords = open(os.path.join(HERE, "..", "..", "..", "src", "index", "lucene", "analysis",
                                  "language", "data", "th_stopwords.txt"), encoding="utf-8").read().split()
    write(os.path.join(work, "in", "thai", "dictionary-words.txt"), [escape(w) for w in words])
    rng = random.Random(0x7A1)
    sample = boundary_texts(rng, words, alphabet, 9000) + stopwords
    write(os.path.join(work, "in", "thai", "breaks.txt"), [escape(t) for t in sample])
    rng = random.Random(0x7A2)
    full = boundary_texts(rng, words, alphabet, 150000)
    write(os.path.join(work, "in", "thai", "breaks-full.txt"), [escape(t) for t in full])
    rng = random.Random(0x7A3)
    streams = stream_lines(rng, words, alphabet, 400)
    write(os.path.join(work, "in", "thai", "streams.txt"), streams)
    write(os.path.join(work, "in", "thai", "streams-small.txt"), streams[:30])
    rng = random.Random(0x7A4)
    write(os.path.join(work, "in", "thai", "explicit.txt"), explicit_lines(rng, words, alphabet, 400))

    jobs = []
    for version in ["LUCENE_47", "LUCENE_30", "LUCENE_31"]:
        jobs.append(f"out/thai/thaiword-{version}.tsv\tfilter\tthaiword\tluceneMatchVersion={version}\tin/thai/streams.txt")
    small = "in/thai/streams-small.txt"
    jobs.append(f"out/thai/thaiword-LUCENE_CURRENT.tsv\tfilter\tthaiword\tluceneMatchVersion=LUCENE_CURRENT\t{small}")
    jobs.append(f"out/thai/thaiword-no-version.tsv\tfilter\tthaiword\tluceneMatchVersion=<absent>\t{small}")
    jobs.append(f"out/thai/thaiword-unknown-parameter.tsv\tfilter\tThaiWord\tbogus=1\t{small}")
    jobs.append(f"out/thai/thaiword-mixed-case.tsv\tfilter\tThaiWord\t\t{small}")
    write(os.path.join(work, "jobs-thai.tsv"), jobs)
    write(os.path.join(work, "jobs-thai-judge.tsv"), [
        "out/thai/boundaries.tsv\tbreaks\t\tin/thai/breaks.txt",
        "out/thai/boundaries-full.tsv\tbreaks\t\tin/thai/breaks-full.txt",
        "out/thai/boundaries-dictionary.tsv\tbreaks\t\tin/thai/dictionary-words.txt",
        "out/thai/explicit-LUCENE_47.tsv\texplicit\tversion=LUCENE_47\tin/thai/explicit.txt",
        "out/thai/explicit-LUCENE_30.tsv\texplicit\tversion=LUCENE_30\tin/thai/explicit.txt",
    ])
    print(f"{len(words)} dictionary words, alphabet of {len(alphabet)}")


if __name__ == "__main__":
    main(sys.argv[1])
