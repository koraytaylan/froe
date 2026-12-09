#!/usr/bin/env python3 -I
"""Writes the language-analyzer judge inputs and jobs, deterministically.

Usage: python3 -I gen_analyzers.py <lucene-4.7.2-src-dir> <work-dir>

<lucene-4.7.2-src-dir> is the unpacked lucene-4.7.2-src.tgz (sha1
47ee3825d8c0e0c67f7e17d84c9e8f8a896ccf7b); word pools come from its
analysis/common test data and from the analyzers' own stop files there.
<work-dir> is the judge's work directory: inputs go to in/analyzers/,
the job list to jobs-analyzers.tsv, outputs to out/analyzers/.
"""

import os
import random
import sys
import zipfile

TEST = "analysis/common/src/test/org/apache/lucene/analysis/"
MAIN = "analysis/common/src/resources/org/apache/lucene/analysis/"

# class -> (package, word sources)
CLASSES = {
    "ar.ArabicAnalyzer": ["stop:ar/stopwords.txt", "alpha:arabic"],
    "bg.BulgarianAnalyzer": ["stop:bg/stopwords.txt", "alpha:cyrillic"],
    "br.BrazilianAnalyzer": ["stop:br/stopwords.txt", "zip:pt/ptlighttestdata.zip"],
    "ca.CatalanAnalyzer": ["stop:ca/stopwords.txt", "zip:es/eslighttestdata.zip", "elide:ca"],
    "cjk.CJKAnalyzer": ["stop:cjk/stopwords.txt", "alpha:cjk"],
    "ckb.SoraniAnalyzer": ["stop:ckb/stopwords.txt", "zip:ckb/ckbtestdata.zip"],
    "cz.CzechAnalyzer": ["stop:cz/stopwords.txt", "alpha:czech"],
    "da.DanishAnalyzer": ["stop:snowball/danish_stop.txt", "voc:danish"],
    "de.GermanAnalyzer": ["stop:snowball/german_stop.txt", "zip:de/delighttestdata.zip"],
    "el.GreekAnalyzer": ["stop:el/stopwords.txt", "alpha:greek"],
    "en.EnglishAnalyzer": ["voc:english", "possessive"],
    "es.SpanishAnalyzer": ["stop:snowball/spanish_stop.txt", "zip:es/eslighttestdata.zip"],
    "eu.BasqueAnalyzer": ["stop:eu/stopwords.txt", "alpha:latin"],
    "fa.PersianAnalyzer": ["stop:fa/stopwords.txt", "alpha:persian"],
    "fi.FinnishAnalyzer": ["stop:snowball/finnish_stop.txt", "zip:fi/filighttestdata.zip"],
    "fr.FrenchAnalyzer": ["stop:snowball/french_stop.txt", "zip:fr/frlighttestdata.zip", "elide:fr"],
    "ga.IrishAnalyzer": ["stop:ga/stopwords.txt", "alpha:latin", "elide:ga"],
    "gl.GalicianAnalyzer": ["stop:gl/stopwords.txt", "zip:gl/gltestdata.zip"],
    "hi.HindiAnalyzer": ["stop:hi/stopwords.txt", "alpha:devanagari"],
    "hu.HungarianAnalyzer": ["stop:snowball/hungarian_stop.txt", "zip:hu/hulighttestdata.zip"],
    "hy.ArmenianAnalyzer": ["stop:hy/stopwords.txt", "alpha:armenian"],
    "id.IndonesianAnalyzer": ["stop:id/stopwords.txt", "alpha:latin"],
    "it.ItalianAnalyzer": ["stop:snowball/italian_stop.txt", "zip:it/itlighttestdata.zip", "elide:it"],
    "lv.LatvianAnalyzer": ["stop:lv/stopwords.txt", "alpha:latvian"],
    "nl.DutchAnalyzer": ["stop:snowball/dutch_stop.txt", "voc:dutch", "dutch-dict"],
    "no.NorwegianAnalyzer": ["stop:snowball/norwegian_stop.txt", "voc:norwegian"],
    "pt.PortugueseAnalyzer": ["stop:snowball/portuguese_stop.txt", "zip:pt/ptlighttestdata.zip"],
    "ro.RomanianAnalyzer": ["stop:ro/stopwords.txt", "voc:romanian"],
    "ru.RussianAnalyzer": ["stop:snowball/russian_stop.txt", "zip:ru/rulighttestdata.zip"],
    "sv.SwedishAnalyzer": ["stop:snowball/swedish_stop.txt", "zip:sv/svlighttestdata.zip"],
    "th.ThaiAnalyzer": ["stop:th/stopwords.txt", "alpha:thai"],
    "tr.TurkishAnalyzer": ["stop:tr/stopwords.txt", "voc:turkish"],
}

