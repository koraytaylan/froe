#!/usr/bin/env python3
"""Writes the stemmers group's judge inputs and jobs, deterministically.

Usage: python3 -I gen_stemmers.py <lucene-4.7.2 root> <analyzers sources> <work dir>

  <lucene-4.7.2 root>   the extracted lucene-4.7.2-src.tgz (for the test data
                        under analysis/common/src/test/org/apache/lucene/analysis)
  <analyzers sources>   org/apache/lucene/analysis of the extracted
                        lucene-analyzers-common-4.7.2-sources.jar (for the
                        stemmers' own literals and the stop word files)
  <work dir>            the judge's work directory

Writes <work>/in/stemmers/*.txt, <work>/jobs-stemmers.tsv (the committed
sample) and <work>/jobs-stemmers-full.tsv (every word of every test data
file, verified locally and not committed). Outputs go to
<work>/out/stemmers/. See stemmers/README.md.
"""

import os
import random
import re
import sys
import zipfile

SAMPLE_DATA = 800
SAMPLE_GENERATED = 400
FUZZ_STREAMS = 200
SAMPLE_LITERALS = 300

# SPI name -> (test data, stop word files, stemmer sources for literals).
# Test data entries are "zip:<path>:<member>" or "txt:<path>"; the first
# tab-separated column of each line is the input word.
FILTERS = {
    "arabicstem": ([], ["ar/stopwords.txt"], ["ar/ArabicStemmer.java"]),
    "bulgarianstem": ([], ["bg/stopwords.txt"], ["bg/BulgarianStemmer.java"]),
    "brazilianstem": (["zip:pt/ptlighttestdata.zip:ptlight.txt"], ["br/stopwords.txt"],
                      ["br/BrazilianStemmer.java"]),
    "czechstem": ([], ["cz/stopwords.txt"], ["cz/CzechStemmer.java"]),
    "germanlightstem": (["zip:de/delighttestdata.zip:delight.txt"], ["snowball/german_stop.txt"],
                        ["de/GermanLightStemmer.java"]),
    "germanminimalstem": (["zip:de/deminimaltestdata.zip:deminimal.txt"],
                          ["snowball/german_stop.txt"], ["de/GermanMinimalStemmer.java"]),
    "germanstem": (["txt:de/data.txt", "zip:de/delighttestdata.zip:delight.txt"],
                   ["snowball/german_stop.txt"], ["de/GermanStemmer.java"]),
    "greekstem": ([], ["el/stopwords.txt"], ["el/GreekStemmer.java"]),
    "spanishlightstem": (["zip:es/eslighttestdata.zip:eslight.txt"],
                         ["snowball/spanish_stop.txt"], ["es/SpanishLightStemmer.java"]),
    "finnishlightstem": (["zip:fi/filighttestdata.zip:filight.txt"],
                         ["snowball/finnish_stop.txt"], ["fi/FinnishLightStemmer.java"]),
    "frenchlightstem": (["zip:fr/frlighttestdata.zip:frlight.txt"],
                        ["snowball/french_stop.txt"], ["fr/FrenchLightStemmer.java"]),
    "frenchminimalstem": (["zip:fr/frminimaltestdata.zip:frminimal.txt"],
                          ["snowball/french_stop.txt"], ["fr/FrenchMinimalStemmer.java"]),
    "galicianminimalstem": (["zip:gl/gltestdata.zip:gl.txt"], ["gl/stopwords.txt"],
                            ["gl/galician.rslp"]),
    "galicianstem": (["zip:gl/gltestdata.zip:gl.txt"], ["gl/stopwords.txt"],
                     ["gl/galician.rslp", "gl/GalicianStemmer.java"]),
    "hindistem": ([], ["hi/stopwords.txt"], ["hi/HindiStemmer.java"]),
    "hungarianlightstem": (["zip:hu/hulighttestdata.zip:hulight.txt"],
                           ["snowball/hungarian_stop.txt"], ["hu/HungarianLightStemmer.java"]),
    "indonesianstem": ([], ["id/stopwords.txt"], ["id/IndonesianStemmer.java"]),
    "italianlightstem": (["zip:it/itlighttestdata.zip:itlight.txt"],
                         ["snowball/italian_stop.txt"], ["it/ItalianLightStemmer.java"]),
    "latvianstem": ([], ["lv/stopwords.txt"], ["lv/LatvianStemmer.java"]),
    "norwegianlightstem": (["txt:no/nb_light.txt", "txt:no/nn_light.txt"],
                           ["snowball/norwegian_stop.txt"], ["no/NorwegianLightStemmer.java"]),
    "norwegianminimalstem": (["txt:no/nb_minimal.txt", "txt:no/nn_minimal.txt"],
                             ["snowball/norwegian_stop.txt"],
                             ["no/NorwegianMinimalStemmer.java"]),
    "portugueselightstem": (["zip:pt/ptlighttestdata.zip:ptlight.txt"],
                            ["snowball/portuguese_stop.txt"], ["pt/PortugueseLightStemmer.java"]),
    "portugueseminimalstem": (["zip:pt/ptminimaltestdata.zip:ptminimal.txt"],
                              ["snowball/portuguese_stop.txt"], ["pt/portuguese.rslp"]),
    "portuguesestem": (["zip:pt/ptrslptestdata.zip:ptrslp.txt"],
                       ["snowball/portuguese_stop.txt"],
                       ["pt/portuguese.rslp", "pt/PortugueseStemmer.java"]),
    "russianlightstem": (["zip:ru/rulighttestdata.zip:rulight.txt"],
                         ["snowball/russian_stop.txt"], ["ru/RussianLightStemmer.java"]),
    "soranistem": (["zip:ckb/ckbtestdata.zip:testdata.txt"], ["ckb/stopwords.txt"],
                   ["ckb/SoraniStemmer.java"]),
    "swedishlightstem": (["zip:sv/svlighttestdata.zip:svlight.txt"],
                         ["snowball/swedish_stop.txt"], ["sv/SwedishLightStemmer.java"]),
}

