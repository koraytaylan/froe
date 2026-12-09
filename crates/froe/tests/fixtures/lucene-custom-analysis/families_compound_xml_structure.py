"""The hyphenation grammar reader's document structure: qualified names and namespace binding (by the scanner
without a DOCTYPE, by the DTD validator with one), elements an entity closes, the DOCTYPE with its external
identifiers and literals, the internal subset's declarations and their errors, and system identifiers."""
from families_compound_xml import CHUNK_CONSTRUCTS, chunk_cases
from make_cases import analyzer

SMALL = {"minWordSize": "1", "minSubwordSize": "1"}
CLASSES = "<classes>a b c d</classes><patterns>a1b c1d</patterns>"
INPUTS = ["abcd abab cdcd"]


def case(ident, grammar, props=None, name="hyph.xml"):
    p = dict(SMALL)
    p.update(props or {})
    p["hyphenator"] = name
    data = grammar if isinstance(grammar, bytes) else grammar.encode("utf-8", "surrogatepass")
    return analyzer(ident, "whitespace", filters=[("HyphenationCompoundWord", p, {name: data})], inputs=INPUTS)


def wrap(root_attributes="", inner=CLASSES, root="hyphenation-info"):
    return "<%s%s>%s</%s>" % (root, root_attributes, inner, root)


NAMESPACE_TAGS = [
    # qualified names
    '<a:b:c/>', '<a:/>', '<:a/>', '<a:1/>', '<a:-b/>', '<p:x xmlns:p="u"/>', '<x p:="1"/>', '<x :p="1"/>',
    '<x p:q:r="1" xmlns:p="u"/>', '<x a:1="1"/>', '<p::x xmlns:p="u"/>', '<x xmlns:="u"/>',
    # binding
    '<xmlns:x/>', '<x xmlns:xmlns="u"/>', '<x xmlns:p="http://www.w3.org/2000/xmlns/"/>',
    '<x xmlns="http://www.w3.org/2000/xmlns/"/>', '<x xmlns:xml="u"/>', '<x xmlns:xml="http://www.w3.org/XML/1998/namespace"/>',
    '<x xmlns:p="http://www.w3.org/XML/1998/namespace"/>', '<x xmlns="http://www.w3.org/XML/1998/namespace"/>',
    '<x xmlns:p=""/>', '<x xmlns=""/>', '<x xmlns:p="u" xmlns:p="v"/>', '<x xmlns="u" xmlns="v"/>',
    '<x xmlns:xml="http://www.w3.org/XML/1998/namespace" xmlns:xml="http://www.w3.org/XML/1998/namespace"/>',
    '<x a="1" a="2"/>', '<x xmlns:p="u" xmlns:q="u" p:a="1" q:a="2"/>', '<x xmlns:p="u" p:a="1" a="2"/>',
    '<x xmlns="u" a="1" p:a="2"/>', '<p:x/>', '<x p:a="1"/>', '<x xml:lang="en" xml:lang="de"/>',
    '<x xml:a="1" xmlns:p="http://www.w3.org/XML/1998/namespace"/>', '<x p:a="1" xmlns:p="u"/>',
    '<x xmlns:p="u"><p:y/><y xmlns:p=""/></x>', '<x xmlns="u"><y xmlns=""/></x>',
    '<xmlns/>', '<x xmlns:a="u" xmlns:b="v" a:c="1" b:c="2" c="3" a:d="1" b:e="2"/>',
    '<x b="1" a="1" b="2" a="2"/>',
    '<x a1="" a2="" a3="" a4="" a5="" a6="" a7="" a8="" a9="" a10="" a11="" a12="" a13="" a14="" a15="" a16="" a17="" a18="" a19="" b="" c="" c="" b=""/>',
    '<x a1="" a2="" a3="" a4="" a5="" a6="" a7="" a8="" a9="" a10="" a11="" a12="" a13="" a14="" a15="" a16="" a17="" b="" c="" c="" b=""/>',
    '<x xmlns:p="u" xmlns:q="u" a1="" a2="" a3="" a4="" a5="" a6="" a7="" a8="" a9="" a10="" a11="" a12="" a13="" a14="" a15="" a16="" a17="" a18="" a19="" q:b="" p:c="" q:c="" p:b=""/>',
    '<x xmlns:p="u" xmlns:p="u" a="1" a="1"/>', '<x a="1" xmlns:p="u" xmlns:p="u" a="1"/>',
    '<x xmlns:p="u" p:a="1" xmlns:q="u" q:a="2" b="1" b="2"/>',
]


