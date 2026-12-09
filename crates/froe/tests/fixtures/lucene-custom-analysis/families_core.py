"""Families for the core tokenizers and filters: keyword, lower case, stop, type."""
from make_cases import CORPUS, VERSIONS, Case, analyzer, fuzz_inputs

STOP_FILE = "# comment\n﻿the\nAnd\n  a  \n\nof \n#x\nStraße\n\U0001D400\nİ\n"
SNOWBALL_FILE = " | comment line\nthe and  a | trailing comment\nof\tthe\n\nStraße　x\n"
TYPES_FILE = "<NUM>\n<ALPHANUM>\n# c\nword\n"


def family_core_filters():
    cases = []
    fuzz = fuzz_inputs(7202, 30)
    inputs = CORPUS + fuzz
    cases.append(analyzer("keyword", "keyword", inputs=inputs))
    cases.append(analyzer("keyword-param", "keyword", {"bufferSize": "10"}, inputs=["x"]))
    for version in VERSIONS:
        cases.append(analyzer("lowercase-%s" % version, "whitespace", filters=[("LowerCase", {"luceneMatchVersion": version}, {})], inputs=inputs))
    stop_variants = [
        ("stop-default", {}, {}),
        ("stop-default-ignorecase", {"ignoreCase": "true"}, {}),
        ("stop-file", {"words": "stop.txt"}, {"stop.txt": STOP_FILE}),
        ("stop-file-ignorecase", {"words": "stop.txt", "ignoreCase": "TRUE"}, {"stop.txt": STOP_FILE}),
        ("stop-two-files", {"words": "stop.txt, more.txt"}, {"stop.txt": STOP_FILE, "more.txt": "quick\nfox\n"}),
        ("stop-escaped-comma", {"words": "a\\,b.txt"}, {"a,b.txt": "quick\n"}),
        ("stop-snowball", {"words": "s.txt", "format": "snowball"}, {"s.txt": SNOWBALL_FILE}),
        ("stop-snowball-cased", {"words": "s.txt", "format": "SnowBall", "ignoreCase": "true"}, {"s.txt": SNOWBALL_FILE}),
        ("stop-bad-format", {"words": "s.txt", "format": "xml"}, {"s.txt": "x\n"}),
        ("stop-format-without-words", {"format": "wordset"}, {}),
        ("stop-missing-file", {"words": "missing.txt"}, {}),
        ("stop-classpath-file", {"words": "org/apache/lucene/analysis/snowball/english_stop.txt", "format": "snowball"}, {}),
        ("stop-classpath-plain", {"words": "org/apache/lucene/analysis/fa/stopwords.txt"}, {}),
        ("stop-classpath-missing", {"words": "org/apache/lucene/analysis/nope.txt"}, {}),
        ("stop-no-slash-missing", {"words": "nope.txt"}, {}),
        ("stop-empty-words", {"words": ""}, {}),
        ("stop-comma-words", {"words": ","}, {}),
        ("stop-malformed-utf8", {"words": "bad.txt"}, {"bad.txt": b"the\n\xc3\x28\n"}),
        ("stop-truncated-utf8", {"words": "bad.txt"}, {"bad.txt": b"the\nab\xe2\x82"}),
        ("stop-surrogate-utf8", {"words": "bad.txt"}, {"bad.txt": b"the\n\xed\xa0\x80\n"}),
        ("stop-snowball-malformed", {"words": "bad.txt", "format": "snowball"}, {"bad.txt": b"the \xff\n"}),
        ("stop-positions-off-44", {"enablePositionIncrements": "false"}, {}),
        ("stop-positions-off-36", {"enablePositionIncrements": "false", "luceneMatchVersion": "3.6"}, {}),
        ("stop-version-30-ignorecase", {"ignoreCase": "true", "luceneMatchVersion": "LUCENE_30", "words": "stop.txt"}, {"stop.txt": STOP_FILE}),
        ("stop-unknown-param", {"foo": "1"}, {}),
    ]
    stop_inputs = inputs + ["the The THE and AND a A of Of straße STRASSE \U0001D400 i̇ İ", "the", "the the quick the", "fox the"]
    for ident, props, files in stop_variants:
        case = analyzer(ident, "whitespace", filters=[("Stop", props, files)], inputs=stop_inputs)
        cases.append(case)
    c = analyzer("stop-after-lowercase", "whitespace", filters=[("LowerCase", {}, {}), ("Stop", {}, {})], inputs=stop_inputs)
    cases.append(c)
    c = Case("stop-jcr-data-string")
    c.prop("tokenizer", "name", "whitespace").prop("filters/Stop", "words", "w.txt").prop("filters/Stop/w.txt/jcr:content", "jcr:data", "quick\nfox")
    cases.append(c.inputs(["the quick fox"]))
    c = Case("stop-no-jcr-content")
    c.prop("tokenizer", "name", "whitespace").prop("filters/Stop", "words", "w.txt").node("filters/Stop/w.txt")
    cases.append(c.inputs(["the quick fox"]))
    c = Case("stop-no-jcr-data")
    c.prop("tokenizer", "name", "whitespace").prop("filters/Stop", "words", "w.txt").node("filters/Stop/w.txt/jcr:content")
    cases.append(c.inputs(["the quick fox"]))
    type_variants = [
        ("type-blacklist", {"types": "types.txt"}),
        ("type-whitelist", {"types": "types.txt", "useWhitelist": "true"}),
        ("type-positions-off", {"types": "types.txt", "enablePositionIncrements": "false"}),
        ("type-positions-off-40", {"types": "types.txt", "enablePositionIncrements": "false", "luceneMatchVersion": "4.0"}),
        ("type-no-types", {}),
        ("type-empty-types", {"types": ","}),
    ]
    for ident, props in type_variants:
        cases.append(analyzer(ident, "whitespace", filters=[("Type", props, {"types.txt": TYPES_FILE})], inputs=inputs))
    return cases


FAMILIES = {"core-filters": family_core_filters}
