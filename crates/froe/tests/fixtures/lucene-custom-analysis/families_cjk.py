"""Families for the CJK tokenizers and filters, the mapping and Persian char
filters, the payload filters, the position filter and the reverse filter."""
from make_cases import CORPUS, VERSIONS, Case, analyzer, fuzz_inputs
import random

CJK_INPUTS = [
    "\u4e2d\u6587",
    "\u4e2d\u6587\u5206\u8bcd",
    "\u4e2d",
    "\u4e2d \u6587",
    "\u4e2dA\u6587",
    "abc\u4e2d\u6587def",
    "\u6f22\u5b57\u304b\u306a\u30ab\u30ca\ud55c\uad6d\uc5b4",
    "\u3072\u3089\u304c\u306a \u30ab\u30bf\u30ab\u30ca \uff76\uff80\uff76\uff85",
    "\uff8a\uff9d\uff76\uff78\uff76\uff9e\uff8e\uff9f\uff8a\uff9f\uff73\uff9e\uff9e\uff9f",
    "\u30a6\uff9e\u30ab\uff9e\u30cf\uff9f\u30d2\uff9f\u30a2\uff9e\uff9e",
    "\uff21\uff22\uff23\uff41\uff42\uff10\uff11\uff3f\uff0b\uff03 \uff01\uff1f\uff5e",
    "\uff65\uff66\uff67\uff9d\uff9e\uff9f\uff60\uff61",
    "\U00020000\U00020001\U0002A6D6 \u4e00\U00020000\u4e01",
    "C++ c# foo_bar \uff23\uff0b\uff0b 123\u4e00\u4e8c\u4e09",
    "\u4e00\u4e8c\u4e09\u56db\u4e94\u516d\u4e03\u516b\u4e5d\u5341" * 10,
    "\uac00\ub098\ub2e4\ub77c\ub9c8 \u1100\u1161 \u3131\u314f",
    "the and of \u4e2d The AND x y zz",
    "\u00c0\u00e9 \u0410\u0411 \u05d0\u05d1 \u0627\u0628 \u0e01\u0e02",
    "a\u4e2db\u6587c",
    "\u4e2d" * 300,
    ("\u4e2d\u6587abc" * 200) + "\u4e2d",
    "x" * 254 + "\u4e2d" + "y" * 300,
    "\u3000\u4e2d\u3000\u6587\u3000",
    "\u4e2d\ud800\u6587\udc00\u4e2d",
]

MAPPING_BASIC = "\n".join([
    '# comment',
    '"a" => "A"',
    '"ab" => "X"',
    '"abc" => ""',
    '"\u00e9" => "e"',
    '"\u00df" => "ss"',
    '"\\u4e2d" => "zhong"',
    '"ph" => "f"',
    '"oo" => "o"',
    '"\\t" => " "',
    '"\\"q\\"" => "Q"',
    '"x" => "\\u0041\\u0042\\u0043\\u0044"',
    '"\U0001F600" => "smile"',
    '"  " => " "',
    '',
])

MAPPING_DELETE = '"a" => ""\n"e" => ""\n"the" => ""\n" " => ""\n'
MAPPING_EXPAND = '"a" => "aaaa"\n"b" => "bb"\n"\u00e6" => "ae"\n"\uff21" => "A"\n'
MAPPING_OVERLAP = '"a" => "1"\n"aa" => "2"\n"aaa" => "3"\n"aaaa" => ""\n"ab" => "4"\n"abcd" => "5"\n"bcd" => "6"\n'
MAPPING_WEIRD = "\n".join([
    '"a"=>"b"',
    '  "c"   =>   "d"   ',
    '"e" => "f" trailing',
    'x "g" => "h"',
    '"i" => "j" => "k"',
    '"l" "m" => "n"',
    '"\\b\\f\\r\\n" => "\\\\"',
    '"\\z" => "\\y"',
    '"\\uFF21" => "\\u0061"',
    '"\\u+041" => "p"',
    '"\\u-001" => "q"',
    '',
])


def mapping_case(ident, files, mapping=None, tokenizer="keyword", inputs=None, extra_char_filters=(), filters=()):
    props = {"mapping": mapping if mapping is not None else ",".join(sorted(files))}
    return analyzer(ident, tokenizer, char_filters=list(extra_char_filters) + [("Mapping", props, files)],
                    filters=filters, inputs=inputs if inputs is not None else MAPPING_INPUTS)