ALPHABETS = {
    "arabic": "ابتثجحخدذرسشصضطظعغفقكلمنهويىةءآأإؤئًٌٍَُِّْـ",
    "persian": "ابپتثجچحخدذرزژسشصضطظعغفقکگلمنوهیيكةۀأإآ‌",
    "cyrillic": "абвгдежзийклмнопрстуфхцчшщъьюяѝАБВГДЕ",
    "cjk": "日本語中文汉字漢字ひらがなカタカナｶﾀｶﾅ한국어조선말ａｂｃ１２３ーｰ々〆",
    "czech": "aábcčdďeéěfghiíjklmnňoópqrřsštťuúůvwxyýzž",
    "greek": "αβγδεζηθικλμνξοπρσςτυφχψωάέήίόύώϊϋΐΰΑΒΓΔΕΣΩ",
    "latin": "abcdefghijklmnopqrstuvwxyzáéíóúñçàèìòùâêîôûäëïöüßÁÉÍÓÚ",
    "devanagari": "अआइईउऊऋएऐओऔकखगघङचछजझञटठडढणतथदधनपफबभमयरलवशषसहािीुूृेैोौंःँ़्ॉॅक़ख़ग़",
    "armenian": "աբգդեզէըթժիլխծկհձղճմյնշոչպջռսվտրցւփքօֆևԱԲԳ",
    "latvian": "aābcčdeēfgģhiījkķlļmnņoprsštuūvzžAĀ",
    "thai": "กขฃคฅฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรลวศษสหฬอฮะัาำิีึืุูเแโใไ็่้๊๋์๐๑๒",
}

ELISIONS = {
    "fr": ["l", "m", "t", "qu", "n", "s", "j", "d", "c", "jusqu", "quoiqu", "lorsqu", "puisqu"],
    "ca": ["d", "l", "m", "n", "s", "t"],
    "it": ["c", "l", "all", "dall", "dell", "nell", "sull", "coll", "pell", "gl", "agl", "un", "v"],
    "ga": ["d", "m", "b", "h-", "n-", "t-", "h", "n", "t"],
}

SEPARATORS = [" ", " ", " ", ", ", ". ", "\n", " - ", "; ", "\t", "  ", "/", "!", "?"]
VERSIONS_OLD = ["LUCENE_30", "LUCENE_31", "LUCENE_32", "LUCENE_36", "LUCENE_40", "LUCENE_44"]


def stop_words(src, path):
    text = open(os.path.join(src, MAIN, path), encoding="utf-8").read()
    words = []
    for line in text.splitlines():
        line = line.split("|")[0]
        if line.startswith("#"):
            continue
        words.extend(w for w in line.split() if w)
    return words


def pool(src, sources, rng):
    words = []
    for source in sources:
        kind, _, arg = source.partition(":")
        if kind == "stop":
            words += stop_words(src, arg)
        elif kind == "zip":
            with zipfile.ZipFile(os.path.join(src, TEST, arg)) as archive:
                name = archive.namelist()[0]
                lines = archive.read(name).decode("utf-8").splitlines()
            words += [l.split("\t")[0].split()[0] for l in rng.sample(lines, min(3000, len(lines))) if l.strip()]
        elif kind == "voc":
            with zipfile.ZipFile(os.path.join(src, TEST, "snowball/TestSnowballVocabData.zip")) as archive:
                lines = archive.read(arg + "/voc.txt").decode("utf-8").splitlines()
            words += rng.sample(lines, min(3000, len(lines)))
        elif kind == "alpha":
            letters = ALPHABETS[arg]
            words += ["".join(rng.choice(letters) for _ in range(rng.randint(1, 12))) for _ in range(1500)]
        elif kind == "elide":
            base = [w for w in words if w] or ["casa"]
            for _ in range(600):
                article = rng.choice(ELISIONS[arg])
                apostrophe = rng.choice(["'", "'", "’", ""])
                words.append(article + apostrophe + rng.choice(base))
        elif kind == "possessive":
            base = list(words) or ["cat"]
            for _ in range(600):
                words.append(rng.choice(base) + rng.choice(["'s", "’s", "＇s", "'S", "s'", "'"]))
        elif kind == "dutch-dict":
            words += ["fiets", "bromfiets", "ei", "kind", "Fiets", "KIND", "eieren", "kinderen"] * 20
    return [w for w in words if w]