def namespace_cases():
    cases = []
    doctypes = [("", ""), ("dt", '<!DOCTYPE hyphenation-info>'),
                ("dtdef", '<!DOCTYPE hyphenation-info [<!ATTLIST x xmlns:d CDATA "urn:d" d:z CDATA "1" b CDATA "2">]>')]
    for version in ("1.0", "1.1"):
        for label, doctype in doctypes:
            for index, tag in enumerate(NAMESPACE_TAGS):
                text = '<?xml version="%s"?>%s<hyphenation-info>%s%s</hyphenation-info>' % (version, doctype, tag, CLASSES)
                cases.append(case("ns-%s-%s-%02d" % (version, label or "none", index), text))
    defaults = [
        '<!DOCTYPE hyphenation-info [<!ATTLIST hyphenation-info xmlns:p CDATA "u">]><hyphenation-info><p:x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST hyphenation-info xmlns CDATA "u">]><hyphenation-info>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x xmlns:p CDATA "">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x xmlns:xmlns CDATA "u">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x p:a CDATA "1">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x p:a CDATA "1" xmlns:p CDATA "u" q:a CDATA "2" xmlns:q CDATA "u">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x :a CDATA "1" a CDATA "2">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST x :xmlns CDATA "u">]><hyphenation-info><x/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST hyphen-char value CDATA "+">]><hyphenation-info><hyphen-char/>%s</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ATTLIST hyphen pre CDATA "=" xmlns:h CDATA "u">]><hyphenation-info>%s<exceptions>ab<hyphen/>cd</exceptions></hyphenation-info>',
    ]
    for index, text in enumerate(defaults):
        cases.append(case("ns-default-%02d" % index, text % CLASSES))
    return cases


def entity_cases():
    texts = [
        '<!DOCTYPE hyphenation-info [<!ENTITY e "</x>">]><hyphenation-info><x>&e;' + CLASSES + '</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ENTITY e "</hyphenation-info>">]><hyphenation-info>' + CLASSES + '&e;',
        '<!DOCTYPE hyphenation-info [<!ENTITY e "a</x>">]><hyphenation-info><x>&e;</x></hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ENTITY e "<y></y></x>">]><hyphenation-info><x>&e;</hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ENTITY f "</x>"><!ENTITY e "<y>&f;</y>">]><hyphenation-info><x>&e;</x></hyphenation-info>',
        '<!DOCTYPE hyphenation-info [<!ENTITY e "</y>">]><hyphenation-info><x>&e;</x></hyphenation-info>',
    ]
    return [case("entity-close-%02d" % index, text) for index, text in enumerate(texts)]


DOCTYPES = [
    "<!DOCTYPE>", "<!DOCTYPEhyphenation-info>", "<!DOCTYPE >", "<!DOCTYPE 1x>", "<!DOCTYPE x", "<!DOCTYPE x ",
    "<!DOCTYPE x y>", "<!DOCTYPE x SYSTEM>", "<!DOCTYPE x SYSTEM 'a'", "<!DOCTYPE x SYSTEM\"a\">", "<!DOCTYPE x SYSTEM a>",
    "<!DOCTYPE x SYSTEM 'a>", "<!DOCTYPE x SYSTEM \"a", "<!DOCTYPE x SYSTEM \"a<b]c\" [", "<!DOCTYPE x PUBLIC>",
    "<!DOCTYPE x PUBLIC 'p'>", "<!DOCTYPE x PUBLIC 'p''s'>", "<!DOCTYPE x PUBLIC 'p' s>", "<!DOCTYPE x PUBLIC p 's'>",
    "<!DOCTYPE x PUBLIC 'p{' 's'>", "<!DOCTYPE x PUBLIC 'p", "<!DOCTYPE x PUBLIC \"\" 'hyphenation.dtd'>",
    "<!DOCTYPE x PUBLIC '  ' 'hyphenation.dtd'>", "<!DOCTYPE x PUBLIC ' hyphenation-info ' 'nope.dtd'>",
    "<!DOCTYPE x PUBLIC 'hyphenation-info\n' 'nope.dtd'>", "<!DOCTYPE x PUBLIC 'a  \r\n b' 'hyphenation.dtd'>",
    "<!DOCTYPE x [", "<!DOCTYPE x []", "<!DOCTYPE x [] ", "<!DOCTYPE x []x>", "<!DOCTYPE x ] >", "<!DOCTYPE x SYSTEM 'hyphenation.dtd' x>",
    "<!DOCTYPE x SYSTEM 'hyphenation.dtd'[]>", "<!DOCTYPE x SYSTEM \"a\u0001b\">", "<!DOCTYPE x PUBLIC 'a\u00e9' 'b'>",
    "<!DOCTYPE x SYSTEM \"\">", "<!DOCTYPE x SYSTEM ''>", "<!DOCTYPE x PUBLIC 'hyphenation-info'>",
    "<!DOCTYPE x PUBLIC 'hyphenation-info' >", "<!DOCTYPE\nx\rSYSTEM\n'hyphenation.dtd'\n>",
]


