"""Families for CollationKeyFilterFactory: the factory's checks, custom rules
(valid and invalid, including the JDK's rule-parsing quirks), and every
locale bundle across strengths and decompositions."""
from make_cases import CORPUS, Case, analyzer, fuzz_inputs

# Inputs for custom rules: short words over the characters the rules order.
CUSTOM_INPUTS = [
    "a b c",
    "abc cba bca",
    "ch c h cha chb hc",
    "ae æ Æ aE AE",
    "é é É É è́ é̀",
    "A a ᾂ ᾲ ᾳ̈́ ᾂ",
    "\U0001D400 \U0001D401 b\U0001D400 \U00020000",
    "unmapped ☃ \u0000 ü x\u0000y",
    "เก กเ ເກ เ",
    "- -a a- ' '' @",
    "≠ = ; ; ` `",
    "",
    "lone\ud800 \udc00x",
]

ALPHABET = " < ".join("abcdefghijklmnopqrstuvwxyz")

VALID_RULES = [
    ("alphabet", "< " + ALPHABET),
    ("cased", "< a, A < b, B < c, C < d ; é , É < e , E"),
    ("contraction", "< a < b < c < ch < d < h"),
    ("contraction-long", "< a < b < c < cha < chb < ch < h"),
    ("expansion", "< a < e < æ / e < z"),
    ("reset-excess", "< a < e < z & ae ; æ , Æ"),
    ("reset-middle", "< a < b < c & a < x & b < y"),
    ("readd", "< a < b < c < a"),
    ("identical", "< a = b < c = '́'"),
    ("ignorables-first", "; '́' ; '̀' , '̂' < a < b"),
    ("french", "< a ; à < e ; é ; è < z @"),
    ("french-alone", "< a ; b@ < c"),
    ("thai-swap", "< ก < ข < เ < แ < ກ < ເ < a!"),
    ("quoting", "< '-' < ' ' < '''' < a < '@' < b"),
    ("quote-extension", "< a < b < x / '-' < y / a'b'"),
    ("decomposable", "< a < é < ≠ < ; < ` < z"),
    ("reorder-insert", "< a < ᾲ < b"),
    ("reorder-merge", "< a < ᾳ̈́ < b"),
    ("hangul", "< a < 가 < 가 < b"),
    ("supplementary", "< a < \U0001D400 < b < \U0001D401 / a"),
    ("supplementary-even", "< a < \U0001D400bc"),
    ("supplementary-plane14", "< a < \U00020041 < b"),
    ("whitespace", "\t<\na\r<\fb   < c"),
    ("contraction-expansion", "< a < b < ch / b < h"),
    ("tertiary-before-primary", ", x , y ; z < a < b"),
    ("many-orders", "< " + " < ".join(chr(0x4e00 + i) for i in range(300))),
    ("unquoted-at", "< a < @b < c"),
    ("compat-decomp", "< a < ﬁ < Ω < z"),
]

INVALID_RULES = [
    ("empty", ""),
    ("only-spaces", "   "),
    ("missing-strength", "a < b"),
    ("missing-chars", "< a <"),
    ("missing-chars-middle", "< a < < b"),
    ("unquoted-punctuation", "< a < b < :"),
    ("unquoted-dash", "< a - b"),
    ("trailing-quote", "< a < b'"),
    ("unequal-to-itself", "< a , a"),
    ("reset-first", "& a < b"),
    ("reset-missing", "< a & x < b"),
    ("supplementary-odd", "< a < \U0001D400b"),
    ("supplementary-odd-long", "< x < \U0001D400abc"),
    ("bom", "﻿< a < b"),
    ("slash-only", "< a / "),
]


def overflow_rules():
    """Rules that run canonicalDecomposeWithSingleQuotation out of its buffer."""
    rules = []
    for count, tail in ((21, 10), (30, 20), (8, 9), (40, 3), (33, 10), (38, 12), (36, 10)):
        rules.append(("overflow-%d-%d" % (count, tail), "< a < " + "ᾂ" * count + "b" * tail))
        rules.append(("overflow-then-decompose-%d-%d" % (count, tail), "< a < " + "ᾂ" * count + "b" * tail + "é"))
    return rules