MAPPING_INPUTS = CORPUS + [
    "abc ab a abcd aab aaaa aaaaa aaaaaaaaa abcabc",
    "phone foo book \u00e9t\u00e9 Stra\u00dfe \u4e2d\u6587",
    "x xx xxx \"q\" \t tab",
    "the cat ate the hat",
    "\ud83d\ude00\ud83d\ude00 \ud83d",
    "a" * 5000,
    "ab" * 3000,
    ("abc " * 1500),
    "e" * 4097 + " end",
] + fuzz_inputs(9101, 40, 80)


def family_cjk_tokenizers():
    cases = []
    inputs = CORPUS + CJK_INPUTS + fuzz_inputs(9001, 60)
    for name in ["CJK", "Chinese"]:
        cases.append(analyzer("%s-plain" % name.lower(), name.lower(), inputs=inputs))
        cases.append(analyzer("%s-param" % name.lower(), name.lower(), {"foo": "bar"}, inputs=["x"]))
        cases.append(analyzer("%s-mapping" % name.lower(), name.lower(),
                              char_filters=[("Mapping", {"mapping": "m.txt"}, {"m.txt": MAPPING_BASIC})], inputs=inputs))
        cases.append(analyzer("%s-lower" % name.lower(), name.lower(),
                              filters=[("LowerCase", {}, {})], inputs=CJK_INPUTS))
    return cases


def family_cjk_filters():
    cases = []
    inputs = CORPUS + CJK_INPUTS + fuzz_inputs(9002, 60)
    for tokenizer in ["whitespace", "cjk", "chinese", "letter"]:
        cases.append(analyzer("width-%s" % tokenizer, tokenizer, filters=[("CJKWidth", {}, {})], inputs=inputs))
        cases.append(analyzer("chinesefilter-%s" % tokenizer, tokenizer, filters=[("Chinese", {}, {})], inputs=inputs))
        for unigrams in ["false", "true"]:
            cases.append(analyzer("bigram-%s-%s" % (tokenizer, unigrams), tokenizer,
                                  filters=[("CJKBigram", {"outputUnigrams": unigrams}, {})], inputs=inputs))
    cases.append(analyzer("width-param", "whitespace", filters=[("CJKWidth", {"x": "y"}, {})], inputs=["x"]))
    cases.append(analyzer("chinesefilter-param", "whitespace", filters=[("Chinese", {"x": "y"}, {})], inputs=["x"]))
    cases.append(analyzer("bigram-param", "whitespace", filters=[("CJKBigram", {"han": "false", "x": "y"}, {})], inputs=["x"]))
    cases.append(analyzer("chinesefilter-keyword", "keyword", filters=[("Chinese", {}, {})],
                          inputs=["\u4e2d\u6587", "ab", "a", "the", "\u4e2d"]))
    cases.append(analyzer("chinesefilter-keyword-empty", "keyword", filters=[("Chinese", {}, {})],
                          inputs=["\u4e2d", "", "ab", "", "", "\u6587a", ""]))
    return cases


def family_cjk_bigram_standard():
    """Needs StandardTokenizer: its test is added once that tokenizer is ported."""
    cases = []
    inputs = CORPUS + CJK_INPUTS + fuzz_inputs(9003, 60)
    flags = ["han", "hiragana", "katakana", "hangul"]
    for mask in range(16):
        props = {flag: ("true" if mask & (1 << bit) else "false") for bit, flag in enumerate(flags)}
        for unigrams in ["false", "true"]:
            props_with = dict(props, outputUnigrams=unigrams)
            cases.append(analyzer("std-bigram-%d-%s" % (mask, unigrams), "standard",
                                  filters=[("CJKBigram", props_with, {})], inputs=inputs))
    cases.append(analyzer("std-width-bigram", "standard", filters=[("CJKWidth", {}, {}), ("LowerCase", {}, {}), ("CJKBigram", {}, {})], inputs=inputs))
    cases.append(analyzer("std-bigram-stop", "standard", filters=[("Stop", {}, {}), ("CJKBigram", {"outputUnigrams": "true"}, {})], inputs=inputs))
    cases.append(analyzer("std-bigram-typeaspayload", "standard", filters=[("CJKBigram", {}, {}), ("TypeAsPayload", {}, {})], inputs=CJK_INPUTS))
    return cases