def doctype_cases():
    cases = []
    for index, doctype in enumerate(DOCTYPES):
        cases.append(case("doctype-%02d" % index, doctype + wrap()))
    return cases


SUBSETS = [
    # scanDecls
    "<x", "<!x", "<!-x", "<![INCLUDE[", "x", "<?pi data?>", "<?xml x?>", "<!-- c -->", "<!-- a--b -->", "<!--",
    # ELEMENT
    "<!ELEMENT>", "<!ELEMENT x>", "<!ELEMENT x EMPTY", "<!ELEMENT x EMPTY x>", "<!ELEMENT x(a)>", "<!ELEMENT x a>",
    "<!ELEMENT x (#PCDATA)>", "<!ELEMENT x (#PCDATA|a|b)*>", "<!ELEMENT x (#PCDATA|a)>", "<!ELEMENT x (#PCDATA|)*>",
    "<!ELEMENT x (#PCDATA>", "<!ELEMENT x ( #PCDATA ) >", "<!ELEMENT x (a,b|c)>", "<!ELEMENT x (a|b,c)>",
    "<!ELEMENT x ((a,b)|c)*>", "<!ELEMENT x (a?,(b|c)+,d*)?>", "<!ELEMENT x (a>", "<!ELEMENT x ()>", "<!ELEMENT x (a b)>",
    "<!ELEMENT x ANYx>", "<!ELEMENT x (a)x>", "<!ELEMENT x (1)>", "<!ELEMENT x (a",
    # ATTLIST
    "<!ATTLIST>", "<!ATTLIST x>", "<!ATTLIST x >", "<!ATTLIST x a>", "<!ATTLIST x a CDATA>", "<!ATTLIST x a CDATA #IMPLIED>",
    "<!ATTLIST x a CDATA #IMPLIEDb CDATA #REQUIRED>", "<!ATTLIST x a BOGUS #IMPLIED>", "<!ATTLIST x a (p|q) 'p'>",
    "<!ATTLIST x a (p|q 'p'>", "<!ATTLIST x a ( p | q ) 'p'>", "<!ATTLIST x a (|p) 'p'>", "<!ATTLIST x a NOTATION (n) #IMPLIED>",
    "<!ATTLIST x a NOTATION(n) #IMPLIED>", "<!ATTLIST x a NOTATION n #IMPLIED>", "<!ATTLIST x a NOTATION (n|) #IMPLIED>",
    "<!ATTLIST x a NOTATION (n #IMPLIED>", "<!ATTLIST x a CDATA #FIXED>", "<!ATTLIST x a CDATA #FIXED'v'>",
    "<!ATTLIST x a CDATA v>", "<!ATTLIST x a CDATA 'v<'>", "<!ATTLIST x a CDATA '&e;'>", "<!ATTLIST x a CDATA '&#x41;&lt;'>",
    "<!ATTLIST x a CDATA 'v>", "<!ATTLIST x 1 CDATA 'v'>", "<!ATTLIST x a CDATA'v'>", "<!ATTLIST x a CDATA 'v'",
    "<!ENTITY e 'ab'><!ATTLIST hyphen pre CDATA '&e;'>", "<!ENTITY e SYSTEM 'e.xml'><!ATTLIST x a CDATA '&e;'>",
    "<!ATTLIST hyphen pre NMTOKENS ' a  b '>", "<!ATTLIST x a ID #IMPLIED a CDATA 'x'>",
    # ENTITY
    "<!ENTITY>", "<!ENTITY e>", "<!ENTITY e 'v'", "<!ENTITY e 'v' x>", "<!ENTITY e v>", "<!ENTITY e'v'>", "<!ENTITY %e 'v'>",
    "<!ENTITY% e 'v'>", "<!ENTITY % e 'v'>", "<!ENTITY % e SYSTEM 'e.ent'>", "<!ENTITY e 'a&b'>", "<!ENTITY e 'a&b;'>",
    "<!ENTITY e 'a&;'>", "<!ENTITY e 'a&#;'>", "<!ENTITY e 'a&#x110000;'>", "<!ENTITY e 'a%p;'>", "<!ENTITY e 'a%p'>",
    "<!ENTITY e 'a%'>", "<!ENTITY e 'a\u0001b'>", "<!ENTITY e 'a<b]c'>", "<!ENTITY e SYSTEM 'e.xml' NDATA n>",
    "<!ENTITY e SYSTEM 'e.xml'NDATA n>", "<!ENTITY e SYSTEM 'e.xml' NDATAn>", "<!ENTITY e SYSTEM 'e.xml' NDATA >",
    "<!ENTITY e NDATA n>", "<!ENTITY % e SYSTEM 'e.ent' NDATA n>", "<!ENTITY e PUBLIC 'p'>", "<!ENTITY e 'a\nb'>",
    "<!ENTITY e 'a\r\n\r\nb'>", "<!ENTITY e 'a\rb'>",
    # NOTATION
    "<!NOTATION>", "<!NOTATION n>", "<!NOTATION n x>", "<!NOTATION n PUBLIC 'p'>", "<!NOTATION n PUBLIC 'p' 's'>",
    "<!NOTATION n SYSTEM 's'>", "<!NOTATION n PUBLIC 'p' x>", "<!NOTATION n SYSTEM>", "<!NOTATION n PUBLIC 'p'",
    # parameter entity references
    "%p;", "% p;", "%p", "%;", "%p; %q;", "<!ENTITY % p '<!ELEMENT y ANY>'>%p;",
    "<!ENTITY % p SYSTEM 'missing.ent'>%p;", "<!ENTITY % p SYSTEM '/nonexistent/missing.ent'>%p;",
    # internal parameter entities read between declarations
    "<!ENTITY % p ''>%p;", "<!ENTITY % p ' '>%p;%p;", "<!ENTITY % p '<!-- c -->'>%p; %p;",
    "<!ENTITY % p '<!ELEMENT y'>%p; ANY>", "<!ENTITY % p '<!ELEMENT y ANY'>%p;>", "<!ENTITY % p 'x'>%p;",
    "<!ENTITY % p '<!ELEMENT y ANY>'>%p;<!ELEMENT y EMPTY>", "<!ENTITY % a '&#37;b;'><!ENTITY % b '&#37;a;'>%a;",
    "<!ENTITY % a '&#37;a;'>%a;", "<!ENTITY % p '<!ENTITY e \"ab\">'>%p;", "<!ENTITY % p '<![INCLUDE['>%p;",
    "<!ENTITY % p '<!ELEMENT y ANY><'>%p;!ELEMENT z ANY>", "<!ENTITY % p '<!ATTLIST hyphen pre CDATA \"=\">'>%p;",
    "<!ENTITY % p '<?pi'>%p; ?>", "<!ENTITY % p ']'>%p;",
    # external parameter entities from the image's files
    "<!ENTITY % p SYSTEM '/usr/share/xml/fontconfig/fonts.dtd'>%p;",
    "<!ENTITY % p SYSTEM '../../usr/share/xml/fontconfig/fonts.dtd'>%p;",
    "<!ENTITY % p SYSTEM 'file:///usr/share/xml/fontconfig/fonts.dtd'>%p;<!ELEMENT y ANY>",
    "<!ENTITY % p SYSTEM 'hyphenation.dtd'>%p;", "<!ENTITY % p PUBLIC 'hyphenation-info' 'x.dtd'>%p;",
    "<!ENTITY % p SYSTEM '/etc/fonts'>%p;", "<!ENTITY % p SYSTEM '/etc/shadow'>%p;",
    "<!ENTITY % p SYSTEM '/etc/debian_version/x'>%p;", "<!ENTITY % p SYSTEM '/etc/debian_version'>%p;",
    "<!ENTITY % p SYSTEM '/etc/fonts/fonts.conf'>%p;", "<!ENTITY % p SYSTEM '/usr/bin/dash'>%p;",
]
UNSUPPORTED_SUBSETS = set()


