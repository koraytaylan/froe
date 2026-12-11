"""\\b{g} reading past the end (spec-java-regex.md §6.9) in every pattern component and in keywordmarker.

The exception is the matched CharSequence's: the pattern tokenizer and char filter match a
StringBuilder (StringIndexOutOfBoundsException "Index i out of bounds for length n"), the replace
filter and keywordmarker the term attribute and the capture-group filter a CharsRef (a bare
IndexOutOfBoundsException). Each case runs several values through one analyzer, so the values
after a failure show the components recover."""
from make_cases import CORPUS, analyzer

# Throw on some inputs: a lookahead reaches the end, then \b{g} reads at the end.
THROWING = [
    ("lookahead-b", "a(?=b)\\b{g}b"),
    ("bare-lookahead", "(?=b)\\b{g}"),
    ("alternative", "(?:a(?=.)|b)\\b{g}."),
    ("groups", "(a)(?=(\\w))\\b{g}(\\w)?"),
    ("word-pairs", "\\w(?=\\w)\\b{g}\\w"),
    ("surrogate-lookahead", "(?=\\uD83D)\\b{g}"),
    ("optional-group", "(x)?(a)(?=(b))\\b{g}"),
    ("named", "(?<n>a)(?=b)\\b{g}"),
]
# Never read past the end: \b{g} without a lookahead before it, or a lookahead that does not reach.
QUIET = [
    ("plain", "\\b{g}"),
    ("cluster", "\\b{g}\\X"),
    ("after-letter", "a\\b{g}"),
    ("lookahead-elsewhere", "\\b{g}a(?=b)"),
]
INPUTS = [
    "ab", "xab", "aab b", "ab cd ab", "a b", "", "b", "ba", "abc", "zzzab", "\U0001F600ab", "ab\U0001F600",
    "\ud83dab", "a\ud83d", "\ud83d", "😀", "é́ab", "ab ab ab", "a-b a_b", "AB ab",
    "x" * 300 + "ab",
] + [text for text in CORPUS if len(text) < 120][:12]


def components(ident, pattern):
    cases = []
    for group in ("-1", "0", "1"):
        cases.append(analyzer("tok-%s-group%s" % (ident, group), "Pattern",
                              {"pattern": pattern, "group": group}, inputs=INPUTS))
    for replace in ("all", "first"):
        cases.append(analyzer("replace-%s-%s" % (ident, replace), "whitespace", filters=[
            ("PatternReplace", {"pattern": pattern, "replacement": "<$0>", "replace": replace}, {})], inputs=INPUTS))
    cases.append(analyzer("replace-keyword-%s" % ident, "keyword", filters=[
        ("PatternReplace", {"pattern": pattern, "replacement": ""}, {})], inputs=INPUTS))
    for preserve in ("true", "false"):
        cases.append(analyzer("capture-%s-%s" % (ident, preserve), "whitespace", filters=[
            ("PatternCaptureGroup", {"pattern": pattern, "preserve_original": preserve}, {})], inputs=INPUTS))
    for tokenizer in ("whitespace", "keyword"):
        cases.append(analyzer("char-%s-%s" % (ident, tokenizer), tokenizer, char_filters=[
            ("PatternReplace", {"pattern": pattern, "replacement": "[$0]"}, {})], inputs=INPUTS))
    for ignore in ("false", "true"):
        cases.append(analyzer("marker-%s-%s" % (ident, ignore), "whitespace", filters=[
            ("KeywordMarker", {"pattern": pattern, "ignoreCase": ignore}, {}), ("KeywordRepeat", {}, {}),
            ("RemoveDuplicates", {}, {})], inputs=INPUTS))
    return cases


def chains():
    return [
        analyzer("chain-char-then-tokenizer", "Pattern", {"pattern": "a(?=b)\\b{g}b"}, char_filters=[
            ("PatternReplace", {"pattern": "\\s+", "replacement": ""}, {})], inputs=INPUTS),
        analyzer("chain-tokenizer-then-replace", "Pattern", {"pattern": "\\s+"}, filters=[
            ("PatternReplace", {"pattern": "(?=b)\\b{g}", "replacement": "|"}, {}),
            ("PatternCaptureGroup", {"pattern": "(a)(?=(\\w))\\b{g}(\\w)?"}, {})], inputs=INPUTS),
        analyzer("chain-marker-after-lower", "whitespace", filters=[
            ("LowerCase", {}, {}), ("KeywordMarker", {"pattern": "a(?=b)\\b{g}b", "ignoreCase": "true"}, {})],
            inputs=INPUTS),
    ]


def family_pattern_bounds():
    cases = []
    for ident, pattern in THROWING + QUIET:
        cases.extend(components(ident, pattern))
    cases.extend(chains())
    return cases


FAMILIES = {"pattern-bounds": family_pattern_bounds}
