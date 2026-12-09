"""Families for the synonym, shingle and common-grams filters."""
import random

from make_cases import CORPUS, Case, analyzer, fuzz_inputs

SHORT_CORPUS = [text for text in CORPUS if len(text) < 400]

SOLR_BASIC = (
    "# a comment line\n"
    "\n"
    "foo => bar\n"
    "hello, hi, howdy\n"
    "quick,fast\n"
    "GB,gib,gigabyte,gigabytes\n"
    "Television, Televisions, TV, TVs\n"
    "dog => hound, canine\n"
    "#ignored => never\n"
    "  lazy  =>  idle , slothful  \n"
)

SOLR_MULTIWORD = (
    "new york => ny, nyc\n"
    "ny => new york\n"
    "wi fi => wifi\n"
    "lazy dog => sleepy hound\n"
    "the quick brown => tqb\n"
    "quick brown fox => qbf\n"
    "brown fox, red fox\n"
    "a b c => x y z w\n"
    "jumps => leaps over\n"
    "end => the very end\n"
)

SOLR_OVERLAP = (
    "a b => ab\n"
    "a b c => abc\n"
    "b c => bc\n"
    "c => cc\n"
    "a => aa\n"
    "b c d e => bcde\n"
    "d e, e d\n"
    "x => x\n"
    "y => y, yy\n"
    "a => aa\n"
    "a b => ab, ba\n"
)

SOLR_ESCAPES = (
    "a\\,b => comma\n"
    "foo\\=>bar => arrow\n"
    "\\#notcomment => hash\n"
    "x\\ y => xspace\n"
    "back\\\\slash => bs\n"
    "tab\\tq => t\n"
    "trailing\\\n"
    "  spaced , padded  \n"
    "=> , =>\n"
    "a =>\n"
    "=>b\n"
    ",,quick,,,fast,,\n"
)

SOLR_UNICODE = (
    "﻿start => begin\n"
    "Straße, strasse, STRASSE\n"
    "İstanbul => istanbul\n"
    "café => coffee\n"
    "\U0001D400 => bold\n"
    "ΟΔΥΣΣΕΥΣ => odysseus\n"
    "中文 => chinese\n"
    "Müller => miller, mueller\n"
    "ＡＢＣ => abc\n"
)

SOLR_CORPUS = (
    "The, A, An\n"
    "quick, fast, speedy\n"
    "fox, vixen\n"
    "World => Earth, globe\n"
    "Hello World => greeting\n"
    "over the => above\n"
    "lazy dog => sleeper\n"
    "leading and trailing => edges\n"
    "word => term, token\n"
    "word word => pair\n"
    "x86_64 => amd64\n"
    "123 456.789 => numbers\n"
)

DUPLICATES = "a => b\na => b\na => c, b\nb, a\nc => c\na, a, a\n"

WORDNET = (
    "s(100000001,1,'woods',n,1,0).\n"
    "s(100000001,2,'wood',n,1,0).\n"
    "s(100000001,3,'forest',n,1,0).\n"
    "s(100000002,1,'fox',n,1,0).\n"
    "s(100000003,1,'quick',a,1,0).\n"
    "s(100000003,2,'fast',a,1,0).\n"
    "s(100000003,3,'speedy',a,1,0).\n"
    "s(100000004,1,'o''reilly',n,1,0).\n"
    "s(100000004,2,'oreilly',n,1,0).\n"
    "s(100000005,1,'new york',n,1,0).\n"
    "s(100000005,2,'ny',n,1,0).\n"
    "s(100000003,4,'rapid',a,1,0).\n"
    "s(100000006,1,'Lazy',a,1,0).\n"
    "s(100000006,2,'idle',a,1,0).\n"
)

RULE_WORDS = [
    "a", "b", "c", "d", "e", "x", "y", "foo", "bar", "hello", "hi", "quick", "fast", "brown",
    "fox", "red", "new", "york", "ny", "wi", "fi", "lazy", "dog", "the", "The", "Quick", "FOX",
    "jumps", "end", "GB", "gib", "tv", "TV", "woods", "wood", "forest", "o'reilly", "Lazy",
    "and", "of", "is", "speedy", "x86_64", "z",
]


