"""Writes inputs.tsv for Oracle.java: one case per line, chain TAB text.

A text written as "#hex:" and UTF-16 code units in hex carries characters a
plain line cannot (controls, unpaired surrogates).
"""
import sys

cases = [
    # QI section 8.5 #15, and the texts Oak's own tests use.
    r"full\:jcr\:title:fox", r"full\\:jcr\\:title:fox", "full:title:fox", "fox", ":fulltext:fox",
    r"\:fulltext:fox", "jcr\\:title:fox", "fox AND", "(fox", "fox)", "fox]", "*:*", "*:* -fox",
    # Booleans, operators and modifiers.
    "a b", "a AND b", "a OR b", "a && b", "a || b", "+a -b", "!a", "NOT a", "a NOT b", "-a",
    "a AND NOT b", "a AND -b", "a OR -b", "a OR +b", "+a OR b", "-a OR b", "-a AND b", "a AND b OR c",
    "a OR b AND c", "a b AND c", "(a b) c", "(a)", "((a))", "(a)^2", "(a^3)^2", "(a b)^2", "(a b)^2.5",
    "()", "(", ")", "a)", "(a", "", "   ", "AND", "OR", "NOT", "a AND", "a OR", "a NOT", "AND a", "OR a",
    "NOT NOT a", "+", "-", "!", "+ a", "- a", "! a", "a + b", "a - b", "a ! b", "a +b", "a-b", "+-a",
    "-+a", "++a", "a AND AND b", "a OR OR b", "(a OR b) AND c", "-(a b)", "+(a b)", "!(a)",
    "a (b OR c)", "(-a)", "(+a)", "(a)(b)", "a^2(b)", "(a))", "((a)", "( a )", "(a b c)", "a OR (b",
    "a AND (b OR c) AND d", "+a +b +c", "-a -b", "a -b c", "a AND b c", "a OR b c", "NOTa", "ANDY",
    "ORx", "AND*", "a &&b", "a&&b", "&", "&&&", "|", "||a", "a|b", "a||", "a && || b",
    # Fields.
    "x:a", "x:(a b)", "x:(a OR b)^2", 'x:"a b"', "*:a", "x:*", "*", "a:*", r"\*:a", r"x\:y:a", "x:",
    ":a", "x:y:z", "x: a", "x :a", "x:+a", "x:-a", "x:(+a -b)", "X:a", "x:A", "*:*^2", "x:*:*",
    r"x\ y:a", r"x\u0041:a", r"x\u00:a", "x::a", "a:b c:d", "x:[a TO b]", "x:/a.c/", "x:a~1",
    "x:a*", "x:?a", "x:a^2", "(x:a)", "x:(y:a)", "*:a*", "*:?", "*:**", "*:\"a\"", "**:a",
    # Wildcards and prefixes.
    "a*", "A*", "*a", "?a", "a?", "a*b", r"a\*", r"\**", "a*b*", "**", "*?", r"a\\*", "Foo?Bar",
    "İ*", "fO*", "a*^2", "a*~2", "a?~", "wi-fi*", "foo-bar?", r"a\-b*", "a+b*", r"\?*", r"a\?", "a**",
    "ab*c", "?", "??", "a?b", r"a\u0041*", r"\u0041*", "a\u00e9*", "*^2", "a*b?c*",
    # Regular expressions.
    "/abc/", "/a[b-c]+/", "/(a/", "/[c-a]/", "/<a>/", "/a{2,1}/", "/AB/", r"/a\/b/", r"/a\u0062/",
    r"/a\u00zz/", "/abc", "/a/^2", "/a/~2", "/a{99999999999}/", "//", "/<1-5>/", "/<5-1>/", "/a.c/",
    "/a|b/", "/a&b/", "/~a/", "/a@/", "/#/", '/"ab"/', "/[^a]/", "/a{2}/", "/a{2,}/", "/()/",
    "/a/ b", "a /b/", "/a/b/", "/a//b/", r"/a\\/", r"/a\\/b/", "/ /", "/a b/", "/[/", "/a)/",
    "/a{,2}/", "/<1-a>/", "/<00-99>/", "/\\/", "/" + "(" * 10 + "a" + ")" * 10 + "/", "/É/",
    "/[A-Z]/", "/a~/", r"/\\/", "/a\nb/",
    # Fuzzy.
    "a~", "a~0.5", "a~1", "a~2", "a~3", "a~1.5", "a~-1", "a~NaN", "a~Infinity", "a~2147483648",
    "a~1e10", "abcdef~0.5", "abcdef~0.75", "a~0", "a~0.0", "A~", "a~^2", "a^2~", "a~1^2", "a~foo",
    "a~2f", "a~0x1p1", "a~1.", "a~.5", "a~+1", "a~1~2", "~a", "a ~", "a~ b", "a~0.99", "ab~0.1",
    "foo-bar~", "x~2.0", "a~1.0", "abcdefghij~0.5", "İ~", "\U0001F600ab~0.5", "a~-0.0", "a~1d",
    # Phrases.
    '"a b"', '"a"', '""', '" "', '"a-b"', r'"a \"b\" c"', '"abc', r'"a\"', '"wi-fi network"', '"..."',
    r'"a\u0062"', r'"\u00"', '"a b"~2', '"a b"~', '"a b"~2.7', '"a b"~-1', '"a b"~x', '"a b"^2~1',
    '"a b"~2^3', '"a b"^0.5', '"A B"', '"a b c"~1', '"a b"~NaN', '"a b"~1e10', '"a b"~-1e10',
    '"a"~2', '"a b" c', 'a "b c"', '"a" "b"', '""~2', '"a b"~2~3', '"a\tb"', '"a\nb"',
    # Ranges.
    "[a TO b]", "{a TO b}", "[a TO b}", "{a TO b]", "[a b]", "[A TO B]", "[* TO b]", "[a TO *]",
    "[* TO *]", '["a b" TO c]', r"[a\ b TO c]", "[1/1/2000 TO 12/31/2000]", "[01/02/03 TO 4/5/06]",
    "{1/1/2000 TO 1/2/2000}", "[1/1/2000 TO 1/2/2000}", "[Jan 1, 2000 TO c]", "[a TO]", "[TO TO TO]",
    "[a TO b TO c]", "[a", "[a TO", "[ a TO b ]", "[a\tTO b]", "[a TO b] c", '["" TO c]', r"[a\ TO b]",
    r"[a\]b TO c]", r"[\u0041 TO b]", r"[\u00 TO b]", "[a TO b]^2", "[a TO b]^", "[a TO b]~2",
    '["a" TO "b"]', r'["a\"b" TO c]', '["a', "[a TO b c]", "[a TO TO b]", "[TO a]", "[a TOb]",
    "[aTO b]", "[a TO b ]", "[a　TO b]", "[İ TO z]", "{* TO *}", "[** TO b]", '[" TO c]',
    "[2000-01-01 TO 2000-12-31]", "[1/1/00 TO 1/1/99]", "[12/31/1999 TO 1/1/2000]", "[13/45/2000 TO b]",
    "[a TO b]]", "[a TO b}}", "[]", "[ ]", "{}", "[a]", "[a TO b", "[a TO b ", "[a\nTO b]",
    # Boosts.
    "a^2", "a^2.5", "a^0", "a^", "a^b", "a^ 2", "a^2^3", "a^-1", "a^.5", "a^1.", "a^1.5.2", '"a"^2',
    "a^0.0", "a^99999999999999999999999999999999999999999", "a^01", "a^2 b^3", "(a)^", "(a)^b",
    "a^2b", "x:a^2", "a^2~1^3",
    # Analysis.
    "foo-bar", "Foo", "U.S.A.", "don't", "中文测试", "foo_bar", "a1b2", "C++", "foo@bar.com", "...",
    ".", "İ", r"a\u0062", r"a\u00", r"a\u00zz", r"a\\b", "a\\", "\\", r"a\ b", "a　b", "a\tb",
    "a\nb", "a\r\nb", "foo-bar baz", "1-2-3", "a]", "a}", "]", "}", "a{", "a[", "a\"", "\"", "a:",
    "a b:", "PowerShot500", "wi-fi", "x\u00e9]", "é]", "a ]", "a\u2028b", r"\u0041", r"\u004", r"\u", "a\\ ",
    r"\ ", r"\(a\)", r"a\:", "<a>", "a=b", "a<b", "ß", "ǅ", "Σ", "ΣΑ", r"\+a", r"\-a", "+\\-a",
    "a+", "a-", "a+b", "a!", "a!b", "!a!", "a~b~c", "a^~", "~", "~2", "^2", "^", ":", "*:", "?:a",
    "a?:b", "a*:b", "/a/:b", "\"a\":b", "[a TO b]:c", "(a):b", "x:(a):b", "&&:a", "AND:a", "TO",
    "TO:a", "a TO b",
]

