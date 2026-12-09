"""Families for the compound-word filters and the word delimiter filter."""
import random

from make_cases import CORPUS, VERSIONS, Case, analyzer, fuzz_inputs

HYPHENATION = "org/apache/lucene/analysis/compound/hyphenation/hyphenation.dtd"


def grammar(classes, patterns, exceptions=None, hyphen_char=None, doctype=True, extra=""):
    """A FOP-style hyphenation grammar."""
    out = ['<?xml version="1.0" encoding="utf-8"?>\n']
    if doctype:
        out.append('<!DOCTYPE hyphenation-info SYSTEM "hyphenation.dtd">\n')
    out.append("<hyphenation-info>\n")
    if hyphen_char is not None:
        out.append('<hyphen-char value="%s"/>\n' % hyphen_char)
    out.append('<hyphen-min before="2" after="2"/>\n')
    out.append("<classes>\n%s\n</classes>\n" % classes)
    if exceptions is not None:
        out.append("<exceptions>\n%s\n</exceptions>\n" % exceptions)
    out.append("<patterns>\n%s\n</patterns>\n" % patterns)
    out.append(extra)
    out.append("</hyphenation-info>\n")
    return "".join(out)


LATIN_CLASSES = "aA bB cC dD eE fF gG hH iI jJ kK lL mM nN oO pP qQ rR sS tT uU vV wW xX yY zZ äÄ öÖ üÜ ß åÅ éÉ"
GERMAN_PATTERNS = """.ab1 .an1 .auf1 .aus1 .be1 .ein1 .ge1 .ver1 .vor1 .zu1
1ba 1be 1bi 1bo 1bu 1ca 1ce 1da 1de 1di 1do 1du 1fa 1fe 1fi 1fo 1fu 1ga 1ge 1gi 1go
1gu 1ha 1he 1hi 1ho 1hu 1ka 1ke 1ki 1ko 1ku 1la 1le 1li 1lo 1lu 1ma 1me 1mi 1mo 1mu
1na 1ne 1ni 1no 1nu 1pa 1pe 1pi 1po 1pu 1ra 1re 1ri 1ro 1ru 1sa 1se 1si 1so 1su
1ta 1te 1ti 1to 1tu 1wa 1we 1wi 1wo 1wu 1za 1ze 1zi 1zo 1zu 1sch 1st 2ch 2ck c2k
n1g n1d n1k n1t r1b r1d r1g r1k r1m r1n r1s r1t l1b l1d l1g l1k l1m l1t s1s t1t
f1f m1m n1n l1l r1r p1p 1ä 1ö 1ü a1u e1i i1e 4b. 4d. 4g. 4k. 4t. 4n.
haus1 bahn1 hof1 schiff1 fahrt1 kapitän1 dampf1 ge2s 3ung. 2keit 2heit 7lich 8bar 9sam e8r i9g"""
GERMAN_DICTIONARY = "Donau\ndampf\nschiff\nfahrt\nkapitän\nhaus\nbahn\nhof\nhaupt\nrind\nfleisch\netikett\nierung\nauf\ngabe\nueber\nwachung\nauto\nversicherung\nlast\nkraft\nwagen\nfahrer\n"
DUTCH_DICTIONARY = "fiets\nbel\nwiel\nrijwiel\nbanden\nband\nplak\nwinkel\nhuis\nschoen\ndoos\nziek\nhuisarts\narts\n"
SWEDISH_DICTIONARY = "sjuk\nhus\nsjukhus\nläkare\nbil\nförsäkring\nbolag\njärn\nväg\nstation\nkök\n"

COMPOUND_INPUTS = [
    "Donaudampfschiff Donaudampfschifffahrtskapitän Rindfleischetikettierung",
    "Hauptbahnhof Haushof Aufgabe Überwachung Autoversicherung Lastkraftwagenfahrer",
    "fietsbel rijwielbanden plakwinkel ziekenhuis schoendoos huisarts",
    "sjukhusläkare bilförsäkringsbolag järnvägsstation kök",
    "short a ab abc abcd abcde DONAUDAMPF donaudampf",
    "haus-bahn hof.bahn ..hausbahn hausbahn.. 3hausbahn haus3bahn",
    "",
]


