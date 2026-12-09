"""Families for the JFlex components: the standard, classic, UAX#29 URL/e-mail
and Wikipedia tokenizers, the HTML strip char filter, and the standard and
classic filters."""
import random

from make_cases import CORPUS, Case, analyzer, fuzz_inputs

# Every grammar boundary: StandardTokenizer switches at 3.1, 3.4, 4.0, 4.7;
# UAX29URLEmailTokenizer at 3.4, 3.6, 4.0, 4.7.
GRAMMAR_VERSIONS = ["3.0", "LUCENE_31", "3.3", "3.4", "3.5", "3.6", "4.0", "4.6", "4.7", "LUCENE_CURRENT"]
LENGTH_VERSIONS = ["3.0", "3.1", "3.4", "3.6", "4.0", "4.7"]

URL_EMAIL = [
    "http://www.example.com",
    "https://user:pass@sub.example.co.uk:8080/a/b.html?x=1&y=%20#top",
    "Visit www.apache.org/foundation or lucene.apache.org.",
    "ftp://ftp.example.org/pub/file.tar.gz, file:///etc/hosts",
    "mailto:someone@example.com someone@example.com",
    "first.last+tag@sub-domain.example.museum.",
    "\"quoted\"@example.com and o'brien@example.ie",
    "user@[192.168.0.1] user@localhost a@b.c",
    "example.com/path example.com. example.c example.toolongtld",
    "http://example.com) (http://example.com) <http://example.com>",
    "http://example.com/a_(b)_c http://example.com/x?y=[z]",
    "http://例え.テスト/ http://xn--r8jz45g.xn--zckzah/",
    "https://www.example.com/été?q=café",
    "192.168.1.1 10.0.0.255:80 [2001:db8::1]",
    "www.example.com.au, Example.COM, EXAMPLE.org!",
    "bad@ bad@. @bad.com bad@bad bad.@x.com .bad@x.com",
    "a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t.u.v.w.x.y.z.com",
    "http://example.com/" + "a" * 300,
    "x" * 250 + "@example.com",
    "http://a.b.c.d.e.f.g.h.i.j.k.l.m.n.o.p.q.r.s.t.u.v.w.x.y.z.museum/",
    "e.g. i.e. U.S.A. N.A.S.A I.B.M. a.b",
    "AT&T Excite@Home R&D M&M's O'Reilly's JOHN'S rock'n'roll",
    "3.14159 1,234,567.89 192.168 1.2.3 v1.2.3-beta 2024-01-01T12:00",
    "foo.bar.baz foo_bar foo-bar foo:bar foo/bar",
    "http//example.com http:/example.com http:example.com",
    "news.bbc.co.uk/sport.html?x=y wikipedia.org/wiki/Lucene_(software)",
    "www.example.com:8080/index.php?a=1;b=2",
    "https://example.com/#!/hash-bang/route",
    "user%40example.com user@example.com%20 user.name@example.com.",
    "ｗｗｗ.example.com ＠example.com",
]

LONG = [
    "x" * 4090 + " http://www.example.com/path " + "y" * 10,
    "a " * 2046 + "someone@example.com end",
    "w" * 4094 + "www.example.org",
    "http://example.com/" + "p" * 9000,
    "word " * 300 + "x" * 5000 + " tail",
    "中" * 4200,
    "ภาษา" * 1100,
    ("\U0001F600" * 3000) + " end",
    " " * 4095 + "ab",
    "a" * 255 + " " + "b" * 256 + " " + "c" * 254,
]

LENGTH_INPUTS = [
    "",
    "a ab abc abcd abcde abcdef",
    "x" * 254 + " " + "y" * 255 + " " + "z" * 256 + " end",
    "short " + "l" * 4096 + " after " + "m" * 4097 + " done",
    "http://www.example.com/" + "q" * 300 + " ok@example.com",
    "I.B.M. U.S.A. O'Reilly's AT&T www.example.com 3.14",
    "\U0001F600\U0001F600 \U0001D400\U0001D401\U0001D402 中文",
    "toolong" * 50 + " fine " + "x" * 9000,
]

