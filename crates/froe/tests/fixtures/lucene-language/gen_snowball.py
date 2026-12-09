#!/usr/bin/env python3
"""Writes the snowball group's judge inputs and jobs, deterministically.

Usage: python3 -I gen_snowball.py <lucene-4.7.2-src root> <snowball programs dir> <work dir>

  <lucene-4.7.2-src root>  the extracted lucene-4.7.2-src.tgz (for
                           analysis/common/src/test/.../TestSnowballVocabData.zip)
  <snowball programs dir>  crates/froe/src/index/lucene/analysis/language/snowball/programs
  <work dir>               the judge's work directory

Writes <work>/in/snowball/*.txt, <work>/jobs-snowball.tsv (the committed
sample) and <work>/jobs-snowball-full.tsv (every word of every official
vocabulary, verified locally and not committed). Outputs go to
<work>/out/snowball/.
"""

import os
import random
import re
import sys
import zipfile

LANGUAGES = [
    "Armenian", "Basque", "Catalan", "Danish", "Dutch", "English", "Finnish", "French",
    "German2", "German", "Hungarian", "Irish", "Italian", "Kp", "Lovins", "Norwegian",
    "Porter", "Portuguese", "Romanian", "Russian", "Spanish", "Swedish", "Turkish",
]

VOCABULARY = {
    "Danish": "danish", "Dutch": "dutch", "English": "english", "Finnish": "finnish",
    "French": "french", "German2": "german2", "German": "german", "Hungarian": "hungarian",
    "Italian": "italian", "Kp": "kraaij_pohlmann", "Lovins": "lovins",
    "Norwegian": "norwegian", "Porter": "porter", "Portuguese": "portuguese",
    "Romanian": "romanian", "Russian": "russian", "Spanish": "spanish",
    "Swedish": "swedish", "Turkish": "turkish",
}

# Letters the four languages without an official vocabulary use.
EXTRA_ALPHABETS = {
    "Armenian": "".join(chr(c) for c in range(0x0561, 0x0588)),
    "Basque": "abcdefghijklmnopqrstuvwxyzñç",
    "Catalan": "abcdefghijklmnopqrstuvwxyzàèéíïòóúüç·'",
    "Irish": "abcdefghijklmnopqrstuvwxyzáéíóú-",
}

SAMPLE_VOCABULARY = 1000
SAMPLE_GENERATED = 500
FUZZ_STREAMS = 300


def escape(text):
    """The judge's escapes, plus a leading `!` and `@@` kept literal."""
    out = []
    units = text.encode("utf-16-le", "surrogatepass")
    for at in range(0, len(units), 2):
        unit = int.from_bytes(units[at:at + 2], "little")
        ch = chr(unit)
        if ch == "\\":
            out.append("\\\\")
        elif ch == "\t":
            out.append("\\t")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif 0xD800 <= unit <= 0xDFFF or unit < 0x20 or ch in "!@":
            out.append("\\u%04x" % unit)
        else:
            out.append(ch)
    return "".join(out)


def among_strings(programs, language):
    """Every `new Among("…")` string of a generated program."""
    source = open(os.path.join(programs, language + "Stemmer.java"), encoding="utf-8").read()
    found = []
    for literal in re.findall(r'new Among \( "((?:[^"\\]|\\.)*)"', source):
        found.append(re.sub(r"\\u([0-9A-Fa-f]{4})", lambda m: chr(int(m.group(1), 16)), literal))
    return sorted(set(found))


def vocabulary(zip_path, directory):
    with zipfile.ZipFile(zip_path) as archive:
        text = archive.read(directory + "/voc.txt").decode("utf-8")
    return [line for line in text.splitlines() if line != ""]


def generated_words(rng, letters, suffixes, count):
    """Random stems over the language's letters, ending in its rules' suffixes."""
    words = []
    for _ in range(count):
        stem = "".join(rng.choice(letters) for _ in range(rng.randint(0, 7)))
        tail = "".join(rng.choice(suffixes) for _ in range(rng.randint(1, 2))) if suffixes else ""
        words.append(stem + tail)
    return words


