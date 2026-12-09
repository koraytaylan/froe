"""Families for the path, n-gram and miscellaneous tokenizers and filters."""
from make_cases import CORPUS, VERSIONS, analyzer, fuzz_inputs

PATHS = [
    "", "/", "//", "a", "/a", "a/", "/a/b/c", "/a/b/c/", "a/b/c", "//a//b//", "/usr/local/bin/../x",
    "\\\\server\\share\\dir\\file.txt", "C:\\Windows\\System32", "www.example.com", "a.b.c.d",
    "/\U0001F600/\u4e2d\u6587/x", "a|b|c", "  /lead/space ", "/" + "seg/" * 400 + "end",
    "/" + "x" * 1100 + "/y", "/content/dam/we.retail/en/activities/hiking.jpg",
]

NGRAM_INPUTS = [
    "", " ", "a", "ab", "abc", "abcdef", "  padded  ", "\tx\ty\n", "a b", "\U0001F600", "a\U0001F600b",
    "\U0001F600\U0001F601\U0001F602", "ab\ud83d", "\udc00x", "\u4e2d\u6587\u65e5\u672c\u8a9e",
    "hello world foo", "Stra\u00dfe caf\u00e9",
]
LONG_INPUTS = [
    "x" * 1023 + "\U0001F600" + "yz", "y" * 1030, "z" * 2100, "q" * 1022 + "\U0001F600" * 3,
    "  " + "w" * 1021 + "  tail", "\U0001F600" * 1100,
]
SHORT_CORPUS = [text for text in CORPUS if len(text) < 200]

KEEP_FILE = "the\nQuick\n# comment\nfox\n\U0001D400\n"
PROTECTED_FILE = "Quick\nfoxes\nRunning\n"


def ngram_tokenizer_cases(cases, inputs):
    sizes = [None, (1, 1), (1, 2), (2, 3), (3, 5), (1, 4), (4, 4), (2, 6), (0, 2), (3, 2), (-1, 1)]
    versions = ["LUCENE_43", "4.4", "4.7", "3.6", "LUCENE_CURRENT"]
    for name in ("NGram", "EdgeNGram"):
        for version in versions:
            for size in sizes:
                props = {"luceneMatchVersion": version}
                if size is not None:
                    props["minGramSize"], props["maxGramSize"] = str(size[0]), str(size[1])
                ident = "%s-tok-%s-%s" % (name.lower(), version, "default" if size is None else "%d-%d" % size)
                cases.append(analyzer(ident, name, props, inputs=inputs))
    for version in ("4.3", "4.7"):
        for size in ((1, 1), (2, 3), (1020, 1030)):
            for name in ("NGram", "EdgeNGram") if size[0] < 1000 else ("EdgeNGram",):
                props = {"luceneMatchVersion": version, "minGramSize": str(size[0]), "maxGramSize": str(size[1])}
                cases.append(analyzer("%s-tok-long-%s-%d-%d" % (name.lower(), version, size[0], size[1]), name, props, inputs=LONG_INPUTS))
    for version in ("4.3", "4.7"):
        for side in ("front", "back", "Front", ""):
            cases.append(analyzer("edgengram-tok-side-%s-%s" % (version, side or "empty"), "EdgeNGram",
                                  {"luceneMatchVersion": version, "side": side, "maxGramSize": "3"}, inputs=inputs))
    cases.append(analyzer("ngram-tok-bad-int", "NGram", {"minGramSize": "x"}, inputs=["a"]))
    cases.append(analyzer("ngram-tok-huge", "NGram", {"maxGramSize": "1500000000"}, inputs=["a"]).unsupported())
    cases.append(analyzer("ngram-tok-overflow", "NGram", {"maxGramSize": "2147483000"}, inputs=["a"]))
    cases.append(analyzer("ngram-tok-unknown", "NGram", {"side": "front"}, inputs=["a"]))