WIKI = [
    "[[Category:Foo]] [[Category:Bar baz|sort key]]",
    "[[Main Page]] [[Lucene|Apache Lucene]] [[link]]s",
    "[http://www.example.com Example site] [http://example.org]",
    "'''bold text''' and ''italic text'' and '''''both'''''",
    "== Heading ==\n=== Sub heading ===\n==== deeper ====",
    "{{cite web|url=http://example.com|title=Title}} {{Infobox}}",
    "<ref>Reference text</ref> <ref name=\"x\"/>",
    "Here is a [[link]] and an [http://example.com external link] mixed.",
    "[[Category:People]]\n'''John Doe''' (born 1970) is an ''example''.",
    "unbalanced [[link and '''bold and ''italic",
    "[[Image:Wiki.png|thumb|caption here]] after",
    "* list item\n# numbered\n; term : definition",
    "{| class=\"wikitable\"\n|-\n| cell || cell\n|}",
    "e-mail: someone@example.com host www.example.com AT&T O'Reilly's 3.14 I.B.M.",
    "[[ ]] [[]] [] [ ] '' ''' '''' ''''' '''''' == == = =",
    "[http://example.com/a?b=c&d=e label with [[nested]] link]",
    "'''''bold italic''''' then '''bold''' then ''it''",
    "==Heading without spaces==\n'''''x'''''",
    "中文[[链接]] '''粗体'''",
    "[[Category:Foo]][[Category:Bar]][[Category:Baz]]",
]

HTML = [
    "<p>Hello <b>world</b></p>",
    "<html><head><title>T</title></head><body><div>x</div></body></html>",
    "a<br>b<br/>c<br />d</br>e<BR>f",
    "<script>var x = '<b>'; // </script> comment\n</script>after",
    "<script type=\"text/javascript\">if (a < b && c > d) { x = \"</p>\"; }</script>z",
    "<style>p { color: red; } /* </style> */</style>after",
    "<!-- comment --> visible <!-- multi\nline --> text",
    "<!-- unterminated comment",
    "<![CDATA[ some <cdata> & stuff ]]> after",
    "<?xml version=\"1.0\"?><!DOCTYPE html><root/>",
    "<!--#include virtual=\"/footer.html\" --> ssi",
    "&amp; &lt; &gt; &quot; &apos; &nbsp; &copy; &reg;",
    "&AMP; &LT; &GT; &QUOT; &COPY; &REG; &Amp; &NBSP;",
    "&#65;&#66;&#x43;&#X44;&#x1F600; &#128512; &#0; &#1114111; &#1114112; &#99999999;",
    "&#xD800; &#55296; &#xDFFF; &#xFFFD; &#xFFFF;",
    "&#xD83D;&#xDE00; &#55357;&#56832; &#xD83D;&#56832; &#55357;&#xDE00;",
    "&#55357;&#65; &#xD83D;&#65; &#65;&#56832; &#56832;&#55357;",
    "&amp &lt x &#65 &#x41 &unknown; &; &#; &#x; & amp;",
    "AT&T R&D a&b a & b &&& &amp;amp;",
    "a < b > c a<b a>b <<>> < p>x</ p>",
    "<a href=\"http://example.com/?a=1&amp;b=2\" title='x > y'>link</a>",
    "<img src=x alt=\"a<b\"><input value='&lt;'/>text",
    "<div\nclass=\"c\"\n>multi line tag</div\n>",
    "<UNKNOWN>x</UNKNOWN> <custom-tag attr>y</custom-tag>",
    "<p>para</p><div>div</div><h1>h</h1><li>li</li><td>td</td><span>s</span><em>e</em>",
    "unclosed <b attr=\"value",
    "unclosed <b attr='value",
    "tag at end <p",
    "end tag at end </p",
    "bang at end <!",
    "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\">",
    "<script>unterminated script",
    "<style>unterminated style",
    "<![CDATA[unterminated cdata",
    "<!--#include unterminated ssi",
    "&#x41",
    "&#65",
    "&amp",
    "&#",
    "&",
    "<",
    "</",
    "x &#x1F600 y",
    "<b>bold</b><i>it</i><u>u</u><s>s</s><BR><P>",
    "<script><!-- if (a) { b('</script>') } --></script>after",
    "<script>'unterminated string</script> after",
    "<script>\"x\" 'y' /* z */ // w\n</script>",
    "<style>/* <style> */ p:after { content: '</style>'; }</style>z",
    "<p title=\"&quot;q&quot;\">&lt;tag&gt;</p>",
    "été <b>café</b> \U0001F600 <i>中文</i>",
    "<table><tr><td>1</td><td>2</td></tr></table>",
    "<?php echo '<p>'; ?> after php",
    "<% asp %> <%= expr %> jsp",
    "line1\r\n<br>\r\nline2",
    "<p >spaced</p > < p>notag",
    "<a\thref=x>tab</a>",
    "<<p>>",
    "<p/><p />self",
    "</br/>",
    "&nbsp;&nbsp;&nbsp;x",
    "<input disabled><option selected>o</option>",
    "<br><br><br>",
    "<!---->empty<!-- -->comments",
    "<!--->odd-->x",
    "<!-- a -- b -->c",
]