# Extra parameter sets replayed over a filter's whole sample.
VARIANTS = {
    "indonesianstem": [("nonderivational", "stemDerivational=false")],
    "norwegianlightstem": [("nn", "variant=nn"), ("no", "variant=no"), ("nb", "variant=nb")],
    "norwegianminimalstem": [("nn", "variant=nn"), ("no", "variant=no"), ("nb", "variant=nb")],
}

# The deprecated string stemmers without a factory, built directly.
OLD = {
    "french": (["zip:fr/frlighttestdata.zip:frlight.txt", "voc:french"],
               ["snowball/french_stop.txt"], ["fr/FrenchStemmer.java"]),
    "dutch": (["voc:dutch"], ["snowball/dutch_stop.txt"], ["nl/DutchStemmer.java"]),
    "dutch-dict": (["voc:dutch"], ["snowball/dutch_stop.txt"], ["nl/DutchStemmer.java"]),
}

LOCALES = {"de-DE": "german", "fr-FR": "french", "nl-NL": "dutch", "pt-BR": "portuguese"}


def escape(text):
    """The judge's escapes, plus a leading `!` and `@@` kept literal."""
    out = []
    units = text.encode("utf-16-le", "surrogatepass")
    for at in range(0, len(units), 2):
        unit = int.from_bytes(units[at:at + 2], "little")
        ch = chr(unit)
        if ch == "\\":
            out.append("\\\\")
        elif 0xD800 <= unit <= 0xDFFF or unit < 0x20 or ch in "!@":
            out.append("\\u%04x" % unit)
        else:
            out.append(ch)
    return "".join(out)


def read_source(sources, name):
    return open(os.path.join(sources, name), encoding="utf-8").read()


def literals(sources, names):
    """Every string and char literal of a stemmer's source or rules file."""
    found = set()
    for name in names:
        text = read_source(sources, name)
        decode = lambda s: re.sub(r"\\u([0-9A-Fa-f]{4})", lambda m: chr(int(m.group(1), 16)), s)
        for literal in re.findall(r'"((?:[^"\\\n]|\\.)*)"', text):
            found.add(decode(literal))
        for literal in re.findall(r"'((?:[^'\\\n]|\\u[0-9A-Fa-f]{4}))'", text):
            found.add(decode(literal))
    return sorted(word for word in found if word and len(word) < 20 and " " not in word)


def data_words(test_root, entries):
    words = []
    for entry in entries:
        kind, rest = entry.split(":", 1)
        if kind == "zip":
            path, member = rest.split(":")
            with zipfile.ZipFile(os.path.join(test_root, path)) as archive:
                text = archive.read(member).decode("utf-8")
        elif kind == "voc":
            path = os.path.join(test_root, "snowball/TestSnowballVocabData.zip")
            with zipfile.ZipFile(path) as archive:
                text = archive.read(rest + "/voc.txt").decode("utf-8")
        else:
            text = open(os.path.join(test_root, rest), encoding="utf-8").read()
        for line in text.splitlines():
            if line and not line.startswith("#"):
                words.append(line.split("\t")[0])
    return words