def path_cases(cases):
    variants = [
        ("default", {}), ("delimiter", {"delimiter": "\\"}), ("replace", {"replace": "|"}),
        ("dot-replace", {"delimiter": ".", "replace": "/"}), ("skip1", {"skip": "1"}), ("skip3", {"skip": "3"}),
        ("skip-negative", {"skip": "-1"}), ("reverse", {"reverse": "true"}), ("reverse-skip1", {"reverse": "true", "skip": "1"}),
        ("reverse-skip2", {"reverse": "TRUE", "skip": "2", "delimiter": "."}), ("reverse-replace", {"reverse": "true", "replace": "_"}),
        ("bad-delimiter", {"delimiter": "ab"}), ("empty-delimiter", {"delimiter": ""}), ("surrogate-delimiter", {"delimiter": "\U0001F600"}),
        ("bad-skip", {"skip": "one"}), ("reverse-negative", {"reverse": "true", "skip": "-2"}), ("unknown", {"bufferSize": "10"}),
    ]
    inputs = PATHS + SHORT_CORPUS[:20] + fuzz_inputs(4401, 20)
    for ident, props in variants:
        cases.append(analyzer("path-%s" % ident, "PathHierarchy", props, inputs=inputs))
    cases.append(analyzer("path-then-lowercase", "PathHierarchy", {"skip": "1"}, filters=[("LowerCase", {}, {})], inputs=inputs))


def ngram_filter_cases(cases, inputs):
    sizes = [None, (1, 1), (1, 3), (2, 4), (3, 3), (0, 1), (3, 1)]
    for name in ("NGram", "EdgeNGram"):
        for version in ("LUCENE_43", "4.4", "4.7", "3.0"):
            for size in sizes:
                props = {"luceneMatchVersion": version}
                if size is not None:
                    props["minGramSize"], props["maxGramSize"] = str(size[0]), str(size[1])
                ident = "%s-filter-%s-%s" % (name.lower(), version, "default" if size is None else "%d-%d" % size)
                cases.append(analyzer(ident, "whitespace", filters=[(name, props, {})], inputs=inputs))
    for version in ("4.3", "4.7"):
        for side in ("back", "middle"):
            cases.append(analyzer("edgengram-filter-%s-%s" % (version, side), "whitespace",
                                  filters=[("EdgeNGram", {"luceneMatchVersion": version, "side": side, "maxGramSize": "3"}, {})], inputs=inputs))
    # Offsets that do not span the term (after a trim) and positions carried from a stop filter.
    for version in ("4.3", "4.7"):
        chain = [("Stop", {}, {}), ("Trim", {"luceneMatchVersion": "4.3", "updateOffsets": "true"}, {}),
                 ("NGram", {"luceneMatchVersion": version, "minGramSize": "2", "maxGramSize": "3"}, {})]
        cases.append(analyzer("ngram-filter-chain-%s" % version, "keyword", filters=chain, inputs=inputs + ["  the  ", " ab "]))
        chain = [("Stop", {}, {}), ("EdgeNGram", {"luceneMatchVersion": version, "minGramSize": "2", "maxGramSize": "3"}, {})]
        cases.append(analyzer("edgengram-filter-stop-%s" % version, "whitespace", filters=chain, inputs=inputs + ["the a fox of the"]))