PAYLOAD_INPUTS = [
    "a|1 b|2.5 c|x d| |e f|g|h plain",
    "n|-7 m|2147483647 o|2147483648 p|-2147483648 q|-2147483649 r|- s|+5 t|\u0661\u0662 u|\uff11",
    "f|1e10 g|NaN h|-Infinity i|0x1p3 j|1f k|.5 l|5. m| 7 n|1d o|abc",
    "id|\u00e9\u4e2d\ud83d\ude00 lone|\ud800x hi|\udc00",
    "x;1 y;2;3 z;",
] + CORPUS + fuzz_inputs(9004, 40)


def family_payload_filters():
    cases = []
    for encoder in ["float", "integer", "identity",
                    "org.apache.lucene.analysis.payloads.FloatEncoder",
                    "org.apache.lucene.analysis.payloads.IntegerEncoder",
                    "org.apache.lucene.analysis.payloads.IdentityEncoder"]:
        ident = "delimited-%s" % encoder.split(".")[-1].lower()
        inputs = [value for value in PAYLOAD_INPUTS if "\ud800" not in value and "\udc00" not in value and "\udbff" not in value] \
            if "loat" in encoder else PAYLOAD_INPUTS
        cases.append(analyzer(ident, "whitespace", filters=[("DelimitedPayload", {"encoder": encoder}, {})], inputs=inputs))
        cases.append(analyzer(ident + "-semicolon", "whitespace",
                              filters=[("DelimitedPayload", {"encoder": encoder, "delimiter": ";"}, {})], inputs=inputs))
    for encoder in ["Float", "FLOAT", "nosuch", "org.apache.lucene.analysis.payloads.PayloadEncoder",
                    "org.apache.lucene.analysis.payloads.AbstractEncoder",
                    "org.apache.lucene.analysis.payloads.PayloadHelper",
                    "org.apache.lucene.analysis.payloads.NoSuchEncoder",
                    "org.apache.lucene.analysis.payloads.TypeAsPayloadTokenFilter"]:
        cases.append(analyzer("delimited-class-%s" % encoder.split(".")[-1], "whitespace",
                              filters=[("DelimitedPayload", {"encoder": encoder}, {})], inputs=["a|1"]))
    cases.append(analyzer("delimited-no-encoder", "whitespace", filters=[("DelimitedPayload", {}, {})], inputs=["a|1"]))
    cases.append(analyzer("delimited-long-delimiter", "whitespace",
                          filters=[("DelimitedPayload", {"encoder": "float", "delimiter": "||"}, {})], inputs=["a|1"]))
    cases.append(analyzer("delimited-empty-delimiter", "whitespace",
                          filters=[("DelimitedPayload", {"encoder": "float", "delimiter": ""}, {})], inputs=["a|1"]))
    cases.append(analyzer("delimited-param", "whitespace",
                          filters=[("DelimitedPayload", {"encoder": "float", "x": "1"}, {})], inputs=["a|1"]))
    cases.append(analyzer("delimited-unicode-delimiter", "whitespace",
                          filters=[("DelimitedPayload", {"encoder": "identity", "delimiter": "\u4e2d"}, {})],
                          inputs=["a\u4e2db \u4e2d\u4e2d x"]))
    for payload, type_match in [("1", "word"), ("0.5", "double"), ("-3e4", "single"), ("NaN", "word"),
                                ("abc", "word"), ("", "word"), (" 2 ", "word"), ("1", "")]:
        cases.append(analyzer("numeric-%s-%s" % (payload.strip() or "empty", type_match or "none"), "cjk",
                              filters=[("NumericPayload", {"payload": payload, "typeMatch": type_match}, {})],
                              inputs=CJK_INPUTS + CORPUS[:12]))
    cases.append(analyzer("numeric-missing-type", "whitespace", filters=[("NumericPayload", {"payload": "1"}, {})], inputs=["a"]))
    cases.append(analyzer("numeric-missing-payload", "whitespace", filters=[("NumericPayload", {"typeMatch": "word"}, {})], inputs=["a"]))
    for tokenizer in ["whitespace", "cjk", "keyword"]:
        cases.append(analyzer("tokenoffset-%s" % tokenizer, tokenizer, filters=[("TokenOffsetPayload", {}, {})],
                              inputs=CORPUS + CJK_INPUTS))
        cases.append(analyzer("typeas-%s" % tokenizer, tokenizer, filters=[("TypeAsPayload", {}, {})],
                              inputs=CORPUS + CJK_INPUTS))
    cases.append(analyzer("tokenoffset-mapping", "whitespace", filters=[("TokenOffsetPayload", {}, {})],
                          char_filters=[("Mapping", {"mapping": "m.txt"}, {"m.txt": MAPPING_BASIC})], inputs=MAPPING_INPUTS[:50]))
    cases.append(analyzer("typeas-param", "whitespace", filters=[("TypeAsPayload", {"x": "y"}, {})], inputs=["a"]))
    cases.append(analyzer("tokenoffset-param", "whitespace", filters=[("TokenOffsetPayload", {"x": "y"}, {})], inputs=["a"]))
    return cases


