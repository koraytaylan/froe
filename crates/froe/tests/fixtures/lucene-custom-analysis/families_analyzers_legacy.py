"""Family for FrenchAnalyzer and DutchAnalyzer before 3.1: the deprecated FrenchStemFilter and
DutchStemFilter (with DutchAnalyzer's default stem dictionary) after the 3.0 standard chain."""
import random

from gen_sigma_inputs import piece
from make_cases import CORPUS, Case, fuzz_inputs

FRENCH = "org.apache.lucene.analysis.fr.FrenchAnalyzer"
DUTCH = "org.apache.lucene.analysis.nl.DutchAnalyzer"
OLD_VERSIONS = ["3.0", "LUCENE_30"]
STOPWORDS = "le\n la \n\n# pas un commentaire\nDe\nété\nhet\n"

FRENCH_STEMS = [
    "nation", "rapid", "heur", "chev", "march", "fin", "gu", "mang", "parl", "fleur", "réal", "activ", "posit",
    "bon", "ann", "bel", "pay", "yeu", "qua", "croy", "aim", "port", "ab", "ea", "ou", "i", "y", "tranqu",
    "boulang", "éval", "rais", "jou", "ouvr", "cré", "fall", "cré", "naï", "aigu", "ambigu", "noë", "cèd",
    "élèv", "proj", "mét", "lingu", "consci", "jouiss", "obé", "fai", "voy", "envoy", "paie", "pai", "abs",
]
FRENCH_SUFFIXES = [
    "", "s", "e", "es", "ances", "iqUes", "iques", "ismes", "ables", "istes", "ance", "ique", "isme", "able",
    "iste", "logies", "logie", "usions", "utions", "usion", "ution", "ences", "ence", "atrices", "ateurs",
    "ations", "atrice", "ateur", "ation", "ication", "icateur", "ements", "ement", "eusement", "ativement",
    "ivement", "ablement", "iquement", "issements", "issement", "ités", "ité", "abilité", "icité", "ivité",
    "ifs", "ives", "if", "ive", "icatif", "ative", "eaux", "aux", "euses", "euse", "eux", "amment", "emment",
    "ments", "ment", "îmes", "îtes", "iraient", "irait", "irais", "irai", "iras", "ira", "irent", "iriez",
    "irez", "irions", "irons", "iront", "issaient", "issais", "issantes", "issante", "issants", "issant",
    "issait", "issions", "issons", "issiez", "issez", "issent", "isses", "isse", "ir", "is", "ît", "it",
    "ies", "ie", "i", "eraient", "erais", "erait", "erai", "eras", "erions", "eriez", "erons", "eront",
    "erez", "èrent", "era", "ées", "iez", "ée", "és", "er", "ez", "é", "assions", "assiez", "assent",
    "asses", "asse", "aient", "antes", "ante", "âmes", "âtes", "ants", "ant", "ait", "aît", "ais", "ât",
    "as", "ai", "a", "ions", "ion", "sion", "tion", "ière", "ier", "ë", "uë", "enne", "onne", "ette",
    "elle", "eille", "ç", "y", "ys", "ès", "èt", "éd", "èrt", "us", "os", "is", "ss", "qu", "que",
]
DUTCH_STEMS = [
    "kind", "fiets", "bromfiets", "ei", "huis", "boom", "maan", "brood", "loop", "kat", "bed", "man",
    "lam", "staf", "gem", "zeg", "lief", "vrij", "mooi", "baai", "kooi", "draai", "y", "yoga", "ij",
    "krab", "mens", "zus", "hand", "ding", "werk", "vlieg", "aard", "ëe", "ïe", "café", "naïef", "ruïne",
    "überg", "oöl", "aä", "ál", "ík", "óp", "úr", "zè", "lèr", "kenn", "lett", "kamm",
]
DUTCH_SUFFIXES = [
    "", "en", "ene", "s", "se", "e", "heden", "heid", "end", "ing", "ig", "lijk", "baar", "bar", "ingen",
    "igheid", "elijk", "eend", "eing", "igend", "iging", "ligheid", "lijkheid", "baarheid", "erij",
    "tje", "tjes", "je", "jes", "pje", "etje", "ste", "der", "ers", "eren", "ere", "ses", "jen", "jse",
    "ie", "ies", "ië", "iën", "yen", "ye", "ken", "tten", "dden", "nnen", "mmen", "ffen", "kken",
    "chheid", "heidend", "hedenen", "ingig", "ende", "endig", "bare", "lijke", "isch", "ische",
]
SIGMA = [
    "ΟΔΟΣ ΟΔΟΣ1 Σ ΣΑ ΑΣ ΑΣΑ Σ1 1Σ ΑΣ'Β Α.Σ. ΑΣ-Β ΑΣ&Β ΑΣ@Β ΑΣ_Β ΑΣ.Β ΑΣ/2",
    "ΑΣ́ Σ́Α ΑΣΣ ΣΣ ΑΣͅ ʰΣ Σʰ ⅠΣ ΑΣⅠ ΑΣ中 中Σ ΑΣก ΑΣカ ΣΑΣ ΑΣβ",
    "İ İSTANBUL İzmir aİ ǅemal ǄEMAL ǆemal ᾈθ ΣΤΑΣΙΣ Σοφία",
]


def words(stems, suffixes, seed, count, width):
    rng = random.Random(seed)
    combined = [stem + suffix for stem in stems for suffix in suffixes]
    rng.shuffle(combined)
    variants = []
    for index, word in enumerate(combined):
        roll = index % 7
        if roll == 3:
            word = word[:1].upper() + word[1:]
        elif roll == 5:
            word = word.upper()
        variants.append(word)
    out = []
    for start in range(0, min(len(variants), count * width), width):
        out.append(" ".join(variants[start:start + width]))
    return out