def subset_cases():
    cases = []
    for index, subset in enumerate(SUBSETS):
        c = case("subset-%03d" % index, "<!DOCTYPE hyphenation-info [" + subset + "]>" + wrap())
        if subset in UNSUPPORTED_SUBSETS:
            c.unsupported()
        cases.append(c)
    truncated = ["<!DOCTYPE x [", "<!DOCTYPE x [ ", "<!DOCTYPE x [<!ELEMENT", "<!DOCTYPE x [<!ENTITY e 'abc", "<!DOCTYPE x []",
                 "<!DOCTYPE x [] ", "<!DOCTYPE x [<!ATTLIST x a CDATA 'v", "<!DOCTYPE x [<!-- c", "<!DOCTYPE x [<?pi"]
    for index, text in enumerate(truncated):
        cases.append(case("subset-eof-%02d" % index, text))
    surrogate = "<!DOCTYPE hyphenation-info [<!ENTITY e 'a\U0001F600b'>]><hyphenation-info><classes>a b &e;</classes><patterns>a1b</patterns></hyphenation-info>"
    cases.append(case("subset-surrogate", surrogate))
    lone = "<!DOCTYPE hyphenation-info [<!ENTITY e 'a\ud800b'>]>" + wrap()
    cases.append(case("subset-lone-surrogate", lone))
    return cases


