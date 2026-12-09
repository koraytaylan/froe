"""Families for the `class` form: NodeStateAnalyzerFactory.createAnalyzerViaReflection and the
analyzer classes it loads."""
from make_cases import CORPUS, Case, fuzz_inputs

PREFIX = "org.apache.lucene.analysis."
OAK = "org.apache.jackrabbit.oak.plugins.index.lucene."

WITH_VERSION = [
    OAK + "OakAnalyzer", PREFIX + "ar.ArabicAnalyzer", PREFIX + "bg.BulgarianAnalyzer", PREFIX + "br.BrazilianAnalyzer",
    PREFIX + "ca.CatalanAnalyzer", PREFIX + "cjk.CJKAnalyzer", PREFIX + "ckb.SoraniAnalyzer", PREFIX + "core.SimpleAnalyzer",
    PREFIX + "core.StopAnalyzer", PREFIX + "core.WhitespaceAnalyzer", PREFIX + "cz.CzechAnalyzer", PREFIX + "da.DanishAnalyzer",
    PREFIX + "de.GermanAnalyzer", PREFIX + "el.GreekAnalyzer", PREFIX + "en.EnglishAnalyzer", PREFIX + "es.SpanishAnalyzer",
    PREFIX + "eu.BasqueAnalyzer", PREFIX + "fa.PersianAnalyzer", PREFIX + "fi.FinnishAnalyzer", PREFIX + "fr.FrenchAnalyzer",
    PREFIX + "ga.IrishAnalyzer", PREFIX + "gl.GalicianAnalyzer", PREFIX + "hi.HindiAnalyzer", PREFIX + "hu.HungarianAnalyzer",
    PREFIX + "hy.ArmenianAnalyzer", PREFIX + "id.IndonesianAnalyzer", PREFIX + "it.ItalianAnalyzer", PREFIX + "lv.LatvianAnalyzer",
    PREFIX + "nl.DutchAnalyzer", PREFIX + "no.NorwegianAnalyzer", PREFIX + "pt.PortugueseAnalyzer", PREFIX + "ro.RomanianAnalyzer",
    PREFIX + "ru.RussianAnalyzer", PREFIX + "shingle.ShingleAnalyzerWrapper", PREFIX + "standard.ClassicAnalyzer",
    PREFIX + "standard.StandardAnalyzer", PREFIX + "standard.UAX29URLEmailAnalyzer", PREFIX + "sv.SwedishAnalyzer",
    PREFIX + "th.ThaiAnalyzer", PREFIX + "tr.TurkishAnalyzer",
]
WITHOUT_VERSION = [
    OAK + "util.SuggestHelper$1", OAK + "util.TokenizerChain", OAK + "util.fv.LSHAnalyzer", PREFIX + "Analyzer",
    PREFIX + "AnalyzerWrapper", PREFIX + "util.StopwordAnalyzerBase", PREFIX + "cn.ChineseAnalyzer", PREFIX + "core.KeywordAnalyzer",
    PREFIX + "miscellaneous.LimitTokenCountAnalyzer", PREFIX + "miscellaneous.PatternAnalyzer",
    PREFIX + "miscellaneous.PerFieldAnalyzerWrapper", PREFIX + "query.QueryAutoStopWordAnalyzer",
    PREFIX + "snowball.SnowballAnalyzer", PREFIX + "synonym.FSTSynonymFilterFactory$1", "org.apache.lucene.collation.CollationKeyAnalyzer",
    "org.apache.lucene.search.suggest.analyzing.AnalyzingInfixSuggester$1",
    "org.apache.lucene.search.suggest.analyzing.FreeTextSuggester$1",
]
CORE = {PREFIX + "core.SimpleAnalyzer", PREFIX + "core.StopAnalyzer", PREFIX + "core.WhitespaceAnalyzer"}
VERSIONS = ["3.0", "3.1", "3.5", "3.6", "4.0", "4.3", "4.7"]
STOPWORDS = "the\n quick \n\n# not a comment\nFox\nstraße\nété\n"

