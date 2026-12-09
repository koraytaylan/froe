"""Families for the language case filters, elision, possessives and the folding filters."""
from make_cases import CORPUS, VERSIONS, analyzer, fuzz_inputs

GREEK = [
    "Άθήνα ΑΘΗΝΑ ΟΔΥΣΣΕΥΣ οδυσσεύς",
    "ΈΉΊΌΎΏ ΪΫάέήίΰϊϋόύώΐ ΢ ςσΣ",
    "ἀἈᾼῳ \U0001D6A8\U0001D6C2 ϴϐ",
]
IRISH = ["nAthair tUisce nÓg tÉan na hÉireann n-athair NAthair nathair tAcht t- nA NÓ nÁ Árd", "nA", "n", "tÍ"]
TURKISH = [
    "ISPARTA İstanbul İ İ́ Í̇ KIRMIZI ıİiI i̇ Ì̇x ̇ I\U0001D167̇",
    "IIII İİ İI ÇŞĞÖÜ",
]
POSSESSIVE = ["John's JOHN'S john’s mary＇s it's s 's ' x's’ dogs' cat'S o’S", "'s", "’s"]
ELISION = ["l'avion L'Avion qu'il jusqu’ici d'abord aujourd'hui o'clock lorsqu'on ' 'x x' l''a c’est"]
SCANDINAVIAN = ["räksmörgås RÄKSMÖRGÅS raeksmoergaas Blåbærsyltetøy blaabaersyltetoey aaAA oeoO aeAE ao Oo eo",
                "aaa ooo AaAaA æøåÆØÅ a", "Aeå"]
FOLDING = ["Ærøskøbing Œuvre ŀ ǆ ﬁ ﬃ ⒜ ⑴ ⓐ ① ½ ¼ “quoted” «guillemets» ‹x› — – ‐ … ™ © ®",
           "Ａｂｃ０！～ ＼＂ ①⓪ ก 中 \U0001D400 \ud800",
           "café naïve façade résumé coöperate Straße ĳssel ǅ Ǆ ꜳ ꝏ ʣ",
           "plain ascii only", "ŉ ſ ẞ ß ð þ Ð Þ ħ ı ĸ ł ŋ"]
CAPITAL = ["hello world", "HELLO WORLD", "mcdonald's mcKinley", "the.quick.brown", "a  b", "x. y", ". lead",
           "ﬁne fiNe", "ǆx Ǆy", "one two three four five", "i", "", "ǳ", "mCk mck"]


def family_case_folding():
    cases = []
    base = CORPUS + fuzz_inputs(5501, 25)
    for version in VERSIONS:
        cases.append(analyzer("greek-%s" % version, "whitespace", filters=[("GreekLowerCase", {"luceneMatchVersion": version}, {})], inputs=base + GREEK))
        cases.append(analyzer("possessive-%s" % version, "whitespace", filters=[("EnglishPossessive", {"luceneMatchVersion": version}, {})], inputs=base + POSSESSIVE))
    cases.append(analyzer("greek-keyword", "keyword", filters=[("GreekLowerCase", {}, {})], inputs=GREEK + CORPUS[:20]))
    cases.append(analyzer("irish", "whitespace", filters=[("IrishLowerCase", {}, {})], inputs=base + IRISH))
    cases.append(analyzer("irish-keyword", "keyword", filters=[("IrishLowerCase", {}, {})], inputs=IRISH + CORPUS[:20]))
    cases.append(analyzer("turkish", "whitespace", filters=[("TurkishLowerCase", {}, {})], inputs=base + TURKISH))
    cases.append(analyzer("turkish-keyword", "keyword", filters=[("TurkishLowerCase", {}, {})], inputs=TURKISH + CORPUS[:20]))
    cases.append(analyzer("turkish-unknown", "keyword", filters=[("TurkishLowerCase", {"x": "1"}, {})], inputs=["x"]))
    elision = [
        ("elision-default", {}, {}),
        ("elision-file", {"articles": "a.txt"}, {"a.txt": "l\nD\nqu\n"}),
        ("elision-file-ignorecase", {"articles": "a.txt", "ignoreCase": "true"}, {"a.txt": "l\nD\nqu\n"}),
        ("elision-empty-articles", {"articles": ""}, {}),
        ("elision-missing", {"articles": "nope.txt"}, {}),
        ("elision-french-classpath", {"articles": "org/apache/lucene/analysis/snowball/french_stop.txt"}, {}),
    ]
    for ident, props, files in elision:
        case = analyzer(ident, "whitespace", filters=[("Elision", props, files)], inputs=base + ELISION)
        cases.append(case)
    cases.append(analyzer("elision-empty-no-apostrophe", "whitespace", filters=[("Elision", {"articles": ","}, {})], inputs=["plain words", "x"]))
    for ident, props in (("scandinavian", {}), ("scandinavian-unknown", {"x": "y"})):
        cases.append(analyzer(ident, "whitespace", filters=[("ScandinavianFolding", props, {})], inputs=base + SCANDINAVIAN))
    for ident, props in (("asciifolding", {}), ("asciifolding-preserve", {"preserveOriginal": "true"})):
        cases.append(analyzer(ident, "whitespace", filters=[("ASCIIFolding", props, {})], inputs=base + FOLDING))
        cases.append(analyzer(ident + "-keyword", "keyword", filters=[("ASCIIFolding", props, {})], inputs=base + FOLDING))
    capital = [
        ("capital-default", {}),
        ("capital-all-words", {"onlyFirstWord": "false"}),
        ("capital-keep", {"keep": "and the of", "onlyFirstWord": "false"}),
        ("capital-keep-ignorecase", {"keep": "AND,The", "keepIgnoreCase": "true", "onlyFirstWord": "false", "forceFirstLetter": "false"}),
        ("capital-keep-force", {"keep": "the hello", "forceFirstLetter": "true"}),
        ("capital-prefix", {"okPrefix": "mc,McK", "onlyFirstWord": "false"}),
        ("capital-min-length", {"minWordLength": "4", "onlyFirstWord": "false"}),
        ("capital-max-words", {"maxWordCount": "2", "onlyFirstWord": "false"}),
        ("capital-max-token", {"maxTokenLength": "6"}),
        ("capital-version-30", {"keep": "AND", "keepIgnoreCase": "true", "luceneMatchVersion": "3.0", "onlyFirstWord": "false"}),
        ("capital-empty-keep", {"keep": "  ,  "}),
        ("capital-bad-int", {"minWordLength": "x"}),
    ]
    for ident, props in capital:
        cases.append(analyzer(ident, "keyword", filters=[("Capitalization", props, {})], inputs=base + CAPITAL))
    cases.append(analyzer("capital-whitespace", "whitespace", filters=[("Capitalization", {"onlyFirstWord": "false"}, {})], inputs=base + CAPITAL))
    return cases


FAMILIES = {"case-folding": family_case_folding}