def word_fuzz(seed, count, words=RULE_WORDS, max_words=12):
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        length = rng.randint(0, max_words)
        separators = [" ", " ", " ", "  ", "\t", "\n", " , "]
        parts = []
        for index in range(length):
            if index:
                parts.append(rng.choice(separators))
            parts.append(rng.choice(words))
        out.append("".join(parts))
    return out


SYNONYM_INPUTS = SHORT_CORPUS + fuzz_inputs(9101, 15) + word_fuzz(9102, 40) + [
    "new york new york ny",
    "a b c d e",
    "a b c",
    "a b",
    "a",
    "c b a",
    "b c d e a b c",
    "the quick brown fox jumps over the lazy dog end",
    "quick brown fox",
    "wi fi wi fi",
    "x y yy y",
    "jumps",
    "end",
    "a b",
    "Straße STRASSE strasse İstanbul ISTANBUL \U0001D400",
]


def synonym_case(ident, props, files, inputs=SYNONYM_INPUTS, tokenizer="whitespace", before=(), after=()):
    filters = list(before) + [("Synonym", props, files)] + list(after)
    return analyzer(ident, tokenizer, filters=filters, inputs=inputs)


def solr_variants():
    files = {
        "basic.txt": SOLR_BASIC, "multi.txt": SOLR_MULTIWORD, "overlap.txt": SOLR_OVERLAP,
        "escapes.txt": SOLR_ESCAPES, "unicode.txt": SOLR_UNICODE, "corpus.txt": SOLR_CORPUS,
        "dup.txt": DUPLICATES,
    }
    cases = []
    for name, content in files.items():
        stem = name.split(".")[0]
        for suffix, extra in [
            ("", {}),
            ("-ignorecase", {"ignoreCase": "true"}),
            ("-noexpand", {"expand": "false"}),
            ("-ignorecase-noexpand", {"ignoreCase": "TRUE", "expand": "no"}),
        ]:
            props = dict({"synonyms": name}, **extra)
            cases.append(synonym_case("solr-%s%s" % (stem, suffix), props, {name: content}))
    return cases


def tokenizer_variants():
    multi = {"multi.txt": SOLR_MULTIWORD}
    cases = []
    for ident, extra, mark in [
        ("tf-whitespace", {"tokenizerFactory": "whitespace"}, False),
        ("tf-whitespace-cased", {"tokenizerFactory": "WhiteSpace"}, False),
        ("tf-keyword", {"tokenizerFactory": "keyword"}, False),
        ("tf-keyword-ignorecase", {"tokenizerFactory": "keyword", "ignoreCase": "true"}, False),
        ("tf-letter", {"tokenizerFactory": "letter"}, False),
        ("tf-lowercase", {"tokenizerFactory": "lowercase"}, False),
        ("tf-nosuch", {"tokenizerFactory": "nosuch"}, False),
        ("tf-unknown-arg", {"tokenizerFactory": "whitespace", "foo": "bar"}, False),
        ("tf-prefixed-arg", {"tokenizerFactory": "whitespace", "tokenizerFactory.foo": "bar"}, False),
        ("tf-prefixed-version", {"tokenizerFactory": "letter", "tokenizerFactory.luceneMatchVersion": "3.0"}, False),
        ("tf-bad-version", {"tokenizerFactory": "letter", "tokenizerFactory.luceneMatchVersion": "9.9"}, False),
        ("tf-keyword-buffer", {"tokenizerFactory": "keyword", "tokenizerFactory.bufferSize": "10"}, False),
        ("tf-unported", {"tokenizerFactory": "cjk"}, False),
    ]:
        props = dict({"synonyms": "multi.txt"}, **extra)
        case = synonym_case(ident, props, multi)
        cases.append(case.unsupported() if mark else case)
    keyword_rules = {"k.txt": "Hello World => greeting\nthe quick brown fox => qbf\n, x\n"}
    cases.append(synonym_case("tf-keyword-whole-values", {"synonyms": "k.txt", "tokenizerFactory": "keyword"}, keyword_rules,
                              tokenizer="keyword"))
    cases.append(synonym_case("tf-keyword-empty-side", {"synonyms": "e.txt", "tokenizerFactory": "keyword"},
                              {"e.txt": "a =>  \\ \n"}))
    cases.append(synonym_case("tf-letter-eliminated", {"synonyms": "e.txt", "tokenizerFactory": "letter"},
                              {"e.txt": "abc\n123 => x\n"}))
    return cases