def collation(ident, props, files=None, inputs=CUSTOM_INPUTS, tokenizer="whitespace"):
    return analyzer(ident, tokenizer, filters=[("CollationKey", props, files or {})], inputs=inputs)


def family_collation():
    cases = []
    fuzz = fuzz_inputs(9101, 8, 30)
    checks = [
        ("no-params", {}),
        ("custom-and-language", {"custom": "r.txt", "language": "en"}),
        ("custom-and-country", {"custom": "r.txt", "country": "US"}),
        ("custom-and-variant", {"custom": "r.txt", "variant": "x"}),
        ("unknown-param", {"language": "en", "foo": "1"}),
        ("variant-without-country", {"language": "en", "variant": "x"}),
        ("invalid-strength", {"language": "en", "strength": "quaternary"}),
        ("invalid-decomposition", {"language": "en", "decomposition": "nfd"}),
        ("invalid-both", {"language": "en", "strength": "x", "decomposition": "y"}),
        ("strength-upper", {"language": "en", "strength": "PRIMARY"}),
        ("strength-long-s", {"language": "en", "strength": "ſecondary"}),
        ("strength-dotted-i", {"language": "en", "strength": "tertİary"}),
        ("strength-identical-mixed", {"language": "en", "strength": "Identical", "decomposition": "Full"}),
        ("decomposition-no", {"language": "en", "decomposition": "No"}),
        ("decomposition-canonical", {"language": "en", "decomposition": "CANONICAL"}),
        ("language-empty", {"language": ""}),
        ("language-empty-country", {"language": "", "country": "DK"}),
        ("country-empty-variant", {"language": "da", "country": "", "variant": "x"}),
        ("language-upper", {"language": "DA", "country": "dk"}),
        ("language-old-hebrew", {"language": "iw"}),
        ("language-nynorsk", {"language": "nn", "country": "NO"}),
        ("language-zh-macau", {"language": "zh", "country": "MO"}),
        ("language-unknown", {"language": "xx", "country": "YY", "variant": "ZZ"}),
    ]
    for ident, props in checks:
        cases.append(collation(ident, props, inputs=CUSTOM_INPUTS[:6]))
    files = [
        ("custom-missing-file", {"custom": "nope.txt"}, {}),
        ("custom-classpath-file", {"custom": "org/apache/lucene/analysis/snowball/english_stop.txt"}, {}),
        ("custom-malformed-utf8", {"custom": "r.txt"}, {"r.txt": b"< a < \xc3\x28"}),
        ("custom-truncated-utf8", {"custom": "r.txt"}, {"r.txt": b"< a < b\xe2\x82"}),
    ]
    for ident, props, data in files:
        cases.append(collation(ident, props, data, inputs=CUSTOM_INPUTS[:3]))
    for ident, rules in INVALID_RULES:
        cases.append(collation("invalid-" + ident, {"custom": "r.txt"}, {"r.txt": rules}, inputs=CUSTOM_INPUTS[:2]))
    for ident, rules in VALID_RULES + overflow_rules():
        cases.append(collation("custom-" + ident, {"custom": "r.txt"}, {"r.txt": rules}, inputs=CUSTOM_INPUTS + fuzz))
    for strength in ("primary", "secondary", "tertiary", "identical"):
        for decomposition in ("no", "canonical", "full"):
            props = {"custom": "r.txt", "strength": strength, "decomposition": decomposition}
            for ident, rules in (VALID_RULES[1], VALID_RULES[10], VALID_RULES[12]):
                case_ident = "custom-%s-%s-%s" % (ident, strength, decomposition)
                cases.append(collation(case_ident, props, {"r.txt": rules}, inputs=CUSTOM_INPUTS + fuzz))
    cases.append(collation("custom-keyword", {"custom": "r.txt"}, {"r.txt": VALID_RULES[1][1]},
                           inputs=CUSTOM_INPUTS + fuzz, tokenizer="keyword"))
    return cases


