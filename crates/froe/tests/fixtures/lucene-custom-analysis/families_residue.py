"""Cases once refused as not reproducible: exception messages quoting unpaired
surrogates (a float payload, mapping rules), a multi-valued jcr:data, and the
synonym filter's tokenizerFactory over every tokenizer."""
from make_cases import CORPUS, Case, analyzer, fuzz_inputs

SHORT_CORPUS = [text for text in CORPUS if len(text) < 200]

FLOAT_INPUTS = [
    "a|\ud800", "a|1\udc00", "a|\ud800\udc00", "a|\udbff 2|\ud800x", "b|1.5\ud800",
    "c|\udc00\ud800", "d|-\ud83d", "e| \ud800 ", "f|1e\udfff", "g|\ud800|3", "h|NaN\udc00",
    "i|2.0 j|\ud83d\ude00", "k|0x1p\ud800", "\ud800|\ud800", "plain|2.5",
    "e| 1x ", "e|\t2y\t", "e|  ", "e| 3.5 ", "e|\u00a01\u00a0",
] + ["%s|%s" % (left, right) for left, right in zip(fuzz_inputs(9601, 20, 6), fuzz_inputs(9602, 20, 8))]

MAPPING_FILES = {
    "dup-high.txt": '"\\uD800" => "a"\n"\\uD800" => "b"\n',
    "dup-low.txt": '"x\\uDC00" => "a"\n"x\\uDC00" => "b"\n',
    "dup-reversed.txt": '"\\uDC00\\uD800" => "a"\n"\\uDC00\\uD800" => ""\n',
    "dup-pair.txt": '"\\uD83D\\uDE00" => "a"\n"\\uD83D\\uDE00" => "b"\n',
    "dup-mixed.txt": '"a\\uD800b" => "1"\n"c" => "2"\n"a\\uD800b" => "3"\n',
    "lone-ok.txt": '"\\uD800" => "high"\n"\\uDC00" => "low"\n"\\uD83D" => "\\uDE00"\n',
    "escape-bad.txt": '"\\uD800\\q" => "a"\n',
    "hex-bad.txt": '"\\uD80G" => "a"\n',
}

MAPPING_INPUTS = ["\ud800", "\udc00", "x\udc00", "\udc00\ud800", "\ud83d\ude00", "a\ud800b",
                  "\ud83d", "plain", "\ud800\ud800\udc00"] + fuzz_inputs(9603, 15, 20)

TOKENIZERS = [
    "arabicletter", "cjk", "chinese", "keyword", "letter", "lowercase", "whitespace", "edgengram",
    "ngram", "pathhierarchy", "pattern", "russianletter", "classic", "standard", "uax29urlemail",
    "wikipedia",
]

SYNONYMS = "new york => ny, nyc\nwi fi => wifi\nfoo, bar\n\u4e2d\u6587 => \u6c49\u8bed\na/b => ab\n"
SYNONYM_INPUTS = SHORT_CORPUS + ["new york wi fi foo", "\u4e2d\u6587\u5206\u8bcd", "a/b/c", "ny"] + fuzz_inputs(9604, 10, 30)


def float_cases():
    cases = []
    for delimiter in ["|", "\ud800"]:
        inputs = FLOAT_INPUTS if delimiter == "|" else [text.replace("|", "\ud800") for text in FLOAT_INPUTS]
        ident = "float-payload" if delimiter == "|" else "float-payload-surrogate-delimiter"
        props = {"encoder": "float"}
        if delimiter != "|":
            props = {"encoder": "float", "delimiter": "x"}
            inputs = [text.replace("\ud800", "x", 1) for text in inputs]
        cases.append(analyzer(ident, "whitespace", filters=[("DelimitedPayload", props, {})], inputs=inputs))
    for payload in [" 1x ", "\t2y", " 1.5 ", "  ", "\u00a01"]:
        cases.append(analyzer("numeric-payload-%d" % len(cases), "whitespace",
                              filters=[("NumericPayload", {"payload": payload, "typeMatch": "word"}, {})],
                              inputs=["a b"]))
    cases.append(analyzer("float-payload-keyword", "keyword", filters=[("DelimitedPayload", {"encoder": "float"}, {})],
                          inputs=FLOAT_INPUTS))
    return cases