def dictionary_family():
    cases = []
    fuzz = fuzz_inputs(7301, 25)
    inputs = COMPOUND_INPUTS + CORPUS + fuzz
    dict_files = {"de.txt": GERMAN_DICTIONARY, "nl.txt": DUTCH_DICTIONARY, "sv.txt": SWEDISH_DICTIONARY}
    variants = [
        ("de", {"dictionary": "de.txt"}),
        ("de-not-longest", {"dictionary": "de.txt", "onlyLongestMatch": "false"}),
        ("all", {"dictionary": "de.txt,nl.txt,sv.txt"}),
        ("all-not-longest", {"dictionary": "de.txt, nl.txt , sv.txt", "onlyLongestMatch": "false"}),
        ("sizes-small", {"dictionary": "de.txt,nl.txt", "minWordSize": "3", "minSubwordSize": "1", "maxSubwordSize": "4", "onlyLongestMatch": "false"}),
        ("sizes-zero", {"dictionary": "de.txt", "minWordSize": "0", "minSubwordSize": "0", "maxSubwordSize": "0"}),
        ("sizes-large", {"dictionary": "de.txt", "minWordSize": "20", "maxSubwordSize": "100"}),
        ("min-over-max", {"dictionary": "de.txt", "minSubwordSize": "8", "maxSubwordSize": "3", "onlyLongestMatch": "false"}),
        ("negative-min-word", {"dictionary": "de.txt", "minWordSize": "-1"}),
        ("negative-min-subword", {"dictionary": "de.txt", "minSubwordSize": "-2"}),
        ("negative-max-subword", {"dictionary": "de.txt", "maxSubwordSize": "-3"}),
        ("bad-int", {"dictionary": "de.txt", "minWordSize": "five"}),
        ("bad-int-spaces", {"dictionary": "de.txt", "maxSubwordSize": " 5"}),
        ("bool-odd", {"dictionary": "de.txt", "onlyLongestMatch": "yes"}),
        ("no-dictionary", {}),
        ("empty-dictionary-names", {"dictionary": ","}),
        ("missing-dictionary", {"dictionary": "missing.txt"}),
        ("classpath-dictionary", {"dictionary": "org/apache/lucene/analysis/fa/stopwords.txt", "minSubwordSize": "1"}),
        ("unknown-param", {"dictionary": "de.txt", "foo": "bar"}),
        ("empty-file", {"dictionary": "empty.txt"}),
    ]
    files = dict(dict_files)
    files["empty.txt"] = "# nothing\n\n"
    for version in VERSIONS:
        for ident, props in variants[:4]:
            p = dict(props)
            p["luceneMatchVersion"] = version
            cases.append(analyzer("dict-%s-%s" % (ident, version), "whitespace", filters=[("DictionaryCompoundWord", p, files)], inputs=inputs))
    for ident, props in variants[4:]:
        cases.append(analyzer("dict-%s" % ident, "whitespace", filters=[("DictionaryCompoundWord", props, files)], inputs=inputs))
    # Offsets that do not match the term (pre-4.4 offset arithmetic).
    for version in ["4.3", "LUCENE_44"]:
        props = {"dictionary": "de.txt", "luceneMatchVersion": version, "onlyLongestMatch": "false"}
        cases.append(analyzer("dict-after-lowercase-%s" % version, "whitespace",
                              filters=[("LowerCase", {}, {}), ("DictionaryCompoundWord", props, files)], inputs=inputs))
        cases.append(analyzer("dict-twice-%s" % version, "whitespace",
                              filters=[("DictionaryCompoundWord", props, files), ("DictionaryCompoundWord", props, files)], inputs=inputs))
        cases.append(analyzer("dict-after-wdf-%s" % version, "whitespace",
                              filters=[("WordDelimiter", {"catenateAll": "1", "preserveOriginal": "1"}, {}), ("DictionaryCompoundWord", props, files)], inputs=inputs))
    cases.append(analyzer("dict-keyword", "keyword", filters=[("DictionaryCompoundWord", {"dictionary": "de.txt", "onlyLongestMatch": "false", "luceneMatchVersion": "4.3"}, files)], inputs=inputs))
    cases.append(analyzer("dict-letter", "letter", filters=[("DictionaryCompoundWord", {"dictionary": "de.txt,nl.txt"}, files)], inputs=inputs))
    return cases


def hyphenation_cases_for(ident, hyph, props, files, inputs, tokenizer="whitespace", extra_filters=()):
    p = {"hyphenator": "hyph.xml"}
    p.update(props)
    f = dict(files)
    if hyph is not None:
        f["hyph.xml"] = hyph
    return analyzer(ident, tokenizer, filters=list(extra_filters) + [("HyphenationCompoundWord", p, f)], inputs=inputs)


GERMAN_GRAMMAR = grammar(LATIN_CLASSES, GERMAN_PATTERNS,
                         exceptions="Donau-dampf-schiff Haupt-bahn-hof ka<hyphen pre=\"-\" no=\"x\" post=\"\"/>pi-tän Rind-fleisch ver-si-che-rung",
                         hyphen_char="-")