TEXTS = {
    "ar": "الكتاب في المكتبة والأولاد يلعبون من على",
    "bg": "Книгите са на масата и децата четат",
    "br": "Os meninos estão brincando com as bolas na praça",
    "ca": "L'home d'aquell poble i l'escola dels nens s'han tancat",
    "cjk": "中文分词 日本語のテキスト 한국어 문장 ＡＢＣ ｶﾞﾎﾟ and the",
    "ckb": "ئەم كتێبانە لە سلێمانی چاپکراون",
    "cz": "Děti si hrají na zahradě a knihy jsou na stole",
    "da": "Børnene leger i haven og bøgerne ligger på bordet",
    "de": "Die Kinder spielen im Gärten und die Bücher liegen auf dem Tisch daß häuser Straße",
    "el": "Τα παιδιά παίζουν στον ΚΉΠΟ και οδυσσεύς",
    "en": "The children's books are running on the tables at John’s houses",
    "es": "Los niños están jugando en los jardines con las pelotas",
    "eu": "Haurrak lorategian jolasten ari dira eta liburuak mahai gainean daude",
    "fa": "کتاب‌ها روی میز هستند و بچه‌ها بازی می‌کنند ي ك",
    "fi": "Lapset leikkivät puutarhassa ja kirjat ovat pöydällä",
    "fr": "L'enfant d'aujourd'hui jusqu'à l'école les chevaux mangérent qu'il",
    "ga": "n-athair nAthair t-sláinte tUisce h-áit d'fhág m'athair b'fhéidir na hUiscí",
    "gl": "Os nenos están xogando nos xardins coas pelotas",
    "hi": "बच्चे बगीचे में खेल रहे हैं और किताबें मेज़ पर हैं",
    "hu": "A gyerekek a kertben játszanak és a könyvek az asztalon vannak",
    "hy": "Երեխաները խաղում են այգում",
    "id": "Anak-anak bermain di taman dan buku-buku ada di atas meja kebersihan",
    "it": "L'uomo dell'anno e gl'italiani nell'autunno all'aperto c'era un'altra",
    "lv": "Bērni spēlējas dārzā un grāmatas ir uz galda",
    "nl": "De kinderen spelen in de tuinen met fietsen en eieren bromfiets kind",
    "no": "Barna leker i hagen og bøkene ligger på bordet",
    "pt": "As crianças estão brincando nos jardins com as bolas",
    "ro": "Copiii se joacă în grădină și cărțile sunt pe masă",
    "ru": "Дети играют в саду и книги лежат на столе была 123",
    "sv": "Barnen leker i trädgården och böckerna ligger på bordet",
    "th": "การที่ได้ต้องแสดงว่างานดี and the",
    "tr": "Çocuklar bahçede oynuyorlar ve KİTAPLAR masanın üstünde ISPARTA",
}
LANGUAGE_OF = {
    "ar.": "ar", "bg.": "bg", "br.": "br", "ca.": "ca", "cjk.": "cjk", "ckb.": "ckb", "cz.": "cz", "da.": "da", "de.": "de",
    "el.": "el", "en.": "en", "es.": "es", "eu.": "eu", "fa.": "fa", "fi.": "fi", "fr.": "fr", "ga.": "ga", "gl.": "gl",
    "hi.": "hi", "hu.": "hu", "hy.": "hy", "id.": "id", "it.": "it", "lv.": "lv", "nl.": "nl", "no.": "no", "pt.": "pt",
    "ro.": "ro", "ru.": "ru", "sv.": "sv", "th.": "th", "tr.": "tr",
}
SHORT_CORPUS = [text for text in CORPUS if len(text) < 200]


def class_case(ident, name, version=None, stopwords=None, inputs=("x",)):
    case = Case(ident).prop(".", "class", name)
    if version is not None:
        case.prop(".", "luceneMatchVersion", version)
    if stopwords is not None:
        case.data("stopwords", stopwords)
    return case.inputs(list(inputs))