def family_position_reverse():
    cases = []
    inputs = CORPUS + CJK_INPUTS + fuzz_inputs(9005, 60) + [
        "\ud800\udc00", "a\ud800\udc00", "\ud800\udc00b", "a\ud800\udc00b", "\ud800\udc00\ud801\udc01",
        "\ud800\udc00x\ud801\udc01", "\udc00\ud800", "ab\ud800", "\udc00ab", "\ud800\udc00\ud800", "\udc00\ud800\udc00",
        "a\ud800\udc00bc", "ab\ud800\udc00c", "\ud83d\ude00\ud83d\ude01\ud83d\ude02", "x\ud83d\ude00\ud83d\ude01",
    ]
    for version in VERSIONS + ["3.6", "4.3"]:
        cases.append(analyzer("reverse-%s" % version, "whitespace",
                              filters=[("ReverseString", {"luceneMatchVersion": version}, {})], inputs=inputs))
    cases.append(analyzer("reverse-keyword", "keyword", filters=[("ReverseString", {}, {})], inputs=inputs))
    cases.append(analyzer("reverse-param", "whitespace", filters=[("ReverseString", {"marker": "x"}, {})], inputs=["ab"]))
    for version in ["3.0", "3.6", "4.3", "LUCENE_43", "4.4", "4.7"]:
        for increment in ["0", "1", "5", "-1", "abc", None]:
            props = {"luceneMatchVersion": version}
            if increment is not None:
                props["positionIncrement"] = increment
            cases.append(analyzer("position-%s-%s" % (version, increment), "whitespace",
                                  filters=[("Stop", {"luceneMatchVersion": version}, {}), ("Position", props, {})],
                                  inputs=CORPUS + ["the a b the c", "", "the"]))
    cases.append(analyzer("position-param", "whitespace", filters=[("Position", {"luceneMatchVersion": "4.3", "x": "1"}, {})], inputs=["a"]))
    return cases