def hyphenation_family():
    cases = []
    fuzz = fuzz_inputs(7302, 25)
    inputs = COMPOUND_INPUTS + CORPUS + fuzz
    files = {"de.txt": GERMAN_DICTIONARY, "nl.txt": DUTCH_DICTIONARY}
    for version in VERSIONS:
        cases.append(hyphenation_cases_for("hyph-de-dict-%s" % version, GERMAN_GRAMMAR, {"dictionary": "de.txt", "luceneMatchVersion": version}, files, inputs))
        cases.append(hyphenation_cases_for("hyph-de-nodict-%s" % version, GERMAN_GRAMMAR, {"luceneMatchVersion": version}, files, inputs))
    variants = [
        ("longest", {"dictionary": "de.txt", "onlyLongestMatch": "true"}),
        ("nodict-longest", {"onlyLongestMatch": "true"}),
        ("sizes", {"dictionary": "de.txt,nl.txt", "minWordSize": "3", "minSubwordSize": "1", "maxSubwordSize": "6"}),
        ("sizes-zero", {"minWordSize": "0", "minSubwordSize": "0", "maxSubwordSize": "0"}),
        ("sizes-zero-min", {"minSubwordSize": "0", "dictionary": "de.txt"}),
        ("sizes-large", {"maxSubwordSize": "40"}),
        ("negative", {"minSubwordSize": "-1"}),
        ("bad-int", {"maxSubwordSize": "x"}),
        ("unknown-param", {"other": "1"}),
        ("encoding-utf8", {"encoding": "UTF-8"}),
        ("encoding-latin1", {"encoding": "ISO-8859-1"}),
        ("empty-dict-names", {"dictionary": ","}),
        ("missing-dict", {"dictionary": "nope.txt"}),
    ]
    for ident, props in variants:
        cases.append(hyphenation_cases_for("hyph-%s" % ident, GERMAN_GRAMMAR, props, files, inputs))
    cases.append(analyzer("hyph-no-hyphenator", "whitespace", filters=[("HyphenationCompoundWord", {}, {})], inputs=["x"]))
    cases.append(hyphenation_cases_for("hyph-missing-file", None, {}, files, ["x"]))
    cases.append(hyphenation_cases_for("hyph-the-dtd", None, {"hyphenator": HYPHENATION}, files, ["x"]))
    for version in ["4.3", "4.4"]:
        cases.append(hyphenation_cases_for("hyph-after-lowercase-%s" % version, GERMAN_GRAMMAR, {"luceneMatchVersion": version}, files, inputs,
                                           extra_filters=[("LowerCase", {}, {})]))
    cases.append(hyphenation_cases_for("hyph-keyword", GERMAN_GRAMMAR, {"dictionary": "de.txt"}, files, inputs, tokenizer="keyword"))
    return cases