def mapping_cases():
    cases = []
    for name, content in MAPPING_FILES.items():
        ident = "mapping-" + name[:-4]
        cases.append(analyzer(ident, "keyword", char_filters=[("Mapping", {"mapping": name}, {name: content})],
                              inputs=MAPPING_INPUTS))
    cases.append(analyzer("mapping-two-files", "keyword",
                          char_filters=[("Mapping", {"mapping": "lone-ok.txt,dup-high.txt"},
                                         {"lone-ok.txt": MAPPING_FILES["lone-ok.txt"],
                                          "dup-high.txt": MAPPING_FILES["dup-high.txt"]})],
                          inputs=MAPPING_INPUTS))
    return cases


def multi_valued_cases():
    cases = []
    inputs = ["the a quick fox", "x"]
    stop = analyzer("multi-stop-words", "whitespace", filters=[("Stop", {"words": "sw.txt"}, {})], inputs=inputs)
    stop.prop("filters/Stop_0/sw.txt/jcr:content", "jcr:data", ["the", "a"], "Strings")
    cases.append(stop)
    single = analyzer("multi-stop-single-value", "whitespace", filters=[("Stop", {"words": "sw.txt"}, {})], inputs=inputs)
    single.prop("filters/Stop_0/sw.txt/jcr:content", "jcr:data", ["the"], "Strings")
    cases.append(single)
    empty = analyzer("multi-stop-no-value", "whitespace", filters=[("Stop", {"words": "sw.txt"}, {})], inputs=inputs)
    empty.prop("filters/Stop_0/sw.txt/jcr:content", "jcr:data", [""], "Strings")
    cases.append(empty)
    mapping = analyzer("multi-mapping", "keyword", char_filters=[("Mapping", {"mapping": "m.txt"}, {})], inputs=inputs)
    mapping.prop("charFilters/Mapping_0/m.txt/jcr:content", "jcr:data", ['"a" => "b"'], "Strings")
    cases.append(mapping)
    synonym = analyzer("multi-synonyms", "whitespace", filters=[("Synonym", {"synonyms": "s.txt"}, {})], inputs=inputs)
    synonym.prop("filters/Synonym_0/s.txt/jcr:content", "jcr:data", ["a, b", "c"], "Strings")
    cases.append(synonym)
    for clazz in ["org.apache.lucene.analysis.core.StopAnalyzer", "org.apache.lucene.analysis.en.EnglishAnalyzer"]:
        case = Case("multi-class-stopwords-" + clazz.split(".")[-1]).prop(".", "class", clazz)
        case.prop("stopwords/jcr:content", "jcr:data", ["the", "a"], "Strings")
        cases.append(case.inputs(inputs))
    return cases


def tokenizer_factory_cases():
    cases = []
    files = {"s.txt": SYNONYMS}
    for name in TOKENIZERS:
        props = {"synonyms": "s.txt", "tokenizerFactory": name}
        if name == "pattern":
            props["tokenizerFactory.pattern"] = "/"
        cases.append(analyzer("tf-" + name, "whitespace", filters=[("Synonym", props, files)], inputs=SYNONYM_INPUTS))
    for name, extra in [("edgengram", {"tokenizerFactory.minGramSize": "1", "tokenizerFactory.maxGramSize": "3"}),
                        ("ngram", {"tokenizerFactory.maxGramSize": "3"}),
                        ("pathhierarchy", {"tokenizerFactory.delimiter": "/", "tokenizerFactory.reverse": "true"}),
                        ("pattern", {"tokenizerFactory.pattern": "(", }),
                        ("pattern", {"tokenizerFactory.pattern": "a(.)", "tokenizerFactory.group": "1"}),
                        ("standard", {"tokenizerFactory.maxTokenLength": "2"}),
                        ("cjk", {"tokenizerFactory.luceneMatchVersion": "3.0"})]:
        props = dict({"synonyms": "s.txt", "tokenizerFactory": name}, **extra)
        ident = "tf-%s-%s" % (name, "-".join(key.split(".")[1] for key in extra))
        if any(case.ident == ident for case in cases):
            ident += "-2"
        cases.append(analyzer(ident, "whitespace", filters=[("Synonym", props, files)], inputs=SYNONYM_INPUTS))
    return cases


def family_residue():
    return float_cases() + mapping_cases() + multi_valued_cases() + tokenizer_factory_cases()


FAMILIES = {"residual-cases": family_residue}