def utf16(text):
    data = text.encode("utf-16-be")
    return [int.from_bytes(data[i:i + 2], "big") for i in range(0, len(data), 2)]


def line(chain, text):
    if any(ord(ch) < 0x20 for ch in text):
        return "%s\t#hex:%s" % (chain, " ".join("%x" % u for u in utf16(text)))
    return "%s\t%s" % (chain, text)


out = [line("default", c) for c in cases]
for c in ["foo-bar", '"foo-bar baz"', "wi-fi network", "foo-bar*", '"foo-bar"', "a-b-c", '"x a-b-c y"',
          "PowerShot500", '"PowerShot 500"', "foo-bar baz", "(foo-bar)^2", r"a\:b", "+foo-bar", "-foo-bar",
          "foo-bar~1", "x:foo-bar", '"a-b"~2', "a-b^2"]:
    out.append(line("original", c))
for c in ["a-b-c-d-e", '"a b c d e"', "a b c d e", "a-b c-d-e"]:
    out.append(line("limit3", c))
# Unpaired surrogates and controls.
for units in ["61 d800 62", "61 5c 75 64 38 30 30", "61 0a 62", "5d 0a", "61 5c 0a", "5d 0d", "22 61 0a",
              "61 5e 0a", "d800 2a", "2f d800 2f", "78 d800 3a 61", "5b d800 20 54 4f 20 62 5d", "22 d800 22",
              "61 7e d800", "dc00", "61 0 62", "5d 0", "22 0", "5d 7f", "5d 8", "5d c", "5d 27", "5d 5c",
              "28 61 0a 0a 29 29", "61 3000", "5b 61 3000 54 4f 20 62 5d", "61 5e 3000", "2b 3000 61",
              "2b 09 61", "2d 0a 61", "21 0d 61", "61 0b 62", "61 0c 62", "61 85 62", "61 a0 62"]:
    out.append("default\t#hex:" + units)
