"""The pattern components: PatternTokenizer, PatternReplaceFilter, PatternCaptureGroupTokenFilter and
PatternReplaceCharFilter, over java.util.regex's reused Matcher (find, group spans, replaceAll/First,
appendReplacement/appendTail and their exceptions)."""
from make_cases import CORPUS, analyzer, fuzz_inputs

SHORT = [text for text in CORPUS if len(text) < 200]
SPECIAL = [
    "'quoted' 'words' here", "CamelCaseWordsHere and XMLHttpRequest", "john.doe@example.com, a@b.co",
    "a,b;;c , d;", "aaa", "abab", "ab\U0001F600cd\U0001F600", "😀\ud83d", "\udc00\ud83d x \ud800",
    "x1-23 456-7 89-", "straße STRASSE Straße", "line1\r\nline2\nline3\r", "İIıi",
    "é́ 각", "  ", "a  b", "1999-12-31 2024-02-29", "key=value; k2=v2",
]
LONG = ["ab " * 700, "\U0001F600x" * 600, "a," * 1500]
INPUTS = SHORT + SPECIAL + fuzz_inputs(5501, 30, 40)

TOKENIZER = [
    ("split-space", {"pattern": "\\s+"}),
    ("split-punct", {"pattern": "[,;]\\s*"}),
    ("split-nonword", {"pattern": "\\W+"}),
    ("split-empty", {"pattern": ""}),
    ("split-star", {"pattern": "a*"}),
    ("split-lookbehind", {"pattern": "(?<=a)"}),
    ("split-boundary", {"pattern": "\\b"}),
    ("split-grapheme", {"pattern": "\\b{g}"}),
    ("split-group-minus-two", {"pattern": "\\s", "group": "-2"}),
    ("split-surrogate-escape", {"pattern": "\\uD83D"}),
    ("split-lone-low", {"pattern": "[\\uDC00-\\uDFFF]"}),
    ("split-line", {"pattern": "\\R"}),
    ("split-multiline", {"pattern": "(?m)^"}),
    ("split-dollar", {"pattern": "$"}),
    ("split-caseless", {"pattern": "(?iu)straße|ss"}),
    ("split-G", {"pattern": "\\G\\w"}),
    ("group0-word", {"pattern": "\\w+", "group": "0"}),
    ("group0-letters", {"pattern": "\\p{L}+", "group": "0"}),
    ("group0-empty-matches", {"pattern": "x*", "group": "0"}),
    ("group0-codepoints", {"pattern": ".", "group": "0"}),
    ("group1-quoted", {"pattern": "'([^']+)'", "group": "1"}),
    ("group1-camel", {"pattern": "([A-Z])([a-z]+)", "group": "1"}),
    ("group2-camel", {"pattern": "([A-Z])([a-z]+)", "group": "2"}),
    ("group1-alternative", {"pattern": "(\\p{L}+)|(\\d+)", "group": "1"}),
    ("group2-alternative", {"pattern": "(\\p{L}+)|(\\d+)", "group": "2"}),
    ("group1-optional", {"pattern": "(a)?b", "group": "1"}),
    ("group1-loop", {"pattern": "(\\w)+", "group": "1"}),
    ("group1-lookahead", {"pattern": "(?=(\\w\\w))", "group": "1"}),
    ("group1-named", {"pattern": "(?<key>\\w+)=(?<value>\\w+)", "group": "1"}),
    ("group2-named", {"pattern": "(?<key>\\w+)=(?<value>\\w+)", "group": "2"}),
    ("group-too-big", {"pattern": "(a)", "group": "2"}),
    ("group-too-big-none", {"pattern": "a", "group": "1"}),
    ("group-zero-no-groups", {"pattern": "\\d+", "group": "0"}),
]

REPLACEMENTS = ["", "x", "$0", "<$0>", "$1", "[$1|$2]", "$2", "$10", "$", "\\", "\\$", "$x", "${", "${n}", "${missing}",
                "\\\\$0\\\\", "\U0001F600", "$0$0$0", "longer replacement text"]