HTML_LONG = [
    "<p>" + "x " * 9000 + "</p>",
    "a" * 16380 + "<b>bold</b>" + "z" * 10,
    "<!-- " + "c" * 20000 + " --> after",
    "<script>" + "s" * 17000 + "</script>after",
    ("<b>t</b> &amp; " * 2000),
    "<p title=\"" + "t" * 17000 + "\">x</p>",
    "&#x41;" * 3000,
]

ESCAPED_TAGS = [
    ("br", "br"),
    ("BR-p", "BR,p"),
    ("script", "script"),
    ("style", "STYLE"),
    ("b-i", "b, i"),
    ("all", "SCRIPT STYLE br p div b"),
    ("empty", ""),
    ("commas", ",,"),
    ("unknown", "nosuchtag"),
    ("mixed-case", "Div,sPaN"),
]


def fuzz_from(seed, count, fragments, max_parts=30):
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        parts = [rng.choice(fragments) for _ in range(rng.randint(0, max_parts))]
        out.append("".join(parts))
    return out


URL_FRAGMENTS = ["http://", "https://", "ftp://", "www.", ".com", ".org", ".co.uk", ".museum", ".xn--p1ai", "@", ".",
                 "/", "?", "#", "&", "=", "%20", ":", "8080", "-", "_", "~", "+", "!", "$", "'", "(", ")", "*", ",",
                 ";", "[", "]", " ", "example", "user", "a", "Z", "1", "42", "é", "中", "\U0001F600", "mailto:",
                 "\t", "\n", "..", "@@", "localhost", "192.168.0.1"]
WIKI_FRAGMENTS = ["[[", "]]", "[", "]", "|", "''", "'''", "'", "==", "=", "{{", "}}", "{", "}", "Category:", "Image:",
                  "http://example.com", " ", "\n", "word", "Foo", "1", "<ref>", "</ref>", "*", "#", ":", "é",
                  "中", "a.b", "x@y.com"]
HTML_FRAGMENTS = ["<", ">", "</", "/>", "<!--", "-->", "<!", "&", ";", "#", "x", "X", "amp", "lt", "nbsp", "AMP", "#65",
                  "#x41", "#xD83D", "#xDE00", "#55357", "#56832", "<br>", "</br>", "<p>", "</p>", "<b>", "</b>",
                  "<script>", "</script>", "<style>", "</style>", "'", "\"", "=", " ", "\n", "a", "b", "1", "<![CDATA[",
                  "]]>", "<?", "?>", "é", "\U0001F600", "<div class=", "/*", "*/", "//", "<%", "%>", "-", "!"]