# (language, country, variant) per bundle, plus root-mapped and fallback locales.
LOCALES = [
    ("ar", "", ""), ("be", "", ""), ("bg", "", ""), ("ca", "", ""), ("cs", "", ""), ("da", "", ""),
    ("el", "", ""), ("es", "", ""), ("et", "", ""), ("fi", "", ""), ("fr", "", ""), ("he", "", ""),
    ("hi", "", ""), ("hr", "", ""), ("hu", "", ""), ("is", "", ""), ("ja", "", ""), ("ko", "", ""),
    ("lt", "", ""), ("lv", "", ""), ("mk", "", ""), ("no", "", ""), ("pl", "", ""), ("ro", "", ""),
    ("ru", "", ""), ("sk", "", ""), ("sl", "", ""), ("sq", "", ""), ("sr", "", ""), ("sv", "", ""),
    ("th", "", ""), ("tr", "", ""), ("uk", "", ""), ("vi", "", ""), ("zh", "", ""), ("zh", "HK", ""),
    ("zh", "TW", ""), ("en", "", ""), ("de", "DE", ""), ("en", "US", "POSIX"), ("ja", "JP", "JP"),
    ("th", "TH", "TH"), ("no", "NO", "NY"), ("sr", "RS", "Latn"), ("fr", "CA", ""), ("xx", "", ""),
]

SAMPLES = [
    "æøå ÆØÅ aa äö ü y z þ ð á é í",
    "č ć š ž đ dž lj nj ł ń ś ź ż ą ę ő ű",
    "ch cz dz ll rr ñ ç cs gy ny sz ty zs ı İ ğ ş",
    "ā ē ī ū ķ ļ ņ ģ ė į ų ū",
    "côté coté côte cote â ă î ș ț š ť ľ ň",
    "ж ё е й и ї і ґ є ў ѓ ќ љ њ ѕ џ",
    "ά α έ ε ϊ ΐ ι ς σ",
    "เก กเ แขง ไม้ ເກ ກເ",
    "あ ア ぁ ァ ー ゙ が ガ 一 丁 七",
    "ᄀ 가 각 ᅡ ᆨ 힣 ㄱ",
    "张 張 王 汉 漢 啊 阿 中 國 国",
    "ا آ ب پ س ش א ב ת क क़ क़",
    "việt nam ư ơ đ ạ ả",
]

# Some inputs are long enough to be slow without adding coverage.
LOCALE_INPUTS = [text for text in CORPUS if len(text) < 400] + SAMPLES


def family_collation_locales():
    cases = []
    fuzz = fuzz_inputs(9202, 6, 30)
    for language, country, variant in LOCALES:
        props = {"language": language}
        if country or variant:
            props["country"] = country
        if variant:
            props["variant"] = variant
        ident = "locale-" + "-".join(part for part in (language, country, variant) if part)
        cases.append(collation(ident, props, inputs=LOCALE_INPUTS + fuzz))
    grid_inputs = SAMPLES + CORPUS[9:30] + fuzz_inputs(9303, 10, 30)
    for language, country in (("en", ""), ("fr", ""), ("th", ""), ("da", ""), ("ja", ""), ("zh", "TW"), ("vi", ""), ("el", "")):
        for strength in ("primary", "secondary", "tertiary", "identical"):
            for decomposition in ("no", "canonical", "full"):
                props = {"language": language, "strength": strength, "decomposition": decomposition}
                if country:
                    props["country"] = country
                ident = "grid-%s%s-%s-%s" % (language, "-" + country if country else "", strength, decomposition)
                cases.append(collation(ident, props, inputs=grid_inputs, tokenizer="keyword"))
    cases.append(collation("locale-en-large", {"language": "en"}, inputs=CORPUS, tokenizer="whitespace"))
    return cases


FAMILIES = {
    "collation": family_collation,
    "collation-locales": family_collation_locales,
}