def grammar_family():
    """Self-written grammars exercising PatternParser, HyphenationTree and TernaryTree."""
    cases = []
    rng = random.Random(7303)
    inputs = COMPOUND_INPUTS + CORPUS[:12] + fuzz_inputs(7304, 15)
    grammars = {
        "minimal": grammar("a b c d e", "a1b b1c c1d"),
        "no-doctype": grammar(LATIN_CLASSES, GERMAN_PATTERNS, doctype=False),
        "classes-equivalent": grammar("aAáà bB cC dD eEéè fF gG hH iI lL nN oO rR sS tT uU", "1ba 1ca a1n e1r 1te 1la i2t"),
        "odd-digits": grammar(LATIN_CLASSES, "a7b a8c a9d e1f 1g7 h9i 3j4k5l6 .m7 n8. 0o1p2q3"),
        "digits-adjacent": grammar(LATIN_CLASSES, "a12b c345d 9e9 .1a1. 77x 88y99"),
        "unicode-digits": grammar(LATIN_CLASSES, "a٣b c١d e５f g๓h"),
        "exceptions-only": grammar(LATIN_CLASSES, "", exceptions="haus-bahn-hof auto-ver-si-che-rung --dop-pel-- a-b"),
        "exceptions-hyphen-char": grammar(LATIN_CLASSES, "1ba", exceptions="haus+bahn+hof auto=ver", hyphen_char="+"),
        "exceptions-hyphen-char-long": grammar(LATIN_CLASSES, "1ba", exceptions="haus-bahn-hof", hyphen_char="ab"),
        "exceptions-hyphen-element": grammar(LATIN_CLASSES, "1ba",
                                             exceptions='haus<hyphen/>bahn<hyphen pre="-"/>hof auto<hyphen no="xy"/>ver <hyphen/>lead trail<hyphen/> mid<hyphen/> dle'),
        "exceptions-mapped": grammar("aA bB cC dD eE fF gG hH iI jJ kK lL mM nN oO pP qQ rR sS tT uU vV wW xX yY zZ",
                                     "", exceptions="Haus-Bahn-Hof haus-bahn hAUS-x"),
        "classes-twice": grammar(LATIN_CLASSES, "1ba", extra="<classes>øØ æÆ</classes>\n"),
        "patterns-twice": grammar(LATIN_CLASSES, "1ba", extra="<patterns>1ha 1fe</patterns>\n"),
        "pattern-repeated": grammar(LATIN_CLASSES, "1ba 3ba 1ba b1a 2ba"),
        "whitespace-kinds": grammar("a b　c\u0085d e f", "a1b b1c c1d\td1e\re1f"),
        "cdata": grammar(LATIN_CLASSES, "<![CDATA[1ba 1be]]> 1bi<![CDATA[ 1bo]]>1bu<![CDATA[]]>"),
        "comments-pis": grammar(LATIN_CLASSES, "1ba<!-- c -->1be <?pi x?>1bi 1b<!--x-->o"),
        "entities": grammar("a b c d e f g h i &#x6A; k l m n o p q r s t u v w x y z", "1b&#97; 1b&amp;e &lt;1ba &#x31;bi 1b&#111;"),
        "internal-entity": '<?xml version="1.0"?>\n<!DOCTYPE hyphenation-info [\n<!ENTITY pats "1ba 1be 1bi">\n<!ENTITY cls "a b e i">\n<!ATTLIST hyphen pre CDATA "+">\n]>\n<hyphenation-info><classes>&cls;</classes><exceptions>ab<hyphen/>ba</exceptions><patterns>&pats; 1ab</patterns></hyphenation-info>\n',
        "namespaces": '<?xml version="1.0"?>\n<h:hyphenation-info xmlns:h="urn:x" xmlns="urn:y"><h:classes>a b c</h:classes><patterns>a1b b1c</patterns><x:exceptions xmlns:x="urn:z">a-b-c</x:exceptions></h:hyphenation-info>\n',
        "no-xml-decl": "<hyphenation-info><classes>a b c</classes><patterns>a1b b1c</patterns></hyphenation-info>",
        "unknown-elements": grammar(LATIN_CLASSES, "1ba", extra="<foo>1be bar</foo><patterns>1bi<x>1bo</x> 1bu</patterns>\n"),
        "nested-in-classes": "<hyphenation-info><classes>a b<x/>c d</classes><patterns>a1b<y>c1d</y>b1c</patterns></hyphenation-info>",
        "empty": "<hyphenation-info/>",
        "bom-utf8": "﻿" + grammar("a b c d", "a1b c1d"),
        "large": grammar(LATIN_CLASSES, " ".join(
            "".join(rng.choice("abcdefghiklmnoprstu") + (str(rng.randint(0, 9)) if rng.random() < 0.4 else "") for _ in range(rng.randint(1, 6)))
            for _ in range(4000))),
        "long-pattern": grammar("a b c", "a1b" * 800),
        "hyphen-in-patterns": grammar("a b c", '1ab<hyphen pre="x"/>c1a', ),
        "standalone": '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><hyphenation-info><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>',
        "xml11": '<?xml version="1.1"?><hyphenation-info><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>',
        "public-id": '<?xml version="1.0"?><!DOCTYPE hyphenation-info PUBLIC "hyphenation-info" "whatever.dtd"><hyphenation-info><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>',
        "dtd-uppercase": '<?xml version="1.0"?><!DOCTYPE hyphenation-info SYSTEM "dir/HYPHENATION.DTD"><hyphenation-info><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>',
        "dtd-url": '<?xml version="1.0"?><!DOCTYPE hyphenation-info SYSTEM "http://example.invalid/hyphenationXdtd"><hyphenation-info><classes>a b</classes><patterns>a1b</patterns></hyphenation-info>',
    }
    for name, text in grammars.items():
        full = hyphenation_cases_for("grammar-%s" % name, text, {}, {}, inputs + ["ab abab ababab abcabc abcdabcd bababa abcd aaaa", "Haus Hausbahnhof HAUSBAHNHOF hausbahn", "auto autover xaautover x-ab"])
        small = hyphenation_cases_for("grammar-%s-small" % name, text, {"minWordSize": "1", "minSubwordSize": "1", "onlyLongestMatch": "true"}, {}, ["ab abc abcd abcde bababa cdcd ddd"])
        if name in UNSUPPORTED_GRAMMARS:
            full.unsupported()
            small.unsupported()
        cases += [full, small]
    # Xerces reports content whitespace of an element declared with element
    # content as ignorable, which PatternParser never sees.
    ignorable = '<hyphenation-info>\n<classes>x y</classes><exceptions>xxxxx</exceptions>  <hyphen>yyyyy</hyphen>\n</hyphenation-info>'
    for doctype in ("", '<!DOCTYPE hyphenation-info SYSTEM "hyphenation.dtd">', '<!DOCTYPE hyphenation-info [<!ELEMENT hyphenation-info (#PCDATA)*>]>',
                    '<!DOCTYPE hyphenation-info [<!ELEMENT hyphenation-info (classes|exceptions|hyphen)*>]>'):
        ident = "grammar-ignorable-%d" % len(doctype)
        cases.append(hyphenation_cases_for(ident, doctype + ignorable, {"minWordSize": "1", "minSubwordSize": "1"}, {}, ["xxxxxyyyyy xxxxx yyyyy"]))
    utf16 = grammar("a b c d", "a1b c1d").replace('encoding="utf-8"', 'encoding="UTF-16"')
    cases.append(hyphenation_cases_for("grammar-utf16-bom", None, {}, {"hyph.xml": b"\xff\xfe" + utf16.encode("utf-16-le")}, ["abcd abab"]))
    cases.append(hyphenation_cases_for("grammar-utf16be-bom", None, {}, {"hyph.xml": b"\xfe\xff" + utf16.encode("utf-16-be")}, ["abcd abab"]))
    latin = grammar("a b c d ä", "a1b c1d ä1a").replace('encoding="utf-8"', 'encoding="ISO-8859-1"')
    cases.append(hyphenation_cases_for("grammar-latin1", None, {}, {"hyph.xml": latin.encode("latin-1")}, ["abcd äaäa"]))
    cases.append(hyphenation_cases_for("grammar-latin1-param", None, {"encoding": "ISO-8859-1"}, {"hyph.xml": grammar("a b ä", "ä1a").encode("latin-1")}, ["äaäa"]))
    cases.append(hyphenation_cases_for("grammar-utf8-param-on-latin1", None, {"encoding": "UTF-8"}, {"hyph.xml": latin.encode("latin-1")}, ["x"]))
    return cases


