import sys

F = ":fulltext"
cases = [
    "hello world", '"hello world"', "hello OR world", "-hello world", "-hello", "a\\:b", "foo^2 bar",
    "a b OR c", "a and b", "a OR b", "*oo", "f?o", "foo~", "foo-bar", "x\\/y", "x\\=y", '"a b"~2', "a OR",
    "...", "!", "hello !", "hello ...", "[a TO c]", "x<5", "androID",
    "a OR b c", "(a OR b) c", "a -b", "a OR -b", "+a", "+a b", "-a -b", "(a b)^2", "(a)^3", "((a))", "a^0.5",
    "a^2^3", "a~0.5", "a~1.5", "a~3", "a~0", "foo~1", "fo*~", '"a"', '"a b"^2', '"a b"~', '"a-b"', '"wi-fi network"',
    "a\\*", "a\\*b*", "foo*bar\\*", "*", "**", "?", "a?*", "*a*", "{a TO c}", "[a c]", "[* TO c]", "[\\* TO c]",
    "[a TO *]", '["a b" TO c]', "[A TO C]^2", "x<=5", "x>5", "x>=5", 'x<"a b"', "x< (", "x<", "]", "}", "a ]",
    '"abc', "abc\\", "a^", "a^b", "a^ 2", "/abc/", "/ab\\/c/", "/abc", "ab/", "a AND b", "a && b", "a || b",
    "!a", "a NOT b", "NOT", "(a", "a)", "()", "", "   ", "a　b", "a\tb", "AND", "OR", "a OR OR b",
    "foo-bar baz", "1-2-3", "U.S.A.", "don't", "İst*", "İ~", "[İ TO z]", '"İ"', "FOO",
    "wi-fi*", "a\\:b\\:c", "a\\u0062", "a\\u00", "a\\u00zz", "a\\\\b", 'a\\"b', '"a\\"b"', "x\\ y",
    "a\\?b*", "-(a b)", "+(a OR b)", "-(a)", "(a OR b)^2", "((a b) c)", "a (b OR c)", "a OR (b c)", "(-a)", "(+a)",
    "a OR b OR c", "a b c", "(a b) OR (c d)", "a^2 OR b", "Foo*", "fOO?bar", "FOO~1", "[B TO d}", "{* TO *}", "[a TO b]",
    "a~2.0", "a~1", "a~0.0", "a~1.0", "a~", "\"\"", "\" \"", '"..."', '"a ... b"', "x*y?z", "ab*c", "a*b*", "ab**",
    "\\*", "\\*a", "a\\-b", "-", "+", "a -", "a +", "a + b", "a - b", "a~0.25", "hello^2.5 world^0.1",
    "(hello world)^2.0", "x:y", "x\\<5", "x<\\5", "x<5^2", "a­b", "ab́c", "中文测试",
    "日本語", "a1b2", "foo_bar", "foo.bar", "foo@bar.com", "http\\://x.org/a", "C++", "c#", "$100",
    "100%", "a'b", "'a b'", "a OR (b", "(a OR b", "(a b))", "a~b", "a^0", "a^1", "a^1.0", '"a b"^0.5~2', "a~2^3",
    "a^3~2", "a~2^3~1", "[a TO b] OR c", "a -[b TO c]", 'x>="q r"', '["a" TO "b"]', "[a\\]b TO c]", "{a TO c]",
    "[a TO c}", "a\\u0041b*", "\\u0041*", "*\\u0041", "A\\*", "İ*", "aaa*bbb\\?", "a^99999999999999999999999999999999999999999",
    "a~99999999999", "a~2147483648", '"a b"~99999999999', "[a\tTO c]", "[a TO\tc]", "[　a TO c]", "[TO TO TO]",
    "[a TOc]", "[aTO c]", "[\"a\"b TO c]", '["" TO c]', '[" TO c]', "[a TO c", "[a", "x<a b", "x<=\"\"", "x>*",
    "x<*", "x>\\*", "a OR -", "OR a", "a OR", "(a OR) b",
]
lines = []
for c in cases:
    lines.append("default\t%s\t%s" % (F, c))
for c in ["foo*", "Foo*", "hello world", "hello", "[a TO c]", "x<5"]:
    lines.append("default\tfull:title\t%s" % c)
lines.append("default\tsimtags\thello")
lines.append("default\tfull:a\tx")
lines.append("default\tfull:b\t-y")
lines.append("default\t_plain\ta b")
for c in ["foo-bar", '"foo-bar baz"', "wi-fi network", "foo-bar*", '"foo-bar"', "a-b-c", '"x a-b-c y"',
          "PowerShot500", '"PowerShot 500"', "foo-bar baz", "(foo-bar)^2"]:
    lines.append("original\t%s\t%s" % (F, c))
for c in ["a-b-c-d-e", '"a b c d e"', "a b c d e", "a-b c-d-e"]:
    lines.append("limit3\t%s\t%s" % (F, c))