def wordnet_variants():
    cases = []
    for ident, extra in [
        ("wordnet", {}),
        ("wordnet-noexpand", {"expand": "false"}),
        ("wordnet-ignorecase", {"ignoreCase": "true"}),
        ("wordnet-class-name", {"format": "org.apache.lucene.analysis.synonym.WordnetSynonymParser"}),
    ]:
        props = dict({"synonyms": "wn.txt", "format": "wordnet"}, **extra)
        cases.append(synonym_case(ident, props, {"wn.txt": WORDNET}))
    bad = [
        ("wordnet-short-line", "s(100000001,1,'woods',n,1,0).\ns(1).\n"),
        ("wordnet-empty-line", "s(100000001,1,'woods',n,1,0).\n\n"),
        ("wordnet-no-quotes", "s(100000001,1,woods,n,1,0).\n"),
        ("wordnet-one-quote", "s(100000001,1,'woods,n,1,0).\n"),
        ("wordnet-empty-word", "s(100000001,1,'',n,1,0).\ns(100000001,2,'x',n,1,0).\n"),
        ("wordnet-blank-word", "s(100000001,1,'woods',n,1,0).\ns(100000001,2,'  ',n,1,0).\n"),
        ("wordnet-single-members", "s(100000001,1,'woods',n,1,0).\ns(100000002,1,'fox',n,1,0).\n"),
        ("wordnet-solr-text", "foo => bar\n"),
    ]
    for ident, content in bad:
        cases.append(synonym_case(ident, {"synonyms": "wn.txt", "format": "wordnet"}, {"wn.txt": content}))
    return cases


def error_variants():
    one = {"s.txt": "foo => bar\n"}
    cases = []
    for ident, props, files in [
        ("missing-synonyms", {}, {}),
        ("unknown-param", {"synonyms": "s.txt", "foo": "bar"}, one),
        ("missing-file", {"synonyms": "nope.txt"}, {}),
        ("classpath-missing", {"synonyms": "org/apache/lucene/analysis/nope.txt"}, {}),
        ("two-files", {"synonyms": "s.txt,m.txt"}, {"s.txt": SOLR_BASIC, "m.txt": SOLR_MULTIWORD}),
        ("two-files-space", {"synonyms": "s.txt, m.txt"}, {"s.txt": SOLR_BASIC, "m.txt": SOLR_MULTIWORD}),
        ("escaped-comma-name", {"synonyms": "a\\,b.txt"}, {"a,b.txt": "foo => bar\n"}),
        ("comma-only", {"synonyms": ","}, {}),
        ("empty-file", {"synonyms": "s.txt"}, {"s.txt": ""}),
        ("comments-only", {"synonyms": "s.txt"}, {"s.txt": "# x\n\n#y\n"}),
        ("two-arrows", {"synonyms": "s.txt"}, {"s.txt": "ok => fine\na => b => c\n"}),
        ("empty-item", {"synonyms": "s.txt"}, {"s.txt": "a, b\nfirst\na,  ,b\n"}),
        ("empty-explicit-side", {"synonyms": "s.txt"}, {"s.txt": "a => \\ \n"}),
        ("bad-utf8", {"synonyms": "s.txt"}, {"s.txt": b"foo => bar\n\xc3\x28\n"}),
        ("bad-utf8-after-error", {"synonyms": "s.txt"}, {"s.txt": b"a => b => c\n\xff\n"}),
        ("truncated-utf8", {"synonyms": "s.txt"}, {"s.txt": b"foo => b\xe2\x82"}),
        ("crlf-lines", {"synonyms": "s.txt"}, {"s.txt": "foo => bar\r\nquick, fast\rx => y\r\na => b => c\r\n"}),
        ("bom-not-stripped", {"synonyms": "s.txt"}, {"s.txt": "﻿foo => bar\nquick => fast\n"}),
        ("format-solr", {"synonyms": "s.txt", "format": "solr"}, one),
        ("format-solr-class", {"synonyms": "s.txt", "format": "org.apache.lucene.analysis.synonym.SolrSynonymParser"}, one),
        ("bad-boolean", {"synonyms": "s.txt", "ignoreCase": "yes", "expand": "TRUE"}, {"s.txt": "Foo => bar\na, b\n"}),
    ]:
        cases.append(synonym_case(ident, props, files))
    for ident, fmt in [("format-unknown", "xml"), ("format-cased", "WordNet")]:
        cases.append(synonym_case(ident, {"synonyms": "s.txt", "format": fmt}, one))
    return cases


