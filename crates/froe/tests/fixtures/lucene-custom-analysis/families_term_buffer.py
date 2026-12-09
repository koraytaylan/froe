"""The term attribute's buffer: ChineseFilter reads buffer()[0] of an empty
term, which is whatever the field's chain wrote there last (the chain is
reused across a field's values). Chains that empty terms in many ways, with
ChineseFilter after them, over values whose terms start with Lo letters and
with others."""
import random

from make_cases import analyzer

WORDS = [
    "", " ", "  ", "中", "中文", "文a", "a中", "l'中", "l'", "d'", "中-文",
    "a-b", "x y", "中 文", "ab", "AB", "the", "中" * 12, "\U00020000", "\ud800", "ア",
    "ｱ", "α", "1", "-", "--", "'", "中'", "กา", "a,中,,b", ",,", "中a文b",
    "x" * 300, "中" + "y" * 300, "Wi-Fi", "PowerShot", "中中", "a a", "中 中",
]

EMPTIERS = [
    ("PatternReplace", {"pattern": "^.*$", "replacement": ""}),
    ("PatternReplace", {"pattern": "[a-z]", "replacement": ""}),
    ("PatternReplace", {"pattern": "中", "replacement": ""}),
    ("PatternReplace", {"pattern": "中", "replacement": "", "replace": "first"}),
    ("Trim", {}),
    ("Elision", {}),
    ("PatternReplace", {"pattern": "'", "replacement": ""}),
]

OTHERS = [
    ("WordDelimiter", {"generateWordParts": "1", "catenateAll": "1", "preserveOriginal": "1"}),
    ("WordDelimiter", {"generateWordParts": "1", "generateNumberParts": "1", "splitOnCaseChange": "1"}),
    ("Synonym", {"synonyms": "syn.txt"}),
    ("Synonym", {"synonyms": "syn.txt", "expand": "false"}),
    ("Shingle", {}),
    ("Shingle", {"minShingleSize": "2", "maxShingleSize": "3", "outputUnigrams": "false"}),
    ("Shingle", {"tokenSeparator": "", "fillerToken": "中"}),
    ("CommonGrams", {"words": "common.txt"}),
    ("ReverseString", {}),
    ("LowerCase", {}),
    ("KeywordRepeat", {}),
    ("RemoveDuplicates", {}),
    ("HyphenatedWords", {}),
    ("LimitTokenCount", {"maxTokenCount": "3"}),
    ("Length", {"min": "2", "max": "4"}),
    ("Stop", {"words": "stop.txt"}),
    ("PatternCaptureGroup", {"pattern": "(中*)(a*)", "preserve_original": "false"}),
    ("PatternCaptureGroup", {"pattern": "(x)|(中)", "preserve_original": "true"}),
    ("ASCIIFolding", {}),
    ("CJKBigram", {}),
    ("CJKWidth", {}),
    ("EdgeNGram", {"minGramSize": "1", "maxGramSize": "2"}),
    ("NGram", {"minGramSize": "1", "maxGramSize": "2"}),
    ("Chinese", {}),
]

FILES = {
    "Synonym": {"syn.txt": "x y => 中 z\nab, 文\nl' => 中\n中 => q\n"},
    "CommonGrams": {"common.txt": "the\n中\na\n"},
    "Stop": {"stop.txt": "中\nab\n中文\n"},
}

TOKENIZERS = [("keyword", {}), ("whitespace", {}), ("standard", {"maxTokenLength": "3"}),
              ("pattern", {"pattern": ","}), ("cjk", {}), ("letter", {})]


def stage(name, props):
    return (name, dict(props), dict(FILES.get(name, {})))


def inputs_from(rng, count):
    out = []
    for _ in range(count):
        roll = rng.random()
        if roll < 0.3:
            out.append("")
        elif roll < 0.7:
            out.append(rng.choice(WORDS))
        else:
            out.append(" ".join(rng.choice(WORDS) for _ in range(rng.randint(1, 4))))
    return out


def family_term_buffer():
    cases = []
    sequence = ["", "中", "", "ab", "", "中文", "", "  ", "", "a中", "", "文a", ""]
    for index, (name, props) in enumerate(EMPTIERS):
        for tokenizer, tokenizer_props in TOKENIZERS:
            cases.append(analyzer("emptier-%d-%s" % (index, tokenizer), tokenizer, tokenizer_props,
                                  filters=[stage(name, props), stage("Chinese", {})],
                                  inputs=sequence + WORDS + WORDS[::-1]))
    for index, (name, props) in enumerate(OTHERS):
        for emptier in range(len(EMPTIERS)):
            before = [stage(*EMPTIERS[emptier]), stage(name, props), stage("Chinese", {})]
            after = [stage(name, props), stage(*EMPTIERS[emptier]), stage("Chinese", {})]
            cases.append(analyzer("before-%d-%d" % (index, emptier), "keyword", filters=before,
                                  inputs=sequence + WORDS))
            cases.append(analyzer("after-%d-%d" % (index, emptier), "whitespace", filters=after,
                                  inputs=sequence + WORDS))
    rng = random.Random(7707)
    for index in range(160):
        tokenizer, tokenizer_props = rng.choice(TOKENIZERS)
        chain = [stage(*rng.choice(OTHERS)) for _ in range(rng.randint(0, 2))]
        chain.insert(rng.randint(0, len(chain)), stage(*rng.choice(EMPTIERS)))
        chain += [stage(*rng.choice(OTHERS)) for _ in range(rng.randint(0, 2))]
        chain.append(stage("Chinese", {}))
        cases.append(analyzer("random-%d" % index, tokenizer, tokenizer_props, filters=chain,
                              inputs=inputs_from(rng, 40)))
    return cases


FAMILIES = {"term-buffer": family_term_buffer}