EXTERNAL = [
    "<!DOCTYPE hyphenation-info SYSTEM 'missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM './sub/../missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/nonexistent/missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'file:///nonexistent/missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'file:/nonexistent/m%69ssing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'file:missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '//localhost/nonexistent/missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'a//b///missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'dir/'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'x/../y/./missing.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'missing.dtd' [<!ELEMENT y ANY>]>",
    "<!DOCTYPE hyphenation-info SYSTEM 'a b.dtd'>",
    "<!DOCTYPE hyphenation-info PUBLIC 'hyphenation-info' 'missing.dtd'>",
    "<!DOCTYPE hyphenation-info PUBLIC 'other' 'hyphenation.dtd'>",
    "<!DOCTYPE hyphenation-info PUBLIC 'other' 'missing.dtd'>",
    # the image's files and directories, as the Sling process reads them
    "<!DOCTYPE hyphenation-info SYSTEM '/usr/share/xml/fontconfig/fonts.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '../../usr/share/xml/fontconfig/fonts.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM 'file:/usr/share/xml/fontconfig/fonts.dtd' [<!ELEMENT y ANY>]>",
    "<!DOCTYPE hyphenation-info SYSTEM '/usr/share/xml/../xml/fontconfig/./fonts.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/fonts'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/fonts/'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/opt/sling'>",
    "<!DOCTYPE hyphenation-info SYSTEM '.'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/usr/share/xml'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/shadow'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/root/x.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/root'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/debian_version/x.dtd'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/debian_version'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/os-release'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/fonts/fonts.conf'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/usr/share/fontconfig/conf.avail/10-autohint.conf'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/usr/bin/dash'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/shells'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/bin/../etc/shells'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/proc/self/status'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/etc/hostname'>",
    "<!DOCTYPE hyphenation-info SYSTEM '/'>",
]
VOLATILE = ("/proc/", "/etc/hostname", "'/'")


def external_cases():
    cases = []
    for index, doctype in enumerate(EXTERNAL):
        c = case("external-dtd-%02d" % index, doctype + wrap())
        if any(path in doctype for path in VOLATILE):
            c.unsupported()
        cases.append(c)
    entities = [
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'missing.xml'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/nonexistent/e.xml'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'e.xml' NDATA n>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'e.xml'>]><hyphenation-info><x a='&e;'/>" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'e.xml' NDATA n>]><hyphenation-info><x a='&e;'/>" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'e.xml'>]>" + wrap(),
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/debian_version'>]><hyphenation-info><classes>a b &e;</classes><patterns>a1b</patterns></hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/subuid'>]><hyphenation-info><classes>a b &e;</classes><patterns>a1b</patterns></hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/fonts/fonts.conf'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/usr/share/xml/fontconfig'>]><hyphenation-info><classes>a b &e;</classes><patterns>a1b</patterns></hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/shadow'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/shells'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/usr/share/xml/fontconfig/fonts.dtd'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM '/etc/debian_version'><!ENTITY f '&e;&e;'>]><hyphenation-info><classes>a b &f;</classes><patterns>a1b</patterns></hyphenation-info>",
        '<?xml version="1.0" standalone="yes"?><!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM \'/etc/debian_version\'>]><hyphenation-info><classes>a b &e;</classes><patterns>a1b</patterns></hyphenation-info>',
        "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM 'hyphenation.dtd'>]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>",
    ]
    for index, text in enumerate(entities):
        c = case("external-entity-%02d" % index, text)
        if "'hyphenation.dtd'" in text:
            c.unsupported()
        cases.append(c)
    return cases