def chain_variants():
    cases = []
    files = {"m.txt": SOLR_MULTIWORD + SOLR_OVERLAP}
    cases.append(synonym_case("after-stop", {"synonyms": "m.txt"}, files, before=[("Stop", {}, {})]))
    cases.append(synonym_case("after-lowercase", {"synonyms": "m.txt"}, files, before=[("LowerCase", {}, {})]))
    cases.append(synonym_case("before-stop", {"synonyms": "m.txt"}, files, after=[("Stop", {}, {})]))
    cases.append(synonym_case("twice", {"synonyms": "m.txt"}, files, after=[("Synonym", {"synonyms": "m2.txt"}, {"m2.txt": "x => a b\nab => q\n"})]))
    cases.append(synonym_case("letter-tokens", {"synonyms": "m.txt", "ignoreCase": "true"}, files, tokenizer="letter"))
    cases.append(synonym_case("keyword-tokens", {"synonyms": "k.txt"}, {"k.txt": "Hello World, hw\n"}, tokenizer="keyword"))
    return cases


def slow_variants():
    slow_rules = (
        "# comment\n"
        "foo => bar\n"
        "hello, hi, howdy\n"
        "a b => ab\n"
        "a b c => abc\n"
        "a => aa\n"
        "a => x y\n"
        "b c => bc, cb\n"
        "new york => ny\n"
        "ny => new york\n"
        "Quick => fast, speedy\n"
        "esc\\,aped\\ word => escaped\n"
        "tab\\tword => t\n"
        "x => \n"
        "lazy dog => sleepy hound, dozy mutt\n"
    )
    cases = []
    for version in ["3.0", "LUCENE_33"]:
        for suffix, extra in [("", {}), ("-ignorecase", {"ignoreCase": "true"}), ("-noexpand", {"expand": "false"})]:
            props = dict({"synonyms": "s.txt", "luceneMatchVersion": version}, **extra)
            cases.append(synonym_case("slow-%s%s" % (version, suffix), props, {"s.txt": slow_rules}))
    for ident, props, files in [
        ("slow-format-solr", {"format": "solr"}, {"s.txt": "a => b\n"}),
        ("slow-format-wordnet", {"format": "wordnet"}, {"s.txt": "a => b\n"}),
        ("slow-two-arrows", {}, {"s.txt": "a => b => c\n"}),
        ("slow-arrow-only", {}, {"s.txt": "=>\n"}),
        ("slow-comma-noexpand", {"expand": "false"}, {"s.txt": ",\n"}),
        ("slow-comma-expand", {}, {"s.txt": ",\na => b\n"}),
        ("slow-empty-side", {}, {"s.txt": "a => \\ \nb => c\n"}),
        ("slow-tf-keyword", {"tokenizerFactory": "keyword"}, {"s.txt": "new york => ny\nfoo\\,bar, x\n"}),
        ("slow-tf-whitespace-format", {"tokenizerFactory": "whitespace", "format": "solr"}, {"s.txt": "a => b\n"}),
        ("slow-tf-nosuch", {"tokenizerFactory": "nosuch"}, {"s.txt": "a => b\n"}),
        ("slow-missing-file", {}, {}),
        ("slow-two-files", {}, {"s.txt": "a => b\n", "t.txt": "b => c\n"}),
        ("slow-merge", {}, {"s.txt": "a => x y z\na => p\na => q r\na b => m\na => x y z\n"}),
        ("slow-unknown-param", {"foo": "1"}, {"s.txt": "a => b\n"}),
    ]:
        base = {"synonyms": "s.txt, t.txt" if ident == "slow-two-files" else "s.txt", "luceneMatchVersion": "3.0"}
        cases.append(synonym_case(ident, dict(base, **props), files))
    return cases


def random_solr_rules(rng):
    lines = []
    for _ in range(rng.randint(1, 14)):
        def side(count):
            items = []
            for _ in range(count):
                words = [rng.choice(RULE_WORDS[:30]) for _ in range(rng.choice([1, 1, 1, 2, 2, 3]))]
                items.append(" ".join(words))
            return items
        roll = rng.random()
        if roll < 0.45:
            lines.append("%s => %s" % (", ".join(side(rng.randint(1, 3))), ", ".join(side(rng.randint(1, 3)))))
        elif roll < 0.9:
            lines.append(", ".join(side(rng.randint(2, 4))))
        elif roll < 0.95:
            lines.append("# " + " ".join(side(1)))
        else:
            lines.append("")
    return "\n".join(lines) + "\n"