def family_mapping_filters():
    cases = []
    cases.append(mapping_case("mapping-basic-keyword", {"m.txt": MAPPING_BASIC}))
    cases.append(mapping_case("mapping-basic-whitespace", {"m.txt": MAPPING_BASIC}, tokenizer="whitespace"))
    cases.append(mapping_case("mapping-basic-letter", {"m.txt": MAPPING_BASIC}, tokenizer="letter"))
    cases.append(mapping_case("mapping-basic-cjk", {"m.txt": MAPPING_BASIC}, tokenizer="cjk"))
    for name, content in [("delete", MAPPING_DELETE), ("expand", MAPPING_EXPAND), ("overlap", MAPPING_OVERLAP)]:
        for tokenizer in ["keyword", "whitespace", "letter", "chinese"]:
            cases.append(mapping_case("mapping-%s-%s" % (name, tokenizer), {"m.txt": content}, tokenizer=tokenizer))
    cases.append(mapping_case("mapping-two-files", {"a.txt": MAPPING_DELETE, "b.txt": '"b" => "B"\n"x" => "yy"\n'},
                              mapping="a.txt, b.txt", tokenizer="whitespace"))
    cases.append(mapping_case("mapping-duplicate", {"a.txt": MAPPING_DELETE, "b.txt": '"a" => "z"\n'}, mapping="a.txt,b.txt"))
    cases.append(mapping_case("mapping-empty-key", {"m.txt": '"" => "x"\n'}))
    cases.append(mapping_case("mapping-empty-file", {"m.txt": "# nothing\n\n"}))
    # "" is no resource of the bundle class loader.
    cases.append(mapping_case("mapping-empty-name", {}, mapping=""))
    cases.append(mapping_case("mapping-missing-file", {}, mapping="missing.txt"))
    cases.append(mapping_case("mapping-weird-lines", {"m.txt": MAPPING_WEIRD}, tokenizer="whitespace"))
    for index, rule in enumerate(['a => b', '"a" -> "b"', '"a" => b', '"a => "b"', '"\\u12" => "x"', '"\\u12g4" => "x"',
                                  '"x\\" => "y"', '"\\u00e9" => "\\"', '"\\u\uff21\uff22\uff23\uff24" => "x"',
                                  '"\\u0661\u0662\u0663\u0664" => "x"', '"a" => "' + "b" * 257 + '"',
                                  '"a" => "' + "b" * 256 + '"', '"a\u2028" => "b"', '"a" => "b"\u2028', '"a" => "b"\u0085x',
                                  '"a" => "b\u2028c"', '"\u00e9\ud800" => "x"', '"\\u" => "x"']):
        cases.append(mapping_case("mapping-rule-%d" % index, {"m.txt": rule + "\n"}, inputs=["a b \u00e9 \u0661 x"]))
    cases.append(mapping_case("mapping-bom-crlf", {"m.txt": "\ufeff\"a\" => \"b\"\r\n\"c\" => \"d\"\r\n"}, inputs=["a c ac"]))
    cases.append(analyzer("mapping-param", "keyword", char_filters=[("Mapping", {"mapping": "m.txt", "x": "1"}, {"m.txt": MAPPING_BASIC})], inputs=["a"]))
    cases.append(analyzer("mapping-no-mapping", "keyword", char_filters=[("Mapping", {}, {})], inputs=["abc"]))
    chained = [("Mapping", {"mapping": "first.txt"}, {"first.txt": MAPPING_EXPAND})]
    cases.append(mapping_case("mapping-chain-expand-overlap", {"m.txt": MAPPING_OVERLAP}, extra_char_filters=chained, tokenizer="whitespace"))
    chained = [("Mapping", {"mapping": "first.txt"}, {"first.txt": MAPPING_DELETE})]
    cases.append(mapping_case("mapping-chain-delete-basic", {"m.txt": MAPPING_BASIC}, extra_char_filters=chained, tokenizer="keyword"))
    cases.append(mapping_case("mapping-chain-delete-basic-ws", {"m.txt": MAPPING_BASIC}, extra_char_filters=chained, tokenizer="whitespace"))
    persian = [("Persian", {}, {})]
    cases.append(mapping_case("persian-mapping", {"m.txt": '" " => "_"\n"\u200c" => "ZW"\n"\u0643" => "\u06a9"\n'},
                              extra_char_filters=persian, tokenizer="whitespace",
                              inputs=MAPPING_INPUTS + ["\u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u0645 \u0643\u062a\u0627\u0628"]))
    cases.append(analyzer("persian-whitespace", "whitespace", char_filters=persian,
                          inputs=CORPUS + ["\u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u0645", "a\u200cb\u200c\u200cc"]))
    cases.append(analyzer("persian-keyword", "keyword", char_filters=persian + persian, inputs=CORPUS))
    cases.append(analyzer("persian-param", "keyword", char_filters=[("Persian", {"x": "1"}, {})], inputs=["a"]))
    cases.append(analyzer("mapping-then-persian", "whitespace",
                          char_filters=[("Mapping", {"mapping": "m.txt"}, {"m.txt": '"_" => "\u200c"\n"ab" => ""\n'}), ("Persian", {}, {})],
                          inputs=MAPPING_INPUTS[:60] + ["a_b ab_ab __ x"]))
    rng = random.Random(9106)
    for index in range(80):
        rules, seen = [], set()
        for _ in range(rng.randint(1, 12)):
            key = "".join(rng.choice("abc\u00e9\u4e2d ") for _ in range(rng.randint(1, 4)))
            if key in seen:
                continue
            seen.add(key)
            value = "".join(rng.choice("xyz\u00df") for _ in range(rng.randint(0, 5)))
            rules.append('"%s" => "%s"' % (key, value))
        inputs = ["".join(rng.choice("abc\u00e9\u4e2d \t") for _ in range(rng.randint(0, 120))) for _ in range(25)]
        tokenizer = ["keyword", "whitespace", "letter", "cjk"][index % 4]
        cases.append(mapping_case("mapping-random-%d" % index, {"m.txt": "\n".join(rules) + "\n"}, tokenizer=tokenizer, inputs=inputs))
    return cases


FAMILIES = {
    "cjk-tokenizers": family_cjk_tokenizers,
    "cjk-filters": family_cjk_filters,
    "cjk-bigram-standard": family_cjk_bigram_standard,
    "payload-filters": family_payload_filters,
    "position-reverse": family_position_reverse,
    "mapping-filters": family_mapping_filters,
}