# System identifiers Xerces' URI rejects: java.net.URI's resolution, then fixURI, then the identifier as
# it is (a DOCTYPE's, by expandSystemId(id, base, false)); a declared entity's go through
# expandSystemId(id, base): fixURI straight away. PatternParser's resolver sees the expanded identifier.
FALLBACK_IDS = [
    "a b.dtd", " a.dtd", "\u00e9.dtd", "x/../\u00e9//./y.dtd", "a%zz.dtd", "c:a.dtd", "C:/x.dtd",
    "a b/hyphenation.dtd", "hyphenation.dtd/../x.dtd", "\u00e9 b.dtd", "[x].dtd", "a#\u00e9", "a?b c",
    "\u00a0x.dtd", "1a:b.dtd", "/opt/sling/../../usr/share/xml/fontconfig/fonts.dtd ",
    "\u00e9/../../../usr/share/xml/fontconfig/fonts.dtd", "a\tb.dtd", "\u00e9?q#f", "%41.dtd", "a%20b%.dtd",
    "file:///\u00e9.dtd", "x:\u00e9.dtd", "//\u00e9.dtd", "\u0131:x.dtd", "a\u3000b.dtd", "\U0001F600.dtd",
]


# Refused: a protocol other than file: (Sling's Felix installs its own URL handler factory, which the
# plain JVM generating these vectors lacks), a host (an FTP connection), and the bundled DTD read as
# content (its errors name its bundle URL, which holds Felix's random framework UUID).
FALLBACK_REFUSED = ("x:\u00e9.dtd", "//\u00e9.dtd", "\u0131:x.dtd")


def fallback_cases():
    cases = []
    for index, system in enumerate(FALLBACK_IDS):
        literal = "'" + system + "'"
        refused = system in FALLBACK_REFUSED
        doctype = case("system-doctype-%02d" % index, "<!DOCTYPE hyphenation-info SYSTEM " + literal + ">" + wrap())
        entity = case("system-entity-%02d" % index, "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM " + literal
                      + ">]><hyphenation-info>&e;" + CLASSES + "</hyphenation-info>")
        parameter = case("system-parameter-%02d" % index,
                         "<!DOCTYPE hyphenation-info [<!ENTITY % p SYSTEM " + literal + ">%p;]>" + wrap())
        for c in (doctype, entity, parameter):
            if refused or (c is entity and "hyphenation.dtd" in system and "/../" not in system):
                c.unsupported()
            cases.append(c)
    return cases


def stale_name_cases():
    texts = [
        '<?xml version="1.1"?><hyphenation-info><y a="1"/><:a/>' + CLASSES + '</hyphenation-info>',
        '<?xml version="1.1"?><:a/>',
        '<?xml version="1.1"?><hyphenation-info><y b="1" c="2"/><z :d="1"/>' + CLASSES + '</hyphenation-info>',
        '<?xml version="1.1"?><!DOCTYPE hyphenation-info><hyphenation-info><y b="1" c="2"/><z :d="1"/>' + CLASSES + '</hyphenation-info>',
        '<?xml version="1.1"?><hyphenation-info><y><z/></y><:a/>' + CLASSES + '</hyphenation-info>',
    ]
    return [case("stale-name-%02d" % index, text) for index, text in enumerate(texts)]


def all_cases():
    return (namespace_cases() + entity_cases() + doctype_cases() + subset_cases() + external_cases()
            + stale_name_cases() + fallback_cases()
            + chunk_cases([c for c in CHUNK_CONSTRUCTS if c[0] in ("subset", "entity")], case))


FAMILIES = {
    "compound-xml-structure": all_cases,
}