def fuzz_token(rng, letters, suffixes):
    kind = rng.randint(0, 11)
    base = "".join(rng.choice(letters) for _ in range(rng.randint(1, 9)))
    if suffixes:
        base += rng.choice(suffixes)
    if kind == 0:
        return base.upper()
    if kind == 1:
        return base.capitalize()
    if kind == 2:
        return base + str(rng.randint(0, 999))
    if kind == 3:
        return base[: rng.randint(0, len(base))] + "́" + base[len(base) // 2:]
    if kind == 4:
        return base + rng.choice(["\U0001F600", "\U00010400", "\U00020000"])
    if kind == 5:
        return base + rng.choice(["\ud800", "\udc00"]) + base
    if kind == 6:
        return ""
    if kind == 7:
        return (base * 60)[: rng.randint(200, 400)]
    if kind == 8:
        return "".join(chr(rng.randint(0x20, 0x2FF)) for _ in range(rng.randint(1, 8)))
    if kind == 9:
        return "!" + base
    return base


def fuzz_streams(rng, letters, suffixes):
    lines = []
    for _ in range(FUZZ_STREAMS):
        tokens = []
        for _ in range(rng.randint(1, 4)):
            token = escape(fuzz_token(rng, letters, suffixes))
            if rng.random() < 0.2:
                token = "!" + token
            if rng.random() < 0.1:
                token += "@@<ALPHANUM>"
            tokens.append(token)
        lines.append("\t".join(tokens))
    return lines


def write(path, lines):
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            handle.write(line + "\n")


def letters_of(words, language):
    letters = sorted({ch for word in words for ch in word})
    return "".join(letters) or EXTRA_ALPHABETS[language]


def main():
    lucene_root, programs, work = sys.argv[1:4]
    zip_path = os.path.join(
        lucene_root,
        "analysis/common/src/test/org/apache/lucene/analysis/snowball/TestSnowballVocabData.zip",
    )
    inputs = os.path.join(work, "in", "snowball")
    os.makedirs(inputs, exist_ok=True)
    os.makedirs(os.path.join(work, "out", "snowball"), exist_ok=True)
    jobs, full_jobs = [], []
    for index, language in enumerate(LANGUAGES):
        rng = random.Random(0x5B0 + index)
        suffixes = among_strings(programs, language)
        sample = []
        if language in VOCABULARY:
            words = vocabulary(zip_path, VOCABULARY[language])
            write(os.path.join(inputs, language + "-full.txt"), [escape(w) for w in words])
            full_jobs.append(job("full-" + language, "language=" + language, language + "-full.txt"))
            step = max(1, len(words) // SAMPLE_VOCABULARY)
            sample += words[::step][:SAMPLE_VOCABULARY]
            letters = letters_of(words, language)
        else:
            letters = EXTRA_ALPHABETS[language]
        sample += generated_words(rng, letters, suffixes, SAMPLE_GENERATED)
        sample += suffixes
        lines = [escape(w) for w in sample] + fuzz_streams(rng, letters, suffixes)
        write(os.path.join(inputs, language + ".txt"), lines)
        jobs.append(job(language, "language=" + language, language + ".txt"))
    jobs += configuration_jobs(inputs)
    write(os.path.join(work, "jobs-snowball.tsv"), jobs)
    write(os.path.join(work, "jobs-snowball-full.tsv"), full_jobs)


def job(name, params, input_name):
    return "\t".join([
        "out/snowball/%s.tsv" % name, "filter", "snowballporter", params,
        "in/snowball/" + input_name,
    ])


def configuration_jobs(inputs):
    """The factory's arguments and resources, over a small fixed stream."""
    write(os.path.join(inputs, "config.txt"), [
        "running\tRunning\tcats\tponies",
        "!running\tcaresses",
        "",
        "Häuser\thäuser\tlaufen",
    ])
    cases = [
        ("default-language", ""),
        ("unknown-language", "language=Klingon"),
        ("miscased-language", "language=english"),
        ("empty-language", "language="),
        ("unknown-parameter", "language=English|ignoreCase=true"),
        ("protected", "language=English|protected=snowball-protected.txt"),
        ("protected-two-files",
         "language=German|protected=snowball-protected.txt,snowball-protected-2.txt"),
        ("protected-missing", "language=English|protected=snowball-no-such-file.txt"),
        ("protected-without-version",
         "language=English|protected=snowball-protected.txt|luceneMatchVersion=<absent>"),
        ("without-version", "language=Porter|luceneMatchVersion=<absent>"),
        ("bad-version", "language=Porter|luceneMatchVersion=4.7.2"),
        ("classpath-protected",
         "language=English|protected=org/apache/lucene/analysis/snowball/english_stop.txt"),
    ]
    return [job("config-" + name, params, "config.txt") for name, params in cases]


if __name__ == "__main__":
    main()