def length_cases(tokenizer, versions):
    cases = []
    for version in versions:
        for length in ["0", "1", "2", "3", "4", "5", "6", "10", "254", "255", "256", "-1", "4096", "4097", "2147483647"]:
            props = {"luceneMatchVersion": version, "maxTokenLength": length}
            cases.append(analyzer("%s-%s-max-%s" % (tokenizer, version, length), tokenizer, props, inputs=LENGTH_INPUTS))
    for value in ["abc", "", " 3", "+3", "0x10", "3.5", "99999999999"]:
        cases.append(analyzer("%s-max-bad-%s" % (tokenizer, value.replace(" ", "_")), tokenizer, {"maxTokenLength": value}, inputs=["x"]))
    cases.append(analyzer("%s-unknown-param" % tokenizer, tokenizer, {"maxTokenLen": "5"}, inputs=["x"]))
    return cases


def family_standard_tokenizers():
    cases = []
    fuzz = fuzz_inputs(7301, 40) + fuzz_from(7302, 40, URL_FRAGMENTS)
    inputs = CORPUS + URL_EMAIL + LONG + fuzz
    for version in GRAMMAR_VERSIONS:
        cases.append(analyzer("standard-%s" % version, "standard", {"luceneMatchVersion": version}, inputs=inputs))
    cases.extend(length_cases("standard", LENGTH_VERSIONS))
    return cases


def family_classic_tokenizers():
    cases = []
    fuzz = fuzz_inputs(7311, 40) + fuzz_from(7312, 40, URL_FRAGMENTS)
    inputs = CORPUS + URL_EMAIL + LONG + fuzz
    for version in ["3.0", "3.6", "4.7"]:
        cases.append(analyzer("classic-%s" % version, "classic", {"luceneMatchVersion": version}, inputs=inputs))
    cases.extend(length_cases("classic", ["3.0", "4.7"]))
    filters = [
        ("classic-filter", "classic", [("Classic", {}, {})]),
        ("classic-filter-on-standard-30", "standard", [("Classic", {}, {})]),
        ("classic-filter-on-standard-47", "standard", [("Classic", {}, {})]),
        ("standard-filter-30-on-classic", "classic", [("Standard", {"luceneMatchVersion": "3.0"}, {})]),
        ("standard-filter-31-on-classic", "classic", [("Standard", {"luceneMatchVersion": "3.1"}, {})]),
        ("standard-filter-47-on-classic", "classic", [("Standard", {}, {})]),
        ("standard-filter-30-on-standard-30", "standard", [("Standard", {"luceneMatchVersion": "3.0"}, {})]),
        ("standard-filter-30-on-whitespace", "whitespace", [("Standard", {"luceneMatchVersion": "3.0"}, {})]),
        ("classic-filter-on-whitespace", "whitespace", [("Classic", {}, {})]),
        ("classic-filter-then-lowercase", "classic", [("Classic", {}, {}), ("LowerCase", {}, {})]),
        ("classic-filter-unknown-param", "classic", [("Classic", {"foo": "1"}, {})]),
        ("standard-filter-unknown-param", "classic", [("Standard", {"foo": "1"}, {})]),
    ]
    filter_inputs = CORPUS[:32] + URL_EMAIL + fuzz[:20] + ["O'Reilly's JOHN'S it's 's ' I.B.M. U.S.A. a.b. X.'S"]
    for ident, tokenizer, chain in filters:
        props = {"luceneMatchVersion": "3.0"} if ident.endswith("-30") or ident.endswith("-30-on-classic") else {}
        cases.append(analyzer(ident, tokenizer, props, filters=chain, inputs=filter_inputs))
    return cases