def case(word, rng):
    roll = rng.random()
    if roll < 0.15:
        return word.upper()
    if roll < 0.35:
        return word[:1].upper() + word[1:]
    return word


def escape(text):
    out = []
    for ch in text:
        code = ord(ch)
        if ch == "\\":
            out.append("\\\\")
        elif ch == "\t":
            out.append("\\t")
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif code > 0xFFFF:
            code -= 0x10000
            out.append("\\u%04x\\u%04x" % (0xD800 + (code >> 10), 0xDC00 + (code & 0x3FF)))
        elif code < 0x20 or 0xD800 <= code < 0xE000:
            out.append("\\u%04x" % code)
        else:
            out.append(ch)
    return "".join(out)


def sentence(words, rng):
    count = rng.choice([0, 1, 1, 2, 3, 5, 8, 13, 21, 40])
    parts = []
    for _ in range(count):
        roll = rng.random()
        if roll < 0.04:
            parts.append(str(rng.randint(0, 10 ** rng.randint(1, 9))))
        elif roll < 0.06:
            parts.append(rng.choice(words) * rng.randint(20, 60))
        elif roll < 0.08:
            parts.append(rng.choice(["\U0001d400\U0001d41a", "\U00010400x", "á", "‌", " ", "e-mail", "U.S.A.", "O'Neil's", "x‍y"]))
        else:
            parts.append(case(rng.choice(words), rng))
        parts.append(rng.choice(SEPARATORS))
    return "".join(parts).strip(" ")


def simple(words, rng):
    letters_only = [w for w in words if w.isalpha() and w.isascii()] or [w for w in words if w.isalpha()]
    return " ".join(case(rng.choice(letters_only), rng) for _ in range(rng.randint(1, 12)))


def write(path, lines):
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        for line in lines:
            handle.write(line + "\n")


def main():
    src, work = sys.argv[1], sys.argv[2]
    os.makedirs(os.path.join(work, "in/analyzers"), exist_ok=True)
    os.makedirs(os.path.join(work, "out/analyzers"), exist_ok=True)
    jobs = []
    for index, (short, sources) in enumerate(sorted(CLASSES.items())):
        rng = random.Random(4721 + index)
        words = pool(src, sources, rng)
        name = short.split(".")[1]
        clazz = "org.apache.lucene.analysis." + short
        main_inputs = [""] + [escape(sentence(words, rng)) for _ in range(100)]
        write(os.path.join(work, "in/analyzers", name + ".txt"), main_inputs)
        write(os.path.join(work, "in/analyzers", name + "-few.txt"), main_inputs[:25])
        jobs.append(("out/analyzers/%s.tsv" % name, clazz, "", "in/analyzers/%s.txt" % name))
        jobs.append(("out/analyzers/%s-current.tsv" % name, clazz, "version=LUCENE_CURRENT", "in/analyzers/%s-few.txt" % name))
        jobs.append(("out/analyzers/%s-stopwords.tsv" % name, clazz, "stopwords=analyzers-stopwords.txt", "in/analyzers/%s-few.txt" % name))
        old_inputs = [escape(simple(words, rng)) for _ in range(20)]
        write(os.path.join(work, "in/analyzers", name + "-simple.txt"), old_inputs)
        for version in VERSIONS_OLD:
            jobs.append(("out/analyzers/%s-%s.tsv" % (name, version), clazz, "version=" + version, "in/analyzers/%s-simple.txt" % name))
    write(os.path.join(work, "in/analyzers", "misc.txt"), ["Hello World", ""])
    for clazz in ["cn.ChineseAnalyzer", "snowball.SnowballAnalyzer", "core.NoSuchAnalyzer"]:
        jobs.append(("out/analyzers/%s.tsv" % clazz.split(".")[1], "org.apache.lucene.analysis." + clazz, "", "in/analyzers/misc.txt"))
    jobs.append(("out/analyzers/GermanAnalyzer-malformed-stopwords.tsv", "org.apache.lucene.analysis.de.GermanAnalyzer", "stopwords=analyzers-stopwords-malformed.txt", "in/analyzers/GermanAnalyzer.txt"))
    write(os.path.join(work, "jobs-analyzers.tsv"), ["\t".join([out, "analyzer", clazz, params, inp]) for out, clazz, params, inp in jobs])


if __name__ == "__main__":
    main()