def inputs_for(name, seed):
    language = next((code for key, code in LANGUAGE_OF.items() if (PREFIX + key) in name), "en")
    return [TEXTS[language], TEXTS["en"], TEXTS["de"]] + SHORT_CORPUS[:14] + fuzz_inputs(seed, 6, 40)


def family_analyzers_core():
    cases = []
    for name in WITHOUT_VERSION:
        short = name.rsplit(".", 1)[-1]
        cases.append(class_case("no-constructor-" + short, name))
        cases.append(class_case("no-constructor-stopwords-" + short, name, stopwords="a\n"))
    cases.append(Case("class-not-string").prop(".", "class", PREFIX + "core.SimpleAnalyzer", "Name").inputs(["x"]))
    cases.append(class_case("class-empty", ""))
    cases.append(class_case("class-no-package", "SimpleAnalyzer"))
    cases.append(class_case("class-other-package", "org.example.NoSuchAnalyzer"))
    cases.append(class_case("class-not-analyzer", "java.lang.String"))
    cases.append(class_case("class-lucene-missing", PREFIX + "core.NoSuchAnalyzer"))
    cases.append(class_case("class-wrong-case", PREFIX + "core.simpleanalyzer"))
    stop = PREFIX + "core.StopAnalyzer"
    simple = PREFIX + "core.SimpleAnalyzer"
    cases.append(Case("stopwords-no-content").prop(".", "class", stop).node("stopwords").inputs(["the fox"]))
    cases.append(Case("stopwords-no-data").prop(".", "class", stop).node("stopwords/jcr:content").inputs(["the fox"]))
    cases.append(Case("stopwords-string-data").prop(".", "class", stop).prop("stopwords/jcr:content", "jcr:data", "fox\nthe").inputs(["the fox a"]))
    cases.append(Case("stopwords-ignored-non-stop-base").prop(".", "class", simple).node("stopwords").inputs(["the fox"]))
    cases.append(Case("version-not-string").prop(".", "class", simple).prop(".", "luceneMatchVersion", "47", "Long").inputs(["x"]))
    cases.append(class_case("version-bad", simple, version="5.0"))
    cases.append(Case("version-before-stopwords").prop(".", "class", stop).prop(".", "luceneMatchVersion", "nope").node("stopwords").inputs(["x"]))
    cases.append(Case("class-before-version").prop(".", "class", "").prop(".", "luceneMatchVersion", "nope").inputs(["x"]))
    inputs = SHORT_CORPUS + fuzz_inputs(6601, 20) + ["The quick THE fox", "the", "Straße straße ÉTÉ été"]
    for name in sorted(CORE):
        short = name.rsplit(".", 1)[-1]
        for version in VERSIONS + [None, "LUCENE_CURRENT"]:
            cases.append(class_case("%s-%s" % (short, version), name, version=version, inputs=inputs))
    for version in ("3.0", "4.7"):
        for ident, payload in (("plain", STOPWORDS), ("malformed", b"the\n\xc3\x28\nfox\xff\n\xe2\x82"),
                               ("crlf-bom", "﻿the\r\nfox\r\n\r\n"), ("empty", "")):
            cases.append(class_case("stop-stopwords-%s-%s" % (ident, version), stop, version, payload, inputs))
    return cases


def family_analyzers_language():
    cases = []
    for index, name in enumerate(WITH_VERSION):
        if name in CORE:
            continue
        short = name.rsplit(".", 1)[-1]
        inputs = inputs_for(name, 6700 + index)
        for version in VERSIONS + [None]:
            cases.append(class_case("%s-%s" % (short, version), name, version=version, inputs=inputs))
        for version in ("3.0", "4.7"):
            cases.append(class_case("%s-stopwords-%s" % (short, version), name, version, STOPWORDS, inputs))
    return cases


FAMILIES = {"analyzers-core": family_analyzers_core, "analyzers-language": family_analyzers_language}