REPLACE_PATTERNS = [
    ("a", "a"), ("vowels", "[aeiou]"), ("word", "\\w+"), ("empty", ""), ("star", "x*"), ("group", "(\\w)(\\w)"),
    ("named", "(?<n>[a-z])"), ("digits", "(\\d)+"), ("surrogate", "\\uD83D"), ("caseless", "(?iu)ß"),
    ("anchored", "^."), ("end", ".$"), ("boundary", "\\b"), ("eleven", "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)?"),
]

CAPTURE = [
    ("two-letters", "(\\w)(\\w)"), ("letters-digits", "([a-z]+)(\\d+)?"), ("alternation", "(?:(a)|(b))+"),
    ("each", "(.)"), ("upper", "(\\p{Lu})"), ("nested", "((a)(b))"), ("optional", "(x)?"), ("empty-group", "()"),
    ("email", "(?<user>[\\w.]+)@(?<host>[\\w.]+)"), ("no-groups", "\\w+"), ("star", "(a*)"),
    ("camel", "([A-Z]?[a-z]+)"), ("whole", "(.+)"), ("prefix", "^(\\w)"), ("surrogates", "([\\uD800-\\uDFFF])"),
    ("overlap", "(a)|(ab)"),
]


def tokenizer_cases(cases):
    for ident, props in TOKENIZER:
        cases.append(analyzer("tok-" + ident, "Pattern", props, inputs=INPUTS))
    cases.append(analyzer("tok-long", "Pattern", {"pattern": "\\s+|,"}, inputs=LONG))
    cases.append(analyzer("tok-long-group", "Pattern", {"pattern": "(\\w)", "group": "1"}, inputs=LONG))
    cases.append(analyzer("tok-after-mapping", "Pattern", {"pattern": "-+"},
                          char_filters=[("Mapping", {"mapping": "m.txt"}, {"m.txt": '"a" => "--"\n"bc" => ""\n'})],
                          inputs=INPUTS))
    cases.append(analyzer("tok-after-pattern-char", "Pattern", {"pattern": "_"},
                          char_filters=[("PatternReplace", {"pattern": "\\s+", "replacement": "__"}, {})],
                          inputs=INPUTS))
    cases.append(analyzer("tok-filtered", "Pattern", {"pattern": "\\W+"}, filters=[("LowerCase", {}, {})], inputs=INPUTS))


def replace_filter_cases(cases):
    for ident, pattern in REPLACE_PATTERNS:
        for index, replacement in enumerate(REPLACEMENTS):
            props = {"pattern": pattern, "replacement": replacement}
            if index % 3 == 1:
                props["replace"] = "first"
            cases.append(analyzer("replace-%s-%d" % (ident, index), "whitespace",
                                  filters=[("PatternReplace", props, {})], inputs=SPECIAL + SHORT[:20]))
    cases.append(analyzer("replace-no-replacement", "whitespace", filters=[("PatternReplace", {"pattern": "[aeiou]"}, {})],
                          inputs=INPUTS))
    cases.append(analyzer("replace-first-default", "whitespace",
                          filters=[("PatternReplace", {"pattern": "(.)\\1", "replacement": "<$1>", "replace": "first"}, {})],
                          inputs=INPUTS))
    cases.append(analyzer("replace-keyword", "keyword",
                          filters=[("PatternReplace", {"pattern": "\\s+", "replacement": " "}, {})], inputs=INPUTS + LONG))
    cases.append(analyzer("replace-chain", "whitespace", filters=[
        ("PatternReplace", {"pattern": "(\\w)(\\w*)", "replacement": "$2$1"}, {}),
        ("PatternReplace", {"pattern": "^$", "replacement": "EMPTY"}, {}),
        ("PatternReplace", {"pattern": "a", "replacement": ""}, {}),
    ], inputs=INPUTS))