FRENCH_TEXT = [
    "L'enfant d'aujourd'hui jusqu'à l'école les chevaux mangèrent qu'il",
    "Les Nations Unies réaffirment leur foi dans les droits fondamentaux de l'homme, la dignité et la valeur",
    "AUJOURD'HUI C'EST L'ÉTÉ. Elle a dit: «Bonjour!» puis elle est partie vers Paris-Nord à 10h30.",
    "jusqu'au M. Dupont-Durand, S.N.C.F. et l'O.N.U. (www.exemple.fr, x@y.fr) 3,14 1.000.000 AT&T",
    "Quelques yeux, quoique tranquilles, guérissent; aiguë, ambiguë, Noël, naïveté, cède, élève.",
    "aaa ee y yy Yeux YEUX Ya qU qu QUE Que uu ii IIi oïo aïe ouïe ïa",
]
DUTCH_TEXT = [
    "De kinderen spelen in de tuinen met fietsen en eieren bromfiets kind",
    "Alle mensen worden vrij en gelijk in waardigheid en rechten geboren. Zij zijn begiftigd met verstand",
    "HET HUIS VAN DE BURGEMEESTER. Kinderen's fietsen, café's en ruïnes; naïeve ideeën, België.",
    "Fiets FIETS fiets Kind KIND kind Ei EI ei Bromfiets bromfietsen kinderen eieren",
    "j.a.n. NS.nl info@ns.nl 3,14 Rijksmuseum-Amsterdam A&O 's-Hertogenbosch",
    "yoyo Yoyo ij IJ ija yi iy aia aya ëë öö äää heden hedenheden gem gemen agemen",
]


def legacy_inputs(language, seed):
    if language == "fr":
        texts = FRENCH_TEXT + words(FRENCH_STEMS, FRENCH_SUFFIXES, seed, 80, 25)
    else:
        texts = DUTCH_TEXT + words(DUTCH_STEMS, DUTCH_SUFFIXES, seed, 80, 25)
    short = [text for text in CORPUS if len(text) < 300]
    return texts + SIGMA + short + fuzz_inputs(seed, 30, 50)


def fuzz_sigma(seed, count):
    """Texts of capital sigmas among the pieces gen_sigma_inputs.py draws from."""
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        words = []
        for _ in range(rng.randint(1, 6)):
            before = "".join(piece(rng) for _ in range(rng.randint(0, 4)))
            after = "".join(piece(rng) for _ in range(rng.randint(0, 4)))
            words.append(before + "Σ" + after)
        out.append(" ".join(words))
    return out


def legacy_case(ident, name, version, stopwords=None, inputs=("x",)):
    case = Case(ident).prop(".", "class", name).prop(".", "luceneMatchVersion", version)
    if stopwords is not None:
        case.data("stopwords", stopwords)
    return case.inputs(list(inputs))


def family_analyzers_legacy():
    cases = []
    for name, language, seed in ((FRENCH, "fr", 7101), (DUTCH, "nl", 7201)):
        short = name.rsplit(".", 1)[-1]
        inputs = legacy_inputs(language, seed)
        for version in OLD_VERSIONS:
            cases.append(legacy_case("%s-%s" % (short, version), name, version, inputs=inputs))
            cases.append(legacy_case("%s-stopwords-%s" % (short, version), name, version, STOPWORDS, inputs))
        cases.append(legacy_case("%s-empty-stopwords" % short, name, "3.0", "", inputs[:12]))
    sigma = ["ΑΣ1,5 ΑΣ1.5Β ΑΣ.1 ΑΣ'1 1.ΑΣ ΑΣ1/Β ΑΣ-1Β ΑΣ\"Β ΑΣ.Β1 Α1Σ ΑΣ1Β Σ1Β 1Σ1 ΑΣ_1 ΑΣ1_Β",
             "ΑΣ_Β1 ΑΣ-Β1 ΑΣ/Β1 ΑΣ.Β1 ΑΣ,Β1 ΑΣ1,Β ΑΣ1.Β ΑΣ1-Β 1Σ.Β ΑΣ'Β1 Β1_ΑΣ Β1-ΑΣ Α_ΣΒ1 ΑΣ1_2Β ΑΣ1-2Β ΑΣ1/2Β",
             "Α.Σ.Β. ΑΣ.ΒΣ ΣΑ'ΒΣ ΑΣ@Β.ΓΣ ΑΣ&ΒΣ ΑΣ.ΒΣ.ΓΣ Β-ΑΣ-1 ΑΣ1-2 ΑΣ1,2",
             "ΑΣ́Β ΑΣัΒ ΑΣ‍Β ΑΣ­Β ΆΣ ΑΣ中Β ΑΣกΒ กΣ ΑกΣ ΑΣカΒ ΑΣあ ΑΣ한Β ΑΣःΒ",
             "ΑΣ\U0001d400 \U0001d400Σ ΑΣ\U00010428 \U00010400Σ ΑΣ\U00020000Β ΑΣ\ud800Β ΑΣ\udc00 \udbffΣ ΑΣ١Β ΑΣ๑Β",
             "ΑΣⅠ ⅰΣ ΑΣⒶ ʰΣ ªΣ ΑΣª ΑΣⁱ ΑΣͅΒ ΑΣ’Β ΑΣ‧Β ΑΣ٫Β ΑΣ² ΑΣ½Β ΑΣ１Β"]
    sigma += fuzz_sigma(7401, 60)
    cases.append(legacy_case("DutchAnalyzer-sigma", DUTCH, "3.0", inputs=sigma))
    return cases


FAMILIES = {"analyzers-legacy": family_analyzers_legacy}