def family_url_email_tokenizers():
    cases = []
    fuzz = fuzz_inputs(7321, 40) + fuzz_from(7322, 80, URL_FRAGMENTS)
    inputs = CORPUS + URL_EMAIL + LONG + fuzz
    for version in GRAMMAR_VERSIONS:
        cases.append(analyzer("uax29-%s" % version, "uax29urlemail", {"luceneMatchVersion": version}, inputs=inputs))
    cases.extend(length_cases("uax29urlemail", LENGTH_VERSIONS))
    return cases


def family_wikipedia_tokenizer():
    cases = []
    fuzz = fuzz_from(7331, 60, WIKI_FRAGMENTS)
    inputs = WIKI + CORPUS + URL_EMAIL + LONG[:4] + fuzz
    cases.append(analyzer("wikipedia", "wikipedia", inputs=inputs))
    cases.append(analyzer("wikipedia-30", "wikipedia", {"luceneMatchVersion": "3.0"}, inputs=WIKI))
    cases.append(analyzer("wikipedia-unknown-param", "wikipedia", {"tokenOutput": "1"}, inputs=["x"]))
    cases.append(analyzer("wikipedia-lowercase", "wikipedia", filters=[("LowerCase", {}, {})], inputs=WIKI))
    cases.append(analyzer("wikipedia-after-htmlstrip", "wikipedia", char_filters=[("HTMLStrip", {}, {})], inputs=WIKI + HTML[:20]))
    return cases


def family_html_strip():
    cases = []
    fuzz = fuzz_from(7341, 120, HTML_FRAGMENTS)
    inputs = HTML + HTML_LONG + CORPUS + fuzz
    strip = [("HTMLStrip", {}, {})]
    for tokenizer in ["whitespace", "keyword", "standard", "classic", "uax29urlemail", "letter"]:
        cases.append(analyzer("htmlstrip-%s" % tokenizer, tokenizer, char_filters=strip, inputs=inputs))
    for ident, tags in ESCAPED_TAGS:
        for tokenizer in ["whitespace", "keyword"]:
            chars = [("HTMLStrip", {"escapedTags": tags}, {})]
            cases.append(analyzer("htmlstrip-escaped-%s-%s" % (ident, tokenizer), tokenizer, char_filters=chars,
                                  inputs=HTML + fuzz[:40]))
    twice = [("HTMLStrip", {}, {}), ("HTMLStrip", {}, {})]
    cases.append(analyzer("htmlstrip-twice-whitespace", "whitespace", char_filters=twice, inputs=HTML + fuzz[:40]
                          + ["&amp;lt;b&amp;gt;x&amp;lt;/b&amp;gt;", "&lt;p&gt;y&lt;/p&gt;"]))
    cases.append(analyzer("htmlstrip-twice-keyword", "keyword", char_filters=twice, inputs=HTML + fuzz[:40]))
    cases.append(analyzer("htmlstrip-unknown-param", "whitespace", char_filters=[("HTMLStrip", {"foo": "x"}, {})], inputs=["x"]))
    cases.append(analyzer("htmlstrip-version-30", "whitespace", char_filters=[("HTMLStrip", {"luceneMatchVersion": "3.0"}, {})],
                          inputs=HTML[:20]))
    cases.append(analyzer("htmlstrip-lowercase-filter", "standard", char_filters=strip, filters=[("LowerCase", {}, {})],
                          inputs=HTML + HTML_LONG[:2]))
    c = analyzer("htmlstrip-many-fields", "whitespace", char_filters=strip, inputs=HTML[:10])
    c.field("other").inputs(HTML[10:20]).field("f").inputs(HTML[20:30])
    cases.append(c)
    return cases


FAMILIES = {
    "standard-tokenizers": family_standard_tokenizers,
    "classic-tokenizers": family_classic_tokenizers,
    "url-email-tokenizers": family_url_email_tokenizers,
    "wikipedia-tokenizer": family_wikipedia_tokenizer,
    "html-strip": family_html_strip,
}