# Grammars the port refuses (none: XML 1.1 and every encoding below are read).
UNSUPPORTED_GRAMMARS = set()
UNSUPPORTED_MALFORMED = set()

MALFORMED = {
    "empty-file": "",
    "only-whitespace": "   \n  ",
    "text-before-root": "junk<hyphenation-info/>",
    "unclosed-root": "<hyphenation-info><classes>a b</classes>",
    "mismatched-end": "<hyphenation-info><classes>a b</patterns></hyphenation-info>",
    "two-roots": "<a/><b/>",
    "text-after-root": "<a/>junk",
    "bad-attribute": '<hyphenation-info><hyphen-char value=-/></hyphenation-info>',
    "duplicate-attribute": '<hyphenation-info><hyphen-char value="-" value="+"/></hyphenation-info>',
    "attribute-lt": '<hyphenation-info><hyphen-char value="<"/></hyphenation-info>',
    "undeclared-entity": "<hyphenation-info><classes>&foo;</classes></hyphenation-info>",
    "bad-char-ref": "<hyphenation-info><classes>&#xD800;</classes></hyphenation-info>",
    "bad-char-ref-zero": "<hyphenation-info><classes>&#0;</classes></hyphenation-info>",
    "bare-ampersand": "<hyphenation-info><classes>a & b</classes></hyphenation-info>",
    "unbound-prefix": "<x:hyphenation-info/>",
    "unbound-attr-prefix": '<hyphenation-info y:a="1"/>',
    "comment-double-dash": "<hyphenation-info><!-- a -- b --></hyphenation-info>",
    "unterminated-comment": "<hyphenation-info><!-- a ",
    "illegal-char": "<hyphenation-info><classes>a\u0001b</classes></hyphenation-info>",
    "xml-decl-late": ' <?xml version="1.0"?><a/>',
    "bad-version": '<?xml version="2.0"?><a/>',
    "bad-encoding-decl": '<?xml version="1.0" encoding="no-such-enc"?><a/>',
    "cdata-end-in-text": "<a>]]></a>",
    "lt-in-text": "<a>a < b</a>",
    "end-tag-only": "</a>",
    "doctype-after-root": "<a/><!DOCTYPE a>",
    "unterminated-cdata": "<a><![CDATA[ x",
    "tag-name-digit": "<1a/>",
    "unclosed-start-tag": "<a",
    "pi-target-xml": "<a><?xml x?></a>",
    "entity-recursion": '<?xml version="1.0"?><!DOCTYPE a [<!ENTITY e "&e;">]><a>&e;</a>',
    "nested-lt-in-entity": '<?xml version="1.0"?><!DOCTYPE a [<!ENTITY e "<b>">]><a>&e;</a>',
    "multiline-error": "<hyphenation-info>\n<classes>\na b\n</classes>\n<patterns>\n1ba\n</pattern>\n</hyphenation-info>",
    "invalid-utf8": b"<a>\xc3\x28</a>",
    "invalid-utf8-later": b"<hyphenation-info>\n<classes>a b \xff</classes></hyphenation-info>",
    "truncated-utf8": b"<a>\xe2\x82",
    "latin1-undeclared": "<a>ä</a>".encode("latin-1"),
    "nul-byte": b"<a>\x00</a>",
    "eq-missing": '<a b"1"/>',
    "element-unterminated": '<a b="1"c="2"/>',
    "etag-unterminated": "<a></a x>",
    "etag-longer": "<a></ab>",
    "etag-shorter": "<ab></a>",
    "entity-semicolon": "<a>&amp</a>",
    "char-ref-no-number": "<a>&#;</a>",
    "char-ref-no-hex": "<a>&#x;</a>",
    "char-ref-semicolon": "<a>&#65 </a>",
    "char-ref-overflow": "<a>&#99999999999;</a>",
    "char-ref-hex-overflow": "<a>&#x110000;</a>",
    "decl-no-version": '<?xml encoding="UTF-8"?><a/>',
    "decl-standalone-maybe": '<?xml version="1.0" standalone="maybe"?><a/>',
    "decl-unterminated": '<?xml version="1.0"',
    "decl-then-space": '<?xml version="1.0"?>   \n ',
    "decl-no-space": '<?xml version="1.0"encoding="UTF-8"?><a/>',
    "decl-order": '<?xml version="1.0" standalone="no" encoding="UTF-8"?><a/>',
    "pi-no-target": "<a><? x?></a>",
    "pi-no-space": "<a><?x\u0001?></a>",
    "invalid-prolog": "\u0001<a/>",
    "invalid-misc": "<a/>\u0001",
    "invalid-attribute": '<a b="\u0001"/>',
    "invalid-comment": "<a><!-- \u0001 --></a>",
    "invalid-cdata": "<a><![CDATA[\u0001]]></a>",
    "invalid-pi": "<a><?x \u0001?></a>",
    "prolog-reference": "&x;<a/>",
    "lone-high-surrogate": "\ufeff<a>\ud800x</a>".encode("utf-16-le", "surrogatepass"),
    "lone-low-surrogate": "\ufeff<a>\udc00</a>".encode("utf-16-le", "surrogatepass"),
    "utf8-surrogate-bits": b"<a>\xf5\x80\x80\x80</a>",
    "utf8-deep": b"<hyphenation-info>\n<classes>a b c d e f g</classes>\n<patterns>a1b\xc3</patterns></hyphenation-info>",
    "utf8-in-name": b"<hyphenation-info><cla\x80sses/></hyphenation-info>",
    "attribute-ns-duplicate": '<a xmlns:p="u" xmlns:q="u" p:x="1" q:x="2"/>',
    "attribute-open-quote": "<a b=1/>",
    "markup-in-content": "<a><!x></a>",
    "comment-start": "<a><!-x></a>",
    "entity-name-missing": "<a>& x;</a>",
    "doctype-twice": '<!DOCTYPE a><!DOCTYPE a><a/>',
    "standalone-undeclared": '<?xml version="1.0" standalone="yes"?><!DOCTYPE a SYSTEM "hyphenation.dtd"><a>&foo;</a>',
    "internal-undeclared": '<!DOCTYPE a [<!ELEMENT a ANY>]><a>&foo;</a>',
    "external-undeclared": '<!DOCTYPE a SYSTEM "hyphenation.dtd"><a>&foo;</a>',
    "entity-unbalanced": '<!DOCTYPE a [<!ENTITY e "<b>x">]><a>&e;</b></a>',
    "entity-recursion-deep": '<!DOCTYPE a [<!ENTITY e "&f;"><!ENTITY f "x&g;"><!ENTITY g "&e;">]><a>&e;</a>',
    "crlf-positions": "<a>\r\n\r\n<b>\r</c></a>",
    "crlf-double": "<a>\r\r</b></a>",
    "crlf-mixed": "<a>\r\n\r\r\nx\r</b></a>",
    "crlf-comment": "<a><!--\rx -- --></a>",
    "crlf-attribute": '<a b="\r\r" c></a>',
    "crlf-cdata": "<a><![CDATA[\r]]>\u0001</a>",
    "crlf-pi": "<a><?x \r?>\u0001</a>",
    "crlf-prolog": "\r\r<a>\u0001</a>",
}