def misc_filter_cases(cases, inputs):
    simple = [
        ("codepointcount", "CodepointCount", {"min": "2", "max": "4"}, {}),
        ("codepointcount-wide", "CodepointCount", {"min": "0", "max": "2147483647"}, {}),
        ("codepointcount-missing", "CodepointCount", {"min": "2"}, {}),
        ("codepointcount-30", "CodepointCount", {"min": "1", "max": "1", "luceneMatchVersion": "3.0"}, {}),
        ("length", "Length", {"min": "2", "max": "4"}, {}),
        ("length-positions-off-36", "Length", {"min": "2", "max": "4", "enablePositionIncrements": "false", "luceneMatchVersion": "3.6"}, {}),
        ("length-positions-off-47", "Length", {"min": "2", "max": "4", "enablePositionIncrements": "false"}, {}),
        ("length-missing", "Length", {"max": "4"}, {}),
        ("length-bad", "Length", {"min": "\u0663", "max": "x"}, {}),
        ("keepword", "KeepWord", {"words": "keep.txt"}, {"keep.txt": KEEP_FILE}),
        ("keepword-ignorecase", "KeepWord", {"words": "keep.txt", "ignoreCase": "true"}, {"keep.txt": KEEP_FILE}),
        ("keepword-none", "KeepWord", {}, {}),
        ("keepword-positions-off", "KeepWord", {"words": "keep.txt", "enablePositionIncrements": "false", "luceneMatchVersion": "4.3"}, {"keep.txt": KEEP_FILE}),
        ("keepword-positions-off-47", "KeepWord", {"words": "keep.txt", "enablePositionIncrements": "false"}, {"keep.txt": KEEP_FILE}),
        ("keepword-missing-file", "KeepWord", {"words": "nope.txt"}, {}),
        ("trim", "Trim", {}, {}),
        ("trim-update-43", "Trim", {"updateOffsets": "true", "luceneMatchVersion": "4.3"}, {}),
        ("trim-update-47", "Trim", {"updateOffsets": "true"}, {}),
        ("hyphenated", "HyphenatedWords", {}, {}),
        ("hyphenated-unknown", "HyphenatedWords", {"x": "y"}, {}),
        ("keywordmarker-words", "KeywordMarker", {"protected": "p.txt"}, {"p.txt": PROTECTED_FILE}),
        ("keywordmarker-ignorecase", "KeywordMarker", {"protected": "p.txt", "ignoreCase": "true"}, {"p.txt": PROTECTED_FILE}),
        ("keywordmarker-pattern", "KeywordMarker", {"pattern": "[a-z]+ing|qu.*"}, {}),
        ("keywordmarker-pattern-ignorecase", "KeywordMarker", {"pattern": "stra\u00dfe|[a-z]+ing", "ignoreCase": "true"}, {}),
        ("keywordmarker-both", "KeywordMarker", {"pattern": "f.*", "protected": "p.txt"}, {"p.txt": PROTECTED_FILE}),
        ("keywordmarker-bad-pattern", "KeywordMarker", {"pattern": "a(b"}, {}),
        ("keywordmarker-bad-pattern-ignorecase", "KeywordMarker", {"pattern": "*x", "ignoreCase": "true"}, {}),
        ("keywordmarker-none", "KeywordMarker", {}, {}),
        ("keywordrepeat", "KeywordRepeat", {}, {}),
        ("limittokencount", "LimitTokenCount", {"maxTokenCount": "3"}, {}),
        ("limittokencount-zero", "LimitTokenCount", {"maxTokenCount": "0"}, {}),
        ("limittokencount-consume", "LimitTokenCount", {"maxTokenCount": "2", "consumeAllTokens": "true"}, {}),
        ("limittokencount-missing", "LimitTokenCount", {}, {}),
        ("limittokenposition", "LimitTokenPosition", {"maxTokenPosition": "3"}, {}),
        ("limittokenposition-consume", "LimitTokenPosition", {"maxTokenPosition": "2", "consumeAllTokens": "true"}, {}),
        ("removeduplicates", "RemoveDuplicates", {}, {}),
    ]
    extra = ["co- operate re- \u00adx end-", "a- b- c-", "trail-", "-", "- -", "Quick foxes Running quick QUICK running",
             "the the the quick", " lead trail ", "\u3000wide\u3000"]
    for ident, name, props, files in simple:
        cases.append(analyzer(ident, "whitespace", filters=[(name, props, files)], inputs=inputs + extra))
    for ident, name, props in (("trim-keyword", "Trim", {}), ("trim-keyword-update", "Trim", {"updateOffsets": "true", "luceneMatchVersion": "4.0"})):
        cases.append(analyzer(ident, "keyword", filters=[(name, props, {})], inputs=inputs + extra))
    chains = [
        ("repeat-dedupe", [("KeywordRepeat", {}, {}), ("LowerCase", {}, {}), ("RemoveDuplicates", {}, {})]),
        ("marker-repeat", [("KeywordMarker", {"protected": "p.txt"}, {"p.txt": PROTECTED_FILE}), ("KeywordRepeat", {}, {})]),
        ("stop-limitposition", [("Stop", {}, {}), ("LimitTokenPosition", {"maxTokenPosition": "4"}, {})]),
        ("stop-limitcount-consume", [("Stop", {}, {}), ("LimitTokenCount", {"maxTokenCount": "1", "consumeAllTokens": "true"}, {})]),
        ("hyphenated-repeat", [("KeywordRepeat", {}, {}), ("HyphenatedWords", {}, {})]),
        ("stop-length", [("Stop", {}, {}), ("Length", {"min": "3", "max": "5"}, {})]),
    ]
    for ident, chain in chains:
        cases.append(analyzer(ident, "whitespace", filters=chain, inputs=inputs + extra))