def stop_words(sources, names):
    words = []
    for name in names:
        for line in read_source(sources, name).splitlines():
            word = line.split("|")[0].strip()
            if word and not word.startswith("#"):
                words.append(word)
    return words


def letters_of(words):
    return "".join(sorted({ch for word in words for ch in word if ch.isalpha()}))


def generated_words(rng, letters, affixes, count):
    """Random stems over the language's letters, with its own affixes."""
    words = []
    for _ in range(count):
        stem = "".join(rng.choice(letters) for _ in range(rng.randint(0, 7)))
        head = rng.choice(affixes) if affixes and rng.random() < 0.3 else ""
        tail = "".join(rng.choice(affixes) for _ in range(rng.randint(1, 2))) if affixes else ""
        words.append(head + stem + tail)
    return words


def fuzz_token(rng, letters, affixes):
    kind = rng.randint(0, 12)
    base = "".join(rng.choice(letters) for _ in range(rng.randint(1, 9)))
    if affixes:
        base += rng.choice(affixes)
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
        return rng.choice(["", base[:1]])
    if kind == 7:
        return (base * 60)[: rng.randint(200, 400)]
    if kind == 8:
        return "".join(chr(rng.randint(0x20, 0x4FF)) for _ in range(rng.randint(1, 8)))
    if kind == 9:
        return "Σ" + base + rng.choice(["Σ", "ς", "σ", "İ", "I"])
    if kind == 10:
        return base + "-" + base
    return base


def fuzz_streams(rng, letters, affixes):
    lines = []
    for _ in range(FUZZ_STREAMS):
        tokens = []
        for _ in range(rng.randint(1, 4)):
            token = escape(fuzz_token(rng, letters, affixes))
            if rng.random() < 0.2:
                token = "!" + token
            if rng.random() < 0.1:
                token += "@@<ALPHANUM>"
            tokens.append(token)
        lines.append("\t".join(tokens))
    return lines