lines.append("default\t%s\t%s" % (F, " ".join("w%d" % i for i in range(1024))))
lines.append("default\t%s\t%s" % (F, " ".join("w%d" % i for i in range(1025))))
lines.append("default\t%s\t%s" % (F, " OR ".join("w%d" % i for i in range(1025))))
lines.append("default\t%s\t%s" % (F, "-".join("w%d" % i for i in range(1025))))
lines.append("default\t%s\t%s" % (F, "x " + "-".join("w%d" % i for i in range(1025))))
lines.append("default\t%s\t%s" % (F, " ".join("t%d*" % i for i in range(1018))
                                     + " q\\:r \"p q\" [a TO b] f~1 -z (y)^2 ? \"s\"~2 x<5"))
lines.append("default\t%s\t%s" % (F, "(" + " ".join("w%d" % i for i in range(1025)) + ")^2"))
lines.append("default\t%s\t%s" % (F, " ".join("İ%d*" % i for i in range(1025))))
lines.append("default\t%s\t#hex:61 d800 62" % F)
lines.append("default\t%s\t#hex:61 5c 75 64 38 30 30" % F)
lines.append("default\t%s\t#hex:61 0a 62" % F)
lines.append("default\t%s\t#hex:5d 0a" % F)
lines.append("default\t%s\t#hex:61 5c 0a" % F)
lines.append("default\t%s\t#hex:5d 0d" % F)
lines.append("default\t%s\t#hex:22 61 0a" % F)
lines.append("default\t%s\t#hex:61 5e 0a" % F)
# Several terms at one position: indexOriginalTerm keeps "a:b" beside its parts.
for c in ["a\\:b", '"a\\:b"', '"a\\:b c"', '"x a\\:b y"', "a\\:b\\:c", '"a\\:b\\:c"', "x a\\:b", "(a\\:b)^2",
          "a\\:b OR c", "-a\\:b", "+a\\:b c", '"a\\:b"~3', '"a\\:b"^2', "a.b", '"a.b c"', "don't", '"don\'t stop"',
          "U.S.A.", '"U.S.A. x"', "x.y.z*", "a_b", '"a_b"', "wi\\:fi\\:net x"]:
    lines.append("original\t%s\t%s" % (F, c))
for c in ['"a\\:b c d"', "a\\:b\\:c\\:d", '"x y a\\:b"']:
    lines.append("original3\t%s\t%s" % (F, c))
for c in ["a.b", '"a.b c"', "a\\:b OR c", "-a\\:b", "+a\\:b c", "(a b) (c d) OR e", "a AND b OR c AND d",
          "a OR b AND c", "+a OR -b", "a AND -b", "-a AND -b", "(a OR b) AND c", "a AND (b OR c)", "x:a y:b",
          "x:(a b)", "x:\"a b\"", "x:[a TO b]", "x:a* y:b?", "*:*", "*:* a", "x=a", "x\\:y:z", "/a/^2", "/a/~",
          "/A.b/", "x:/a/", "a^2^3", "\"a\"^2~1", "\"a b\"~2^3", "[a TO b]^2^3", "a~1^2", "a~0.5^2", "a~^2",
          "a~1.", "a~1.x", "&&", "&&b", "a &&& b", "||", "a ||| b", "ANDY", "NOTa", "ORb", "a NOTb", "!!a",
          "--a", "+-a", "a\\", "\\", "\\\\", "\\u0041", "a\\u", "\"\\u0041 b\"", "[\\u0041 TO b]", "x<\\u0041",
          "[a TO b", "[a TO b}^", "[a TO b}^x", "{a TO b}^2", "[a\\ b TO c]", "[\"a\\\"b\" TO c]", "[\"\\\"\" TO c]",
          "[a b]", "[a TO TO]", "[TO a]", "x>=a", "x>a*", "x<=a?", "x<a~", "x<a^2", "x<\"a\"", "x< a",
          "x <a", "a:", "a: b", ":a", "=a", "a=", "\"a b", "\"a b\" c\"", "a\"b", "a(b", "a)b", "a b)",
          "(((a)))^2", "((a b))^2", "-(-a)", "+(+a)", "a -(b c)", "a +(b c)", "(a) (b)", "((a) (b))"]:
    lines.append("default\t%s\t%s" % (F, c))
# A too-many-clauses message that quotes escaped bounds, fuzzy terms and wildcards.
lines.append("default\t%s\t%s" % (F, " ".join("t%d*" % i for i in range(1018))
                                     + ' [a\\:b TO "c d"] [\\-x TO and] {AND TO "o r"} f\\(o~1 z\\~y~ a\\*b* "q\\"r"'))
with open(sys.argv[1], "w", encoding="utf-8") as out:
    out.write("\n".join(lines) + "\n")
print(len(lines))