def pattern_cases(cases):
    """Construction of the pattern factories (their components: families_pattern.py)."""
    failing = [
        ("pattern-tok-missing", "tokenizer", {}),
        ("pattern-tok-syntax", "tokenizer", {"pattern": "a(b"}),
        ("pattern-tok-syntax-star", "tokenizer", {"pattern": "*x"}),
        ("pattern-tok-bad-group", "tokenizer", {"pattern": "a", "group": "x"}),
        ("pattern-tok-unknown", "tokenizer", {"pattern": "a", "foo": "1"}),
        ("pattern-replace-missing", "PatternReplace", {}),
        ("pattern-replace-syntax", "PatternReplace", {"pattern": "[a-"}),
        ("pattern-replace-bad-mode", "PatternReplace", {"pattern": "a", "replace": "ALL"}),
        ("pattern-replace-unknown", "PatternReplace", {"pattern": "a", "x": "y"}),
        ("pattern-capture-syntax", "PatternCaptureGroup", {"pattern": "(?<n>"}),
        ("pattern-char-missing", "charfilter", {}),
        ("pattern-char-syntax", "charfilter", {"pattern": "\\"}),
        ("pattern-char-bad-block", "charfilter", {"pattern": "a", "maxBlockChars": "1.5"}),
        ("pattern-char-unknown", "charfilter", {"pattern": "a", "q": "1"}),
    ]
    working = [
        ("pattern-tok-ok", "tokenizer", {"pattern": "\\s+"}),
        ("pattern-replace-ok", "PatternReplace", {"pattern": "a", "replacement": "b", "replace": "first"}),
        ("pattern-capture-ok", "PatternCaptureGroup", {"pattern": "(a)(b)", "preserve_original": "false", "extra": "kept"}),
        ("pattern-char-ok", "charfilter", {"pattern": "a", "replacement": "b", "blockDelimiters": "."}),
    ]
    for ident, kind, props in failing + working:
        if kind == "tokenizer":
            case = analyzer(ident, "Pattern", props, inputs=["a b"])
        elif kind == "charfilter":
            case = analyzer(ident, "whitespace", char_filters=[("PatternReplace", props, {})], inputs=["a b"])
        else:
            case = analyzer(ident, "whitespace", filters=[(kind, props, {})], inputs=["a b"])
        cases.append(case)


def family_path_ngram():
    cases = []
    path_cases(cases)
    ngram_tokenizer_cases(cases, NGRAM_INPUTS + SHORT_CORPUS[:15] + fuzz_inputs(4402, 15, 30))
    return cases


def family_misc_filters():
    cases = []
    inputs = CORPUS + fuzz_inputs(4403, 25)
    ngram_filter_cases(cases, NGRAM_INPUTS + SHORT_CORPUS + LONG_INPUTS[:2] + fuzz_inputs(4404, 15))
    misc_filter_cases(cases, inputs)
    pattern_cases(cases)
    return cases


FAMILIES = {"path-ngram": family_path_ngram, "misc-filters": family_misc_filters}