def random_wordnet_rules(rng):
    lines = []
    for synset in range(rng.randint(1, 8)):
        for member in range(rng.randint(1, 4)):
            word = " ".join(rng.choice(RULE_WORDS[:30]) for _ in range(rng.choice([1, 1, 2])))
            lines.append("s(1%08d,%d,'%s',n,1,0)." % (rng.choice([synset, synset, synset + 1]), member + 1, word))
    return "\n".join(lines) + "\n"


def random_variants():
    rng = random.Random(9150)
    inputs = word_fuzz(9151, 25, words=RULE_WORDS[:30]) + ["a b c d e", "new york new york", "the quick brown fox"]
    cases = []
    for index in range(80):
        props = {"synonyms": "r.txt"}
        wordnet = index % 5 == 4
        if wordnet:
            props["format"] = "wordnet"
        if rng.random() < 0.4:
            props["ignoreCase"] = "true"
        if rng.random() < 0.3:
            props["expand"] = "false"
        if rng.random() < 0.1:
            props["luceneMatchVersion"] = "3.0"
            props.pop("format", None)
            wordnet = False
        content = random_wordnet_rules(rng) if wordnet else random_solr_rules(rng)
        before = [("Stop", {}, {})] if rng.random() < 0.2 else []
        cases.append(synonym_case("random-%02d" % index, props, {"r.txt": content}, inputs=inputs, before=before))
    return cases


def family_synonym_filters():
    return (solr_variants() + tokenizer_variants() + wordnet_variants() + error_variants() + chain_variants()
            + slow_variants() + random_variants())


SHINGLE_INPUTS = SHORT_CORPUS + fuzz_inputs(9201, 15) + word_fuzz(9202, 30) + [
    "a", "a b", "a b c", "the a", "a the", "the", "the the the", "a the b the the c", "x the the the the y",
]


def family_shingle_filters():
    cases = []
    for minimum, maximum in [(2, 2), (2, 3), (3, 3), (2, 4), (3, 5)]:
        for unigrams in ["true", "false"]:
            for if_none in ["false", "true"]:
                props = {"minShingleSize": str(minimum), "maxShingleSize": str(maximum),
                         "outputUnigrams": unigrams, "outputUnigramsIfNoShingles": if_none}
                ident = "shingle-%d-%d-u%s-n%s" % (minimum, maximum, unigrams[0], if_none[0])
                cases.append(analyzer(ident, "whitespace", filters=[("Stop", {}, {}), ("Shingle", props, {})],
                                      inputs=SHINGLE_INPUTS))
    cases.append(analyzer("shingle-default", "whitespace", filters=[("Shingle", {}, {})], inputs=CORPUS))
    for ident, props in [
        ("shingle-separator-empty", {"tokenSeparator": ""}),
        ("shingle-separator-long", {"tokenSeparator": "_-_", "maxShingleSize": "3"}),
        ("shingle-filler-empty", {"fillerToken": ""}),
        ("shingle-filler-word", {"fillerToken": "FILL", "maxShingleSize": "4"}),
        ("shingle-filler-word-no-unigrams", {"fillerToken": "FILL", "maxShingleSize": "3", "outputUnigrams": "false"}),
        ("shingle-filler-separator", {"fillerToken": "", "tokenSeparator": "", "maxShingleSize": "3"}),
    ]:
        cases.append(analyzer(ident, "whitespace", filters=[("Stop", {}, {}), ("Shingle", props, {})], inputs=SHINGLE_INPUTS))
    cases.append(analyzer("shingle-after-synonym", "whitespace",
                          filters=[("Synonym", {"synonyms": "m.txt"}, {"m.txt": SOLR_MULTIWORD}), ("Shingle", {"maxShingleSize": "3"}, {})],
                          inputs=SHINGLE_INPUTS))
    cases.append(analyzer("shingle-keyword", "keyword", filters=[("Shingle", {}, {})], inputs=SHORT_CORPUS))
    rng = random.Random(9250)
    gap_words = RULE_WORDS[:20] + ["the", "of", "and", "a", "is"] * 4
    random_inputs = word_fuzz(9251, 20, words=gap_words)
    for index in range(40):
        minimum = rng.randint(2, 4)
        props = {"minShingleSize": str(minimum), "maxShingleSize": str(minimum + rng.randint(0, 3)),
                 "outputUnigrams": rng.choice(["true", "false"]),
                 "outputUnigramsIfNoShingles": rng.choice(["true", "false"]),
                 "tokenSeparator": rng.choice([" ", "", "+", "·"]),
                 "fillerToken": rng.choice(["_", "", "<>", "\U0001F600"])}
        stop = ("Stop", {"words": "s.txt"}, {"s.txt": "the\nof\nand\na\nis\n"})
        cases.append(analyzer("shingle-random-%02d" % index, "whitespace", filters=[stop, ("Shingle", props, {})],
                              inputs=random_inputs))
    for ident, props in [
        ("shingle-max-1", {"maxShingleSize": "1"}),
        ("shingle-min-1", {"minShingleSize": "1"}),
        ("shingle-min-over-max", {"minShingleSize": "4", "maxShingleSize": "3"}),
        ("shingle-max-nan", {"maxShingleSize": "two"}),
        ("shingle-min-nan", {"minShingleSize": " 2"}),
        ("shingle-unknown", {"foo": "bar"}),
        ("shingle-negative", {"maxShingleSize": "-3"}),
    ]:
        cases.append(analyzer(ident, "whitespace", filters=[("Shingle", props, {})], inputs=["a b c"]))
    return cases