def sample_lines(rng, words, stops, affixes):
    unique = list(dict.fromkeys(words))
    step = max(1, len(unique) // SAMPLE_DATA)
    sample = unique[::step][:SAMPLE_DATA] + stops
    letters = letters_of(unique + stops + affixes) or "abc"
    # Without test data, generated words make up the difference.
    generated = SAMPLE_GENERATED if unique else SAMPLE_GENERATED + SAMPLE_DATA // 2
    sample += generated_words(rng, letters, affixes, generated)
    sample += affixes[::max(1, len(affixes) // SAMPLE_LITERALS)]
    return [escape(w) for w in sample] + fuzz_streams(rng, letters, affixes)


def write(path, lines):
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            handle.write(line + "\n")


def job(name, kind, target, params, input_name):
    return "\t".join([
        "out/stemmers/%s.tsv" % name, kind, target, params, "in/stemmers/" + input_name,
    ])


def filter_jobs(test_root, sources, inputs, seed):
    jobs, full = [], []
    for index, (name, (data, stops, source)) in enumerate(sorted(FILTERS.items())):
        rng = random.Random(seed + index)
        words = data_words(test_root, data)
        affixes = literals(sources, source)
        write(os.path.join(inputs, name + ".txt"),
              sample_lines(rng, words, stop_words(sources, stops), affixes))
        jobs.append(job(name, "filter", name, "", name + ".txt"))
        for suffix, params in VARIANTS.get(name, []):
            jobs.append(job(name + "-" + suffix, "filter", name, params, name + ".txt"))
        if words:
            write(os.path.join(inputs, name + "-full.txt"), [escape(w) for w in words])
            full.append(job("full-" + name, "filter", name, "", name + "-full.txt"))
    return jobs, full


def old_jobs(test_root, sources, inputs, seed):
    jobs, full = [], []
    for index, (name, (data, stops, source)) in enumerate(sorted(OLD.items())):
        rng = random.Random(seed + 100 + index)
        words = data_words(test_root, data)
        affixes = literals(sources, source)
        lines = sample_lines(rng, words, stop_words(sources, stops), affixes)
        lines += [escape(w) for w in ["Kind", "kind", "EI", "fiets", "bromfietsen", "Ab", "aB"]]
        write(os.path.join(inputs, "old-" + name + ".txt"), lines)
        jobs.append(job("old-" + name, "old", name, "", "old-" + name + ".txt"))
        write(os.path.join(inputs, "old-" + name + "-full.txt"), [escape(w) for w in words])
        full.append(job("full-old-" + name, "old", name, "", "old-" + name + "-full.txt"))
    return jobs, full


def lower_lines(rng, words, count):
    """Final-sigma and dotted-I contexts, then upper-cased data words."""
    contexts = ["Σ", "ΑΣ", "ΣΑ", "ΑΣΑ", "ΑΣ1", "1Σ", "Α Σ", "ΑΣ Α", "ΆΣ", "ΑΣ́",
                "Α.Σ", "Α'Σ", "ΑΣ'Α", "ΑΣ-Α", "aΣ", "AΣ", "\U00010400Σ", "Σ\U00010400",
                "ͅΣ", "ᾼΣ", "ΑΣͅ", "ΑΣΣ", "ΣΣ", "İ", "İI", "Iİ", "İ̇",
                "ΑΣ­", "­Σ", "Α­Σ", "Α:Σ", "ΑΣ:Α", "Α’Σ", "Α_Σ", "ΑΣ_"]
    lines = list(contexts)
    pieces = ["Σ", "Α", "a", "1", " ", ".", "'", "́", "İ", "\U00010400", "-", "­",
              ":", "_", "ß", "İ", "Ω"]
    for _ in range(count):
        lines.append("".join(rng.choice(pieces) for _ in range(rng.randint(1, 8))))
    step = max(1, len(words) // 200)
    lines += [w.upper() for w in words[::step][:200]]
    return [escape(line) for line in lines]


def lower_jobs(test_root, inputs, seed):
    jobs, full = [], []
    for index, (tag, vocabulary) in enumerate(sorted(LOCALES.items())):
        rng = random.Random(seed + 200 + index)
        words = data_words(test_root, ["voc:" + vocabulary])
        write(os.path.join(inputs, "lower-" + tag + ".txt"), lower_lines(rng, words, 300))
        jobs.append(job("lower-" + tag, "lower", tag, "", "lower-" + tag + ".txt"))
        write(os.path.join(inputs, "lower-" + tag + "-full.txt"), lower_lines(rng, words, 20000))
        full.append(job("full-lower-" + tag, "lower", tag, "", "lower-" + tag + "-full.txt"))
    return jobs, full


def configuration_jobs(inputs):
    """Arguments each factory refuses or accepts, over a small fixed stream."""
    write(os.path.join(inputs, "config.txt"), ["hus\thusene\t!husene", "", "kucing\tmemakan"])
    cases = [("unknown-" + name, name, "foo=bar") for name in sorted(FILTERS)]
    cases += [
        ("norwegianlight-invalid", "norwegianlightstem", "variant=xx"),
        ("norwegianlight-upper", "norwegianlightstem", "variant=NB"),
        ("norwegianlight-empty", "norwegianlightstem", "variant="),
        ("norwegianlight-invalid-and-unknown", "norwegianlightstem", "variant=xx|foo=bar"),
        ("norwegianminimal-invalid", "norwegianminimalstem", "variant=nynorsk"),
        ("indonesian-false-upper", "indonesianstem", "stemDerivational=FALSE"),
        ("indonesian-yes", "indonesianstem", "stemDerivational=yes"),
        ("indonesian-true", "indonesianstem", "stemDerivational=true"),
        ("without-version", "germanlightstem", "luceneMatchVersion=<absent>"),
        ("bad-version", "germanlightstem", "luceneMatchVersion=4.7.2"),
    ]
    return [job("config-" + name, "filter", target, params, "config.txt")
            for name, target, params in cases]


def main():
    lucene_root, sources, work = sys.argv[1:4]
    test_root = os.path.join(lucene_root, "analysis/common/src/test/org/apache/lucene/analysis")
    inputs = os.path.join(work, "in", "stemmers")
    os.makedirs(inputs, exist_ok=True)
    os.makedirs(os.path.join(work, "out", "stemmers"), exist_ok=True)
    seed = 0x57E3
    jobs, full = filter_jobs(test_root, sources, inputs, seed)
    more, more_full = old_jobs(test_root, sources, inputs, seed)
    lower, lower_full = lower_jobs(test_root, inputs, seed)
    jobs += more + lower + configuration_jobs(inputs)
    jobs += [
        "out/stemmers/tables.tsv\ttables\t-\t\t",
        "out/stemmers/rslp-pt.tsv\trslp\tportuguese.rslp\t\t",
        "out/stemmers/rslp-gl.tsv\trslp\tgalician.rslp\t\t",
        "out/stemmers/breaks.tsv\tbreaks\t-\t\t",
    ]
    write(os.path.join(work, "jobs-stemmers.tsv"), jobs)
    write(os.path.join(work, "jobs-stemmers-full.tsv"), full + more_full + lower_full)


if __name__ == "__main__":
    main()