def capture_cases(cases):
    for ident, pattern in CAPTURE:
        for preserve in (None, "true", "false", "TRUE", "yes"):
            props = {"pattern": pattern}
            if preserve is not None:
                props["preserve_original"] = preserve
            cases.append(analyzer("capture-%s-%s" % (ident, preserve), "whitespace",
                                  filters=[("PatternCaptureGroup", props, {})], inputs=SPECIAL + SHORT[:25]))
    cases.append(analyzer("capture-then-lower", "whitespace", filters=[
        ("PatternCaptureGroup", {"pattern": "([A-Z][a-z]+)", "preserve_original": "false"}, {}),
        ("LowerCase", {}, {}),
    ], inputs=INPUTS))
    cases.append(analyzer("capture-keyword-long", "keyword",
                          filters=[("PatternCaptureGroup", {"pattern": "(\\w)\\w"}, {})], inputs=LONG[:1]))


def char_filter_cases(cases):
    patterns = [
        ("space", "\\s+"), ("vowel", "[aeiou]"), ("group", "(\\w)(\\w)"), ("empty", ""), ("star", "x*"),
        ("surrogate", "[\\uD800-\\uDFFF]"), ("tag", "<[^>]*>"), ("digits", "(\\d+)"), ("line", "\\R"),
    ]
    replacements = ["", "_", "$0", "<$0>", "$1", "[$1]$1", "$2", "\\$", "$", "${x}", "long-replacement",
                    "\U0001F600", "$0$0"]
    for ident, pattern in patterns:
        for index, replacement in enumerate(replacements):
            props = {"pattern": pattern, "replacement": replacement}
            tokenizer = "whitespace" if index % 2 == 0 else "keyword"
            cases.append(analyzer("char-%s-%d" % (ident, index), tokenizer,
                                  char_filters=[("PatternReplace", props, {})], inputs=SPECIAL + SHORT[:20]))
    cases.append(analyzer("char-default-replacement", "whitespace",
                          char_filters=[("PatternReplace", {"pattern": "a"}, {})], inputs=INPUTS))
    cases.append(analyzer("char-block-params", "whitespace", char_filters=[
        ("PatternReplace", {"pattern": "a", "replacement": "bb", "maxBlockChars": "2", "blockDelimiters": "|"}, {})],
        inputs=INPUTS))
    cases.append(analyzer("char-long", "whitespace",
                          char_filters=[("PatternReplace", {"pattern": "b ", "replacement": "XYZ"}, {})], inputs=LONG))
    cases.append(analyzer("char-after-html", "standard", char_filters=[
        ("HTMLStrip", {}, {}), ("PatternReplace", {"pattern": "(\\w+)", "replacement": "[$1]"}, {})], inputs=INPUTS))
    cases.append(analyzer("char-twice", "whitespace", char_filters=[
        ("PatternReplace", {"pattern": "ab", "replacement": "a"}, {}),
        ("PatternReplace", {"pattern": "a", "replacement": "ccc"}, {})], inputs=INPUTS))
    cases.append(analyzer("char-then-ngram", "NGram", {"minGramSize": "1", "maxGramSize": "2"}, char_filters=[
        ("PatternReplace", {"pattern": "(.)", "replacement": "$1$1"}, {})], inputs=SPECIAL[:10]))


def keyword_marker_cases(cases):
    for ident, pattern, ignore in [
        ("lone-high", "\\uD83D", "false"), ("any-surrogate", ".*[\\uD800-\\uDFFF].*", "false"),
        ("dot", ".", "false"), ("dots", "..", "true"), ("caseless", "straße|😀.*", "true"),
    ]:
        cases.append(analyzer("marker-" + ident, "whitespace", filters=[
            ("KeywordMarker", {"pattern": pattern, "ignoreCase": ignore}, {}), ("KeywordRepeat", {}, {}),
            ("RemoveDuplicates", {}, {})], inputs=INPUTS))


def family_pattern_components():
    cases = []
    tokenizer_cases(cases)
    replace_filter_cases(cases)
    capture_cases(cases)
    char_filter_cases(cases)
    keyword_marker_cases(cases)
    return cases


FAMILIES = {"pattern-components": family_pattern_components}