COMMON_FILE = "# common words\nthe\nof\nA\nand\n\nIs\n"
COMMON_SNOWBALL = "the | article\nof and | conj\nIs\n"
COMMON_INPUTS = SHORT_CORPUS + fuzz_inputs(9301, 15) + word_fuzz(9302, 40) + [
    "the", "the the", "of the", "the quick", "quick the", "a b c the d of e", "The Of THE of", "is the a of",
    "end of the line", "THE QUICK", "x the y the z",
]


def family_common_grams_filters():
    cases = []
    variants = [
        ("default", {}, {}),
        ("default-ignorecase", {"ignoreCase": "true"}, {}),
        ("file", {"words": "c.txt"}, {"c.txt": COMMON_FILE}),
        ("file-ignorecase", {"words": "c.txt", "ignoreCase": "true"}, {"c.txt": COMMON_FILE}),
        ("snowball", {"words": "c.txt", "format": "Snowball"}, {"c.txt": COMMON_SNOWBALL}),
        ("other-format", {"words": "c.txt", "format": "whatever"}, {"c.txt": COMMON_FILE}),
        ("format-without-words", {"format": "snowball"}, {}),
        ("comma-words", {"words": ","}, {}),
        ("missing-file", {"words": "nope.txt"}, {}),
        ("bad-utf8", {"words": "c.txt"}, {"c.txt": b"the\n\xff\n"}),
        ("unknown-param", {"foo": "1"}, {}),
        ("version-30", {"words": "c.txt", "ignoreCase": "true", "luceneMatchVersion": "3.0"}, {"c.txt": COMMON_FILE}),
    ]
    for name in ["CommonGrams", "CommonGramsQuery"]:
        for ident, props, files in variants:
            cases.append(analyzer("%s-%s" % (name.lower(), ident), "whitespace", filters=[(name, props, files)],
                                  inputs=COMMON_INPUTS))
        cases.append(analyzer("%s-after-stop" % name.lower(), "whitespace",
                              filters=[("Stop", {"words": "s.txt"}, {"s.txt": "of\n"}), (name, {}, {})], inputs=COMMON_INPUTS))
        cases.append(analyzer("%s-letter" % name.lower(), "letter", filters=[("LowerCase", {}, {}), (name, {}, {})],
                              inputs=COMMON_INPUTS))
    cases.append(analyzer("commongrams-then-query", "whitespace",
                          filters=[("CommonGrams", {}, {}), ("CommonGramsQuery", {}, {})], inputs=COMMON_INPUTS))
    return cases


FAMILIES = {
    "synonym-filters": family_synonym_filters,
    "shingle-filters": family_shingle_filters,
    "common-grams-filters": family_common_grams_filters,
}