def malformed_family():
    cases = []
    for name, text in MALFORMED.items():
        case = hyphenation_cases_for("xml-%s" % name, text, {}, {}, ["x"])
        if name in UNSUPPORTED_MALFORMED:
            case.unsupported()
        cases.append(case)
    cases.append(hyphenation_cases_for("xml-bad-encoding-param", grammar("a b", "a1b"), {"encoding": "no-such-enc"}, {}, ["x"]))
    cases.append(hyphenation_cases_for("xml-utf16-param-on-utf8", grammar("a b", "a1b"), {"encoding": "UTF-16"}, {}, ["x"]))
    return cases


WDF_FLAGS = ["generateWordParts", "generateNumberParts", "catenateWords", "catenateNumbers", "catenateAll",
             "splitOnCaseChange", "preserveOriginal", "splitOnNumerics", "stemEnglishPossessive"]
WDF_DEFAULTS = [1, 1, 0, 0, 0, 1, 0, 1, 1]
WDF_INPUTS = [
    "PowerShot Power-Shot power_shot j2se SD500 500-42 wi-fi-4 wi-fi-4000 O'Neil's O'Neil's-s",
    "Wi-Fi O'Reilly's don't can't 3.14 1,000,000 $100 50% x86_64 C++ C# .NET",
    "--foo-- ''s 's s' ab's AB'S a's- ab'sx ab's's Hello'S x's.y 1's ab'",
    "aBc ABc abC ABC AbC aB1c2D 12ab34 a1 1a LoL IPv6Address HTTPServer XMLHttpRequest",
    "Été-à naïve_café StraßeẞMüller İstanbulı",
    "Москва-2024 العربية١٢ हिन्दी१ 中文abc",
    "\U0001F600x\U0001F600 a\U0001D400b \ud800x ab\ud83d ⅠⅡabc ½1 ＡＢ-１",
    "- -- ... a b 1 2 _ ' 's",
    "",
]