# The boolean clause limit, 1024.
words = lambda n, sep=" ": sep.join("w%d" % i for i in range(n))
out.append("default\t" + words(1024))
out.append("default\t" + words(1025))
out.append("default\t" + words(1025, " OR "))
out.append("default\t" + words(1024, "-"))
out.append("default\t" + words(1025, "-"))
out.append("default\tx " + words(1025, "-"))
out.append("default\t(" + words(1025) + ")^2")
out.append("default\t(" + words(1025) + ") b")
out.append("default\t" + " ".join("t%d*" % i for i in range(1024)))
out.append("default\t" + " ".join("t%d*" % i for i in range(1025)))
out.append("default\t" + words(1025) + " (")
out.append("default\t" + "a " * 1024 + "AND ...")
out.append("default\t" + "a " * 1023 + "... b")
out.append("default\t\"" + words(2000) + "\"")
out.append("default\t" + "... " * 2000 + "a")
# Nesting well inside froe's bound.
for depth in [10, 100, 499, 500]:
    out.append("default\t" + "(" * depth + "a" + ")" * depth)
out.append("default\t" + "(" * 100 + "a")
out.append("default\t" + "+(" * 100 + "a" + ")" * 100)
out.append("default\t" + "(" * 100 + "a" + ")" * 100 + "^2")

with open(sys.argv[1], "w", encoding="utf-8") as f:
    for entry in out:
        f.write(entry + "\n")
print(len(out))