def word_delimiter_family():
    cases = []
    fuzz = fuzz_inputs(7305, 40)
    inputs = WDF_INPUTS + CORPUS + fuzz
    # Every flag on and off against the defaults, then a seeded grid of combinations.
    cases.append(analyzer("wdf-defaults", "whitespace", filters=[("WordDelimiter", {}, {})], inputs=inputs))
    for index, flag in enumerate(WDF_FLAGS):
        flipped = 1 - WDF_DEFAULTS[index]
        cases.append(analyzer("wdf-flip-%s" % flag, "whitespace", filters=[("WordDelimiter", {flag: str(flipped)}, {})], inputs=inputs))
    rng = random.Random(7306)
    seen = set()
    while len(seen) < 120:
        mask = rng.getrandbits(len(WDF_FLAGS))
        if mask in seen:
            continue
        seen.add(mask)
        props = {flag: str((mask >> index) & 1) for index, flag in enumerate(WDF_FLAGS)}
        cases.append(analyzer("wdf-grid-%03x" % mask, "whitespace", filters=[("WordDelimiter", props, {})], inputs=WDF_INPUTS + fuzz[:15]))
    cases.append(analyzer("wdf-all-on", "whitespace", filters=[("WordDelimiter", {flag: "1" for flag in WDF_FLAGS}, {})], inputs=inputs))
    cases.append(analyzer("wdf-all-off", "whitespace", filters=[("WordDelimiter", {flag: "0" for flag in WDF_FLAGS}, {})], inputs=inputs))
    cases.append(analyzer("wdf-int-values", "whitespace", filters=[("WordDelimiter", {"catenateAll": "-7", "generateWordParts": "00", "preserveOriginal": "+2"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-bad-int", "whitespace", filters=[("WordDelimiter", {"catenateAll": "true"}, {})], inputs=["x"]))
    cases.append(analyzer("wdf-unknown-param", "whitespace", filters=[("WordDelimiter", {"foo": "1"}, {})], inputs=["x"]))
    protected = "PowerShot\nwi-fi\n# comment\nO'Reilly's\n\nC++\n"
    for ident, props in [("wdf-protected", {"protected": "prot.txt"}),
                         ("wdf-protected-catenate", {"protected": "prot.txt", "catenateAll": "1", "preserveOriginal": "1"}),
                         ("wdf-protected-missing", {"protected": "missing.txt"}),
                         ("wdf-protected-empty-names", {"protected": ","})]:
        cases.append(analyzer(ident, "whitespace", filters=[("WordDelimiter", props, {"prot.txt": protected})], inputs=inputs))
    type_files = {
        "types-basic": "# comment\n\\u002C => DIGIT\n$ => DIGIT\n% => DIGIT\n. => DIGIT\n\\u0027 => ALPHA\n_ => SUBWORD_DELIM\n- => ALPHA\n",
        "types-escapes": "\\\\ => ALPHA\n\\t => ALPHA\n\\n => LOWER\n\\r => UPPER\n\\b => ALPHANUM\n\\f => DIGIT\n\\x => ALPHA\n\\u00e9 => UPPER\n",
        "types-high": "\\u4e2d => SUBWORD_DELIM\n\\u0400 => DIGIT\n\\u00ff => UPPER\na => DIGIT\n",
        "types-spaces": "  +   =>   ALPHA   \n=>=>DIGIT\n# x\n",
        "types-bad-rule": "abc\n",
        "types-bad-lhs": "ab => ALPHA\n",
        "types-bad-type": "a => LETTER\n",
        "types-empty-lhs": " => ALPHA\n",
        "types-bad-escape": "\\ => ALPHA\n",
        "types-short-unicode": "\\u12 => ALPHA\n",
        "types-bad-hex": "\\uzzzz => ALPHA\n",
        "types-lower-case-type": "a => alpha\n",
        "types-two-arrows": "a => b => ALPHA\n",
        "types-trailing-escape": "x\\ => ALPHA\n",
        "types-high-surrogate": "\\ud800 => ALPHA\n\\U0001 => DIGIT\n",
        "types-max": "\\uffff => DIGIT\n",
    }
    for name, content in type_files.items():
        props = {"types": "t.txt", "catenateAll": "1"}
        cases.append(analyzer("wdf-%s" % name, "whitespace", filters=[("WordDelimiter", props, {"t.txt": content})], inputs=WDF_INPUTS + CORPUS[:12]))
    cases.append(analyzer("wdf-types-two-files", "whitespace",
                          filters=[("WordDelimiter", {"types": "a.txt, b.txt"}, {"a.txt": "$ => DIGIT\n", "b.txt": "$ => ALPHA\n% => DIGIT\n"})], inputs=WDF_INPUTS))
    cases.append(analyzer("wdf-types-empty-file", "whitespace", filters=[("WordDelimiter", {"types": "e.txt"}, {"e.txt": "# only\n"})], inputs=["x"]))
    cases.append(analyzer("wdf-types-missing", "whitespace", filters=[("WordDelimiter", {"types": "missing.txt"}, {})], inputs=["x"]))
    cases.append(analyzer("wdf-types-empty-names", "whitespace", filters=[("WordDelimiter", {"types": ","}, {})], inputs=WDF_INPUTS))
    # Position increments and offsets coming from upstream filters.
    cases.append(analyzer("wdf-after-stop", "whitespace", filters=[("Stop", {}, {}), ("WordDelimiter", {"catenateAll": "1"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-after-stop-preserve", "whitespace", filters=[("Stop", {}, {}), ("WordDelimiter", {"preserveOriginal": "1", "catenateWords": "1"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-after-dict", "whitespace",
                          filters=[("DictionaryCompoundWord", {"dictionary": "d.txt", "minSubwordSize": "1"}, {"d.txt": "Power\nShot\nwi\nfi\n"}),
                                   ("WordDelimiter", {"catenateAll": "1"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-twice", "whitespace", filters=[("WordDelimiter", {"catenateAll": "1", "preserveOriginal": "1"}, {}),
                                                              ("WordDelimiter", {"catenateWords": "1"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-keyword", "keyword", filters=[("WordDelimiter", {"catenateAll": "1"}, {})], inputs=inputs))
    cases.append(analyzer("wdf-keyword-preserve", "keyword", filters=[("WordDelimiter", {"preserveOriginal": "1", "catenateNumbers": "1"}, {})], inputs=inputs))
    return cases


FAMILIES = {
    "word-delimiter": word_delimiter_family,
    "compound-dictionary": dictionary_family,
    "compound-hyphenation": hyphenation_family,
    "compound-grammars": grammar_family,
    "compound-malformed": malformed_family,
}
