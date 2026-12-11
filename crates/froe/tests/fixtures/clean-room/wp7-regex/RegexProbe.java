// WP7 behaviour probe: what java.util.regex answers on the pinned image, for
// the clean-room regex engine (docs/clean-room/spec-java-regex.md §12).
//
// Public API only (process.md §2.1.5): Pattern.compile, Pattern.matcher,
// Matcher.matches/lookingAt/find/start/end/groupCount, the
// PatternSyntaxException message, and java.lang.Character case mappings.
//
//   java RegexProbe.java cases              hand-picked edge cases and syntax sweeps
//   java RegexProbe.java case               case-insensitive partner sets (P-case)
//   java RegexProbe.java props              property and shorthand membership dumps
//   java RegexProbe.java lookbehind         which lookbehind bodies compile (grid)
//   java RegexProbe.java followup           questions the seeded fuzz raised (quotes, classes,
//                                           lookbehind measuring, (?c), empty iterations)
//   java RegexProbe.java fuzz SEED COUNT    COUNT random patterns, each over several subjects
//
// Row format. case_id is `<family>/<n or label>`. The input column is
// `OP:N:` + escape(pattern) + escape(subject), N being the length of
// escape(pattern) in characters. OP is one of
//   c  compile only: result `groups=<groupCount>`;
//   m  matches() on a fresh matcher: the spans `s-e` of groups 0..groupCount
//      joined by `,` (`_` for an unset group), or `F`;
//   l  lookingAt() on a fresh matcher, the same form;
//   f  successive find() calls on one fresh matcher until one returns false
//      or 12 matches were found: each match's spans, then `F` if the last
//      call returned false, joined by single spaces.
// Whatever OP, a throw (at compile or while matching) is an exception row.
//
// Dump rows (modes `case` and `props`) use OP m with an empty subject and
// write as result the matched code points as comma-separated upper-case hex
// ranges `A-B` (a single code point is `A`); `-` stands for the empty set.
// In mode `case` the result of a partner-set row (family `ci-*`) is the
// sorted list of matched code points among the candidates, in the same
// range form.
//
// Fuzz rows whose outcome is StackOverflowError are not written.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.SplittableRandom;
import java.util.TreeSet;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public class RegexProbe {
    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 1 && arguments[0].equals("cases")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).cases();
            }
        } else if (arguments.length == 1 && arguments[0].equals("case")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).caseSets();
            }
        } else if (arguments.length == 1 && arguments[0].equals("props")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).props();
            }
        } else if (arguments.length == 1 && arguments[0].equals("followup")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).followup();
            }
        } else if (arguments.length == 1 && arguments[0].equals("grids")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).grids();
            }
        } else if (arguments.length == 1 && arguments[0].equals("lookbehind")) {
            try (Vectors vectors = new Vectors("RegexProbe")) {
                new RegexProbe(vectors).lookbehindGrid();
            }
        } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("RegexProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "regex-grammar/SplittableRandom");
                new RegexProbe(vectors).fuzz(new SplittableRandom(seed), count);
            }
        } else {
            throw new IllegalArgumentException("usage: cases | case | props | lookbehind | followup | grids | fuzz SEED COUNT");
        }
    }

    final Vectors vectors;
    final Map<String, Integer> counters = new HashMap<>();
    final Set<String> seen = new java.util.HashSet<>();

    RegexProbe(Vectors vectors) {
        this.vectors = vectors;
    }

    // ---- outcome and row helpers ----

    static String input(char op, String pattern, String subject) {
        String escaped = Vectors.escape(pattern);
        return op + ":" + escaped.length() + ":" + escaped + Vectors.escape(subject);
    }

    static String spans(Matcher matcher) {
        StringBuilder out = new StringBuilder();
        for (int group = 0; group <= matcher.groupCount(); group++) {
            if (group > 0) {
                out.append(',');
            }
            if (matcher.start(group) < 0) {
                out.append('_');
            } else {
                out.append(matcher.start(group)).append('-').append(matcher.end(group));
            }
        }
        return out.toString();
    }

    static String outcome(char op, String pattern, String subject) {
        Pattern compiled = Pattern.compile(pattern);
        Matcher matcher = compiled.matcher(subject);
        switch (op) {
            case 'c':
                return "groups=" + matcher.groupCount();
            case 'm':
                return matcher.matches() ? spans(matcher) : "F";
            case 'l':
                return matcher.lookingAt() ? spans(matcher) : "F";
            case 'f': {
                List<String> parts = new ArrayList<>();
                int found = 0;
                while (true) {
                    if (found == 12) {
                        break;
                    }
                    if (!matcher.find()) {
                        parts.add("F");
                        break;
                    }
                    parts.add(spans(matcher));
                    found++;
                }
                return String.join(" ", parts);
            }
            default:
                throw new IllegalArgumentException("op " + op);
        }
    }

    /** One row of `family`, numbered within it; a repeated (op, pattern, subject) is skipped. */
    void add(String family, char op, String pattern, String subject) {
        String key = family + "\u0000" + op + "\u0000" + pattern + "\u0000" + subject;
        if (!seen.add(key)) {
            return;
        }
        int number = counters.merge(family, 1, Integer::sum);
        vectors.run(family + "/" + number, input(op, pattern, subject), () -> outcome(op, pattern, subject));
    }

    void addAll(String family, char op, String[] patterns, String[] subjects) {
        for (String pattern : patterns) {
            for (String subject : subjects) {
                add(family, op, pattern, subject);
            }
        }
    }

    static String hex(int point) {
        return Integer.toHexString(point).toUpperCase(Locale.ROOT);
    }

    static String ranges(List<Integer> points) {
        if (points.isEmpty()) {
            return "-";
        }
        StringBuilder out = new StringBuilder();
        int start = points.get(0);
        int previous = start;
        for (int index = 1; index <= points.size(); index++) {
            Integer point = index < points.size() ? points.get(index) : null;
            if (point != null && point == previous + 1) {
                previous = point;
                continue;
            }
            if (out.length() > 0) {
                out.append(',');
            }
            out.append(hex(start));
            if (previous != start) {
                out.append('-').append(hex(previous));
            }
            if (point != null) {
                start = point;
                previous = point;
            }
        }
        return out.toString();
    }

    // ---- mode cases ----

    static final String[] PREFIXES = {
        "", "ab", "\ud83d\ude00", "\\Qx\\E", "\\Q\ud83d\ude00\\E", "(?x) ", "(?x) # note\n ", "a(",
        "\\Q(\\E", "[a]", "(?<n>a)",
    };

    void cases() {
        errors();
        truncated();
        quotes();
        syntax3();
        escapes();
        fixedPaths();
        graphemeBoundaries();
        lookbehinds();
        surrogates();
        anchors();
        wordBoundaries();
        backReferences();
        classes();
        flags();
        propertyNames();
        stack();
    }

    static final String[] ERRORS = {
        "(", "a(", "(a", "((a)", ")", "a)", "(a))", "[", "[a", "[]", "[^]", "[^", "[]a", "[z-a]", "[a-\\d]",
        "[a-\\s]", "[a-\\w]", "[a-\\D]", "[a-\\h]", "[a-\\v]", "[a-\\p{L}]", "[a-\\pL]", "[a-\\P{L}]",
        "[a-\\N{LATIN SMALL LETTER Z}]", "[a-\\x{7A}]", "[a-\\R]", "[a-\\X]", "[a-\\b]", "*", "+", "?", "a**",
        "a*?+", "a++*", "a?*", "a{1}*", "a{1}{2}", "x{2}{3}", "{1}", "(?i){2}", "(?i)*", "|*", "a|*", "(*)",
        "(?:*)", "{", "a{", "a{,2}", "a{1", "a{1,", "a{1,2", "a{2,1}", "a{99999999999}", "a{2147483648}",
        "a{2147483647}", "a{1,2147483648}", "a{1,2147483647}", "a{0x}", "x{a}", "a{ 1}", "a{1 }", "a{-1}", "\\",
        "a\\", "\\y", "\\E", "\\g", "\\i", "\\j", "\\l", "\\m", "\\o", "\\q", "\\C", "\\F", "\\I", "\\J", "\\K",
        "\\L", "\\M", "\\O", "\\T", "\\U", "\\Y", "\\0", "\\08", "\\09", "\\0400", "\\x", "\\x4", "\\xg1",
        "\\x{}", "\\x{110000}", "\\x{FFFFFFFFF}", "\\x{12", "\\x{g}", "\\x{ 41}", "\\u", "\\u004", "\\u00g1",
        "\\c", "\\N", "\\NA", "\\N{", "\\N{LATIN", "\\N{NO SUCH NAME}", "\\N{}", "\\N{ }", "\\p", "\\p{",
        "\\p{L", "\\p{}", "\\p{Foo}", "\\p{IsFoo}", "\\p{InFoo}", "\\p{isLatin}", "\\p{^L}", "\\p{sc=Foo}",
        "\\p{script=Foo}", "\\p{blk=Foo}", "\\p{block=Foo}", "\\p{gc=Foo}", "\\p{general_category=Foo}",
        "\\p{gc=lu}", "\\p{foo=bar}", "\\p{=L}", "\\p{gc=}", "\\p{sc=}", "\\p{L=}", "\\pX", "\\pz", "\\p{lu}",
        "\\P{Foo}", "\\P{IsFoo}", "\\P{InFoo}", "\\p{In}", "\\p{Is}", "\\p{IsL}", "\\p{Isfoo}", "\\p{ L}",
        "\\p{L }", "\\k", "\\ka", "\\k<", "\\k<a", "\\k<a>", "\\k<>", "\\k<1>", "(?<a>x)\\k<b>", "(?<a>x)\\k<a",
        "(?<", "(?<1a>x)", "(?<a", "(?<a-b>x)", "(?<a>x)(?<a>y)", "(?<\u00e9>x)", "(?<>x)", "(?<a b>x)",
        "(?<_a>x)", "(?", "(?$)", "(?@)", "(?#x)", "(?P<n>x)", "(?z)", "(?i", "(?i-", "(?-", "(?i)(?",
        "(?<=a*b+c|d", "(?<=a)(", "(?<=(a)\\1)b", "(a)(?<=\\1)b", "(?<=(?:a|b)+)c", "(?<=(?:a|b){1,2})c",
        "(?<=(?:ab|c)*)d", "(?<=(?:a|b)*)c", "(?<=a*)b", "(?<=\\X)a", "(?<=\\R)a", "(?<=(?<n>a)\\k<n>)b",
        "(?<!(a|bc)+)d", "(?<=(a+|b))c", "(?<=a{1,}b)c", "(?<=(?>a|b)+)c", "(?<=(?=a|b)+)c", "(?<=(a?)+)c",
        "[\\R]", "[\\X]", "[\\b]", "[\\B]", "[\\A]", "[\\z]", "[\\Z]", "[\\G]", "[\\1]", "[\\k<a>]", "[\\8]",
        "[\\Q]", "\\b{", "\\b{g", "\\b{x}", "\\b{}", "\\b{gg}", "\\b{G}", "[\\b{g}]", "\\B{g}", "\\Q\\E*",
        "[a&&]", "[[x]a&&]", "[a[x]&&]", "[&&]", "[&&a]", "[a&&&&b]", "[&&&&]", "[a&&[", "[a-[b]]", "[[a]-z]",
        "[a-]", "[-a]", "[a--]", "[\\d-]", "[\\p{L}-z]", "(?u", "(?ix:", "(?ix:a", "(?<=", "(?<!", "(?=", "(?!",
        "(?>", "(?:", "(?i:a", "a{1,2}{3}", "\\Q", "\\Qa", "a\\Q", "x\\E", "\\R+?*", "^**", "$?+",
        "(?x)a { 1 , 2 }", "(?x)a{1, 2}", "(?x)a{1,# c\n2}", "(?x)\\p{ L}", "(?x)\\N{ LATIN SMALL LETTER A}",
        "(?x)(?< n >a)", "(?x)(? i)a", "(?x)\\x{ 41 }", "(?x)\\ x41", "(?x)\\k< n >", "(?x)[a - z]",
        "(?x)[ ^a]", "(?x)a { 2 , 1 }", "(?x)a {", "(?x)\\0 1", "(?x)\\u 0041", "(?x)\\c A",
    };

    void errors() {
        for (String prefix : PREFIXES) {
            for (String error : ERRORS) {
                add("err", 'c', prefix + error, "");
            }
        }
        String[] inside = {
            "(?x) a  b  (", "(?x)a # comment\n  ) ", "(?x)  [ a ", "(?x)   \\p{Foo}", "(?x)\t\n*",
            "(?x)a#(\n[", "(?x)#\u0085*", "(?x)#\u2028*", "(?x)#\r*", "(?xd)#\r*", "(?x)#\u2029*",
        };
        for (String pattern : inside) {
            add("err-x", 'c', pattern, "");
        }
    }

    static final String[] TRUNCATED = {
        "\\c", "\\x", "\\x{", "\\x{1", "\\u", "\\u12", "\\0", "\\N", "\\N{", "\\N{A", "\\p", "\\P", "\\p{",
        "\\p{L", "\\k", "\\k<", "\\k<n", "(?<", "(?<n", "(?<=", "(?<!", "(?", "(?i", "(?-", "(?i-", "[\\",
        "[", "[a-", "[a&&", "[a&", "[^", "[^\\", "{", "x{", "x{1", "x{1,", "x{1,2", "\\b{", "\\b{g", "\\Q",
        "\\", "[\\c", "[\\x", "[\\x{", "[\\u", "[\\0", "[\\N", "[\\N{", "[\\p", "[\\p{", "[a-\\", "[a-\\c",
        "[a-\\x{", "\\cA", "[\\Q", "[\\Qa", "(?x", "(?x)#", "(?x)\\", "\\1", "\\k<n>", "(?<n>", "(?:", "(?=",
        "(?>", "(?<n>a)\\k<", "(?<n>a)\\k<n", "\\u{", "\\x{1F600", "\\N{LATIN SMALL LETTER A", "\\p{IsL",
    };

    void truncated() {
        for (String prefix : PREFIXES) {
            for (String pattern : TRUNCATED) {
                add("trunc", 'c', prefix + pattern, "");
            }
        }
    }

    void quotes() {
        String[] patterns = {
            "\\Qa.b\\E", "\\Q]\\E", "[\\Q]\\E]", "[\\Qa-c\\E]", "\\Qa-c\\E", "[\\Q^a\\E]", "[\\Q\\E]",
            "[a\\Q\\E]", "\\0\\Q1\\E", "\\01\\Q1\\E", "\\x\\Q41\\E", "\\x{\\Q41\\E}", "\\u\\Q0041\\E",
            "(a)\\1\\Q0\\E", "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\\1\\Q0\\E", "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\\10",
            "\\Q\\\\E", "\\Q\\\\E\\E", "\\Qa\\Eb\\Qc", "\\Q", "\\Q\\E", "\\Qab", "a\\Q*\\E*", "a\\Q\\E*",
            "\\Q(?i)\\Ea", "(?i)\\Qa\\E", "(?x)\\Qa b\\E", "(?x)\\Q#\\E", "(?x)\\Q \\E", "\\Q\ud83d\ude00\\E+",
            "\\Q\ud83d\\E\\Q\ude00\\E", "[\\Q\ud83d\\E\\Q\ude00\\E]", "\\c\\Q@\\E", "\\Q\\Q\\E", "\\Q\\E\\E",
            "[\\Q\\E-z]", "[a\\Q-\\Ez]", "[\\Q&&\\Ea]", "[a&&\\Qb\\E]", "\\Qa\\E{2}", "\\Qab\\E{2}",
            "\\p{\\QL\\E}", "\\N{\\QLATIN SMALL LETTER A\\E}", "(?<\\Qn\\E>a)", "a{\\Q2\\E}", "\\k<\\Qn\\E>",
            "\\Q{\\E", "\\Q}\\E", "\\Q|\\E", "\\Q.\\E", "\\Q$\\E", "\\Q^\\E", "\\Q\u00e9\\E", "\\Q\\0\\E",
        };
        String[] subjects = {
            "a.b", "]", "a-c", "b", "^a", "\u0001", "A1", "\\E", "a", "ab", "aa", "a\\", "\\", "\ud83d\ude00",
            "11", "a0", "abcdefghija0", "abcdefghijj", "aaa", "ababab", "{", "|.$^", "\u00e9", "n",
        };
        addAll("quote", 'f', patterns, subjects);
        for (String prefix : new String[] {"\\Qab\\E", "\\Q\ud83d\ude00\\E", "\\Q\\E", "\\Qa(\\E", "x\\Qa\\Ey",
            "\\Q\\Q\\E", "[\\Qabc\\E]", "\\Qa\\E\\Qb\\E"}) {
            for (String error : new String[] {"(", ")", "*", "[", "\\y", "a{2,1}", "\\p{Foo}", "(?<a>x)(?<a>y)",
                "\\x{110000}", "\\N{X}", "[z-a]", "\\k<q>", "(?<=a+b+(?:c|d)*)"}) {
                add("quote-err", 'c', prefix + error, "");
            }
        }
    }

    void syntax3() {
        String alphabet = "a()[]{}?*+|^$.\\-&1,:<=!#P";
        String subject = "aa1-&,:P";
        int size = alphabet.length();
        for (int length = 1; length <= 3; length++) {
            int total = (int) Math.pow(size, length);
            for (int index = 0; index < total; index++) {
                StringBuilder pattern = new StringBuilder();
                int rest = index;
                for (int at = 0; at < length; at++) {
                    pattern.append(alphabet.charAt(rest % size));
                    rest /= size;
                }
                add("syntax3", 'f', pattern.toString(), subject);
            }
        }
    }

    void escapes() {
        StringBuilder all = new StringBuilder();
        for (char unit = 0x20; unit < 0x7f; unit++) {
            all.append(unit);
        }
        all.append("\t\n\u000b\f\r\u0007\u001b\u0000\u0085\u00a0\u2028\u00e9\ud83d\ude00");
        String subject = all.toString();
        List<String> tails = new ArrayList<>();
        for (char unit = 0x20; unit < 0x7f; unit++) {
            tails.add(String.valueOf(unit));
        }
        for (String extra : new String[] {"\u00e9", "\ud83d\ude00", "\u0000", "\u00a0", "\t", "\n", "\ud83d"}) {
            tails.add(extra);
        }
        for (String tail : tails) {
            add("escape", 'c', "\\" + tail, "");
            add("escape", 'f', "\\" + tail, subject);
            add("escape-class", 'c', "[\\" + tail + "]", "");
            add("escape-class", 'f', "[\\" + tail + "]", subject);
        }
    }

    // ---- fixed-path delimitation (§6.3) ----

    void fixedPaths() {
        String[][] constructs = {
            {"", "a", "a"}, {"", "ab", "ab"}, {"", "\\R", "\n"}, {"", "\\X", "a"}, {"", ".", "a"},
            {"", "[ab]", "a"}, {"", "\\b", ""}, {"", "^", ""}, {"", "$", ""}, {"", "(a)", "a"},
            {"", "(?:a)", "a"}, {"", "a{2}", "aa"}, {"", "a{2}?", "aa"}, {"", "a{2}+", "aa"},
            {"", "a?", "a"}, {"", "a*", "aa"}, {"", "a*+", "aa"}, {"", "a*?", "a"}, {"", "a|b", "a"},
            {"", "(?>a|b)", "b"}, {"", "(?=a|b)a", "a"}, {"", "(?!c)a", "a"}, {"", "a(?<=a)", "a"},
            {"(a)", "\\1", "a"}, {"(?<n>a)", "\\k<n>", "a"}, {"", "a{1,2}", "a"}, {"", "(?i)a", "A"},
            {"", "\\p{L}", "a"}, {"", "(?=a)", ""}, {"", "(?<=\\n)", ""}, {"", "(?i:a)", "A"},
            {"", "\\x{1F600}", "\ud83d\ude00"}, {"", "[^x]", "a"}, {"", "a{0}", ""}, {"", "(a{2})", "aa"},
            {"", "(?:a|a)", "a"}, {"", "(?>a)", "a"}, {"", "(?:ab)+", "ab"}, {"", "\\r?", ""},
        };
        String[] templates = {
            "(X\\R){2}", "(?:X\\R){2}", "(X\\R)*\\n", "(X\\R)+\\n", "(X\\R){1,3}\\n", "(X\\R)*?\\n",
            "(X\\R)?\\n", "(?:X\\R)*\\n", "(?:X\\R)+?\\n", "(X\\R){2,}", "(X\\R){0,2}\\n", "(X\\R)++\\n",
            "(X\\R)*", "(?:X\\R){2}\\n",
        };
        for (String[] construct : constructs) {
            String prefix = construct[0];
            String text = construct[1].equals("\\1") || construct[1].equals("\\k<n>") ? "a" : "";
            String unit = construct[2];
            String[] subjects = {
                text + unit + "\r\n" + unit + "\r\n", text + unit + "\r\n\n", text + unit + "\r\n" + unit + "\r\n\n",
                text + "\r\n", text + unit + "\r\n", text + unit + "\r" + unit + "\n", text + unit + "\n" + unit + "\n",
            };
            for (String template : templates) {
                String pattern = prefix + template.replace("X", construct[1]);
                for (String subject : subjects) {
                    add("fixed", 'm', pattern, subject);
                    add("fixed", 'f', pattern, subject);
                }
            }
        }
        String[] backoff = {
            "((a)(b))*ab", "((a)|b)*ab", "(a(b)?)*ab", "(a(b)?)+ab", "((a)(b)?)*b", "(a|ab)*b", "((a)b|a)*",
            "(a(b))*?ab", "(?:(a)(b))*ab", "(a(?:b))*ab", "((a)\\2)*a", "(a{2})*a", "((?:a){2})*a", "(.)*a",
            "(.\\R)*\\n", "(\\w(\\d)?)*\\d", "((a)|(b))*", "(a|b(c)?)*", "((a)|ab)*b", "(a|(a)b)*b",
        };
        String[] backoffSubjects = {"", "a", "ab", "abab", "ababab", "aab", "aaab", "abb", "aaaa", "a1b2", "abcb", "a\r\n\n"};
        addAll("fixed-capture", 'm', backoff, backoffSubjects);
        addAll("fixed-capture", 'f', backoff, backoffSubjects);
        String[] empty = {
            "(a?){3}", "(a?){2,}", "(a?){3}?", "(a??){2}", "(\\b){2}", "(?:)*", "(a|)*b", "(a?)?", "(a?){0,1}",
            "(a){0,1}", "(a?){3}+", "(a?)+", "(a?)*", "(a?)+?", "(a??)+", "(a*)*", "(a*)+", "(a*){2,3}",
            "(a?){2}b", "(a?)*?b", "(|a){3}", "(a|){3}", "(()|a){3}", "(a?b?){2}", "(?:a?){3}", "(?:a?)*b",
            "(\\b|a){2,}", "(^|a)*", "(a?)+b", "((a)?)+", "((a)?){2}", "((a?)){3}", "(a??){3}?",
        };
        String[] emptySubjects = {"", "a", "aa", "aaa", "aaaa", "b", "ab", "aab", "ba", "abab"};
        addAll("fixed-empty", 'm', empty, emptySubjects);
        addAll("fixed-empty", 'f', empty, emptySubjects);
    }

    // ---- \b{g} (§6.9) ----

    void graphemeBoundaries() {
        String[] patterns = {
            "a*\\b{g}", "a*\\b{g}.", "a*?\\b{g}.", "a*+\\b{g}.", "a+\\b{g}", "a+?\\b{g}.", "a?\\b{g}.", ".\\b{g}",
            ".\\b{g}.", "..\\b{g}.", "...\\b{g}", "(?:ab){1}\\b{g}c", "(ab){1}\\b{g}c", "(?:ab)\\b{g}c", "(ab)\\b{g}c",
            "ab\\b{g}c", "abc\\b{g}", "(?:a|b)\\b{g}.", "(a|b)+\\b{g}", "(a|b)+\\b{g}.", "(?:\\w)*\\b{g}",
            "(?:\\w)*\\b{g}.", "a(?=b)\\b{g}b", "a(?=b)\\b{g}", "a(?!c)\\b{g}.", "(?<=a)\\b{g}.", "(a)\\1\\b{g}",
            "(a)\\1\\b{g}.", "(?>a+)\\b{g}", "(?>a+)\\b{g}.", "(a)\\b{g}", "(a)\\b{g}.", "\\b{g}", "\\b{g}\\X",
            "\\X\\b{g}", "\\X\\b{g}.", "\\w+\\b{g}", "\\w+\\b{g}.", "[a-z]{2}\\b{g}", "[a-z]{2}\\b{g}.",
            "(?:a\\u0301?)+\\b{g}", "e\\u0301\\b{g}", ".\\b{g}\\u0301", "(\\w)(?=\\w)\\b{g}", "\\R\\b{g}",
            "\\R\\b{g}.", "a{2}\\b{g}", "a{2}\\b{g}.", "(?:a{1,2}){2}\\b{g}", "(?:a{1,2}){2}\\b{g}.",
            "(a(?=b))\\b{g}", "(?=.*)\\b{g}", "x*\\b{g}", "x*\\b{g}.", "(?:x|a)\\b{g}", "\\b{g}+", "\\b{g}*.",
            "(?=a)\\b{g}.", "(?=ab)\\b{g}.", "(?!x)\\b{g}.", "(?<=\\w)\\b{g}", "(?:(a)\\1)+\\b{g}",
            "(?:(\\w)\\1?)*\\b{g}", "(?:ab)*\\b{g}", "(?:ab)*\\b{g}.", "(ab)*\\b{g}.", "(?:a|ab)*\\b{g}.",
            "[^x]\\b{g}.", "\\p{L}\\b{g}.", "\\u0301\\b{g}", ".\\b{g}\\b{g}.", "(?:.\\b{g})+",
            "(?:\\b{g}.)+", "a(?=.)\\b{g}", "\\w(?=\\w)\\b{g}\\w", "(?=\\uD83D)\\b{g}", "(x)?(a)(?=(b))\\b{g}",
            "(?<n>a)(?=b)\\b{g}", "\\b{g}a(?=b)", "(?:a(?=.)|b)\\b{g}.", "(a)(?=(\\w))\\b{g}(\\w)?",
            ".(?=.*)\\b{g}.", "(?i)a\\b{g}.", "\\Ga\\b{g}", "(?:a(?=b)|c)\\b{g}",
        };
        String[] subjects = {
            "ab\u0301c", "e\u0301\u0301x", "\ud83d\ude00\u0301a", "\r\na", "\ud83c\udde6\ud83c\udde7\ud83c\udde8",
            "abc", "aab", "ab", "a", "", "aaa\u0301", "e\u0301", "a\u0301b", "abab", "aa", "abcab", "\ud83d",
            "a\ud83d", "\ud83dab", "x\u0301ab", "a\u0301", "\u0301a", "ab ab", "\r\n\r\n", "a\r\nb",
            "\u1100\u1161\u11a8a", "a\u200d\ud83d\ude00", "\ud83d\ude00\u200d\ud83d\ude00a", "ba", "b",
        };
        addAll("bg", 'm', patterns, subjects);
        addAll("bg", 'f', patterns, subjects);
    }

    // ---- lookbehind (§6.6) ----

    void lookbehinds() {
        List<String> patterns = new ArrayList<>();
        for (int n = 0; n <= 3; n++) {
            patterns.add("(?<=a{" + n + "}b+)c");
            patterns.add("(?<=a+b{" + n + "})c");
            patterns.add("(?<=(ab){" + n + "}c+)d");
            patterns.add("(?<=a{" + n + "}b*)c");
            patterns.add("(?<=a{" + n + ",}b)c");
        }
        String[] fixed = {
            "(?<=a+)b", "(?<=ab+)c", "(?<=a+b)c", "(?<=a+b+)c", "(?<=a*b*)c", "(?<=a+b+c+)d", "(?<=a+b+c+d+)e",
            "(?<=\\X)a", "(?<=(?:a|b){1,2})c", "(?<=(a){1,2})c", "(?<=(?:a){1,2})c", "(?<=a|bc)d", "(?<=a?)b",
            "(?<=.{0,3})b", "(?<=\\R)b", "(?<=\\b)b", "(?<=(?=a)a)b", "(?<=(?<=a)b)c", "(?<=a(?!b))c",
            "(?<=(?<!x)a)b", "(?<=^.)a", "(?<=^\ud83d\ude00)a", "(?<=^.)a\ud83d\ude00?", "(?<=^\\x{1F600})a",
            "\ud83d\ude00?(?<=^.)a", "(?<=^.\ud83d\ude00?)a", "(?<=^.)a\\uD83D?", "(?<=^.)a[\ud83d\ude00]?",
            "(?<=^..)a", "(?<=.)a", "(?<=a{2147483647})b", "(?<=a{1073741824}b{1073741824})c",
            "(?<=a{2147483647}b)c", "(?<=[ab]+)c", "(?<=\\w+\\s)c", "(?<=(?:ab)+)c", "(?<=(?:ab)*)c",
            "(?<=(ab)*)c", "(?<=(?:ab)?)c", "(?<=a|\ud83d\ude00)b", "(?<=\\p{L})b", "(?<=\\P{L})b", "(?<=[^a])b",
            "(?<!^.)a", "(?<!a+)b", "(?<!\\X)a", "(?<=(?>a+))b", "(?<=a++)b", "(?<=a+?)b", "(?<=a{2,}+)b",
            "(?<=(?i)A)b", "(?<=\\Qab\\E)c", "(?<=$)a", "(?<=a$)", "(?<=\\G)a", "(?<=(?:a|bc|def))x",
            "(?<=(a|bc)(d|ef))x", "(?<=x(a|bc){2})y", "(?<=(?:a|bc){2})y", "(?<=a(?:b|cd)?)e",
            "(?<=(?=x)\\w)b", "(?<=\\b{g})a", "(?<=\\u0301)a", "(?<=\\x{1F600})a", "(?<=\\uD83D)\\uDE00",
            "(?<=\\uD83D)\\x{DE00}", "(?<=.)\\uDE00", "(?<=a.)b", "(?<=a.)b\ud83d\ude00?",
        };
        for (String pattern : fixed) {
            patterns.add(pattern);
        }
        String[] subjects = {
            "c", "bc", "abc", "aabbc", "aaabbbc", "ababcd", "abcccd", "abcd", "abcde", "\ud83d\ude00a", "x\ud83d\ude00a",
            "\ud83d\ude00\ud83d\ude00", "\ud83d\ude00b", "\u00e9a", "e\u0301a", "\ud83da", "\ude00a", "aab", "ab", "b",
            "\r\nb", "a b", "bcd", "abcx", "efx", "ax", "xaby", "xabcy", "abcy", "ace", "abe", "acde", "ab\ud83d\ude00",
            "a\ud83d\ude00b", "\ud83d\ude00\u0301a", "a\u0301b", "aaaab", "ABb", "abcdefx", "defx", "bcefx",
        };
        addAll("look", 'f', patterns.toArray(new String[0]), subjects);
        for (String pattern : patterns) {
            add("look-c", 'c', pattern, "");
        }
    }

    // ---- surrogate stepping (§5.3, §6.1) ----

    void surrogates() {
        String[] constructs = {
            "a", "\ud83d\ude00", "\\uD83D", "\\uDE00", "\\x{DE00}", "\\x{1F600}", "[ab]", "[^a]", "[\\x{1F600}]",
            "[\\uD800-\\uDBFF]", "[\\uDC00-\\uDFFF]", "\\p{L}", "\\P{L}", "\\p{ASCII}", "\\pL", "\\w", "(?U)\\w",
            "\\d", ".", "(?s).", "(?i)a", "(?iu)a", "\\X", "\\R", "(.)\\1", "a*", "[^a]*", ".*?", "", "\\b",
            "\\B", "\\b{g}", "(?=.)", "(?<=.)", "[a\ud83d\ude00]", "[\\x{10000}-\\x{10FFFF}]", "\\p{IsLatin}",
            "\\p{InHigh_Surrogates}", "\\p{Cs}", "\\p{Cn}", "[\\p{L}&&[^a]]", "\\S", "\\W", "\\D", "\\H", "\\V",
            "[\\s\\S]", "(?i)\ud801\udc00", "(?iu)\ud801\udc00", "\\x{1F600}?", "[\\uD83D]", "[\\uD83D\\uDE00]",
            "[\\uDE00]", "(?:\\uD83D)?.", "\\uD83D?", "\ud83d\ude00?", "x?", "\\p{So}", "\\p{all}", "[\\w&&\\W]",
            ".+", "\\p{L}+", "[^a]+?", "(?i)[a-z]", "(?iu)[a-z]", "(?i)[k]", "(?iu)[k]", "[\\x{0}-\\x{FFFF}]",
            "[\\x{0}-\\x{10000}]", "\\Q\ud83d\\E", "\\x{1F600}|a", "a|\\x{1F600}", "(?c)[a]", "(?c)\\p{L}",
        };
        String[] subjects = {
            "\ud83d\ude00", "a\ud83d\ude00b", "\ud83d", "\ude00a", "\ude00\ud83d", "\ud83d\ude00\ud83d\ude00",
            "\ud83d\ud83d\ude00", "a\ude00", "\ud801\udc28A\ud801\udc00", "", "a",
        };
        addAll("sur", 'f', constructs, subjects);
        addAll("sur", 'm', constructs, subjects);
    }

    // ---- anchors and word boundaries ----

    void anchors() {
        String[] patterns = {
            "^", "$", "^a", "a$", "^$", "\\A", "\\z", "\\Z", "\\Aa", "a\\z", "a\\Z", "(?m)^", "(?m)$", "(?m)^a",
            "(?m)a$", "(?m)^$", "(?d)$", "(?d)^", "(?md)^", "(?md)$", "(?md)^a", "(?md)a$", "(?d)\\Z", "(?m)\\Z",
            "(?m)\\A", "(?m)\\z", "\\G", "\\Ga", "\\G\\w", "a\\G", "(?m)$\\n", "a$\\n", "a$\\r\\n", "a$\\R",
            "$a", "^^", "$$", "(?m)$.", "(?ms)$.", "(?s)a.$", "\\Z\\z", ".$", "(?s).$", "(?m)^.*$",
            "(?md)^.*$", "(?m)(?:^|a)+", "^*a", "$*", "\\G*", "(?m)^\\r?$",
        };
        String[] subjects = {
            "", "a", "a\n", "a\r\n", "a\r", "a\u0085", "a\u2028", "a\u2029", "\n", "\r\n", "a\nb", "a\r\nb",
            "a\n\n", "a\r\n\r\n", "\n\na", "aa", "a\na", "\r", "a\u000b", "\n\r", "aba", "\u2028a",
        };
        addAll("anchor", 'f', patterns, subjects);
        addAll("anchor", 'm', patterns, subjects);
    }

    void wordBoundaries() {
        String[] patterns = {
            "\\b", "\\B", "\\b.", ".\\b", "\\b\\w+\\b", "(?U)\\b", "(?U)\\B", "(?U)\\b.", ".\\b.", "a\\b", "\\ba",
            "\\u0301\\b", "\\b\\u0301", "(?U)\\w+\\b", "\\B.\\B", "(?:\\b|a)+",
        };
        String[] subjects = {
            "a", "a b", "\u00e9", "e\u0301", "a\u0301", " \u0301", "\u0301", "\u0301a", "1\u0301", "_\u0301",
            "\u00e9\u0301", "\u0430\u0301b", "\ud801\udc00", "\ud801\udc00\u0301", "\ud835\udc00a", "a\ud800\udc00",
            "x\u0301\u0301", "-\u0301-", "a\u0300\u0301 b", "\u0663", "\u0663\u0301", "\u2160", "a\u200d", "\u00b2",
            "\u0e01\u0e34", "a\u0903", "a\u20dd", " \u0301\u0301a", "\u0301\u0301", "\ud834\udd65a",
        };
        addAll("wordb", 'f', patterns, subjects);
    }

    // ---- back-references ----

    void backReferences() {
        String[] patterns = {
            "(a)\\1", "(a)\\10", "(a)\\1 0", "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\\10", "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\\11",
            "(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\\100", "\\8", "\\1(a)", "(\\1a)", "(\\2two|(one))+", "(a)|\\1b",
            "(a)?\\1", "(a)?b\\1", "(?i)(a)\\1", "(?iu)(a)\\1", "(?i)(\u00df)\\1", "(?iu)(\u00df)\\1", "(?iu)(k)\\1",
            "(?i)(k)\\1", "(?iu)(s)\\1", "(?iu)(\u017f)\\1", "(?iu)(\u0130)\\1", "(?iu)(i)\\1", "(?iu)(\u03a3)\\1",
            "(?iu)(\ud801\udc00)\\1", "(?i)(\ud801\udc00)\\1", "(\ud83d\ude00)\\1", "(.)\\1", "(\\uD83D)\\1",
            "(?<n>a)\\k<n>", "(?<n>a)\\k<n>+", "(a*)\\1", "(a*)\\1b", "(a|b)\\1+", "(.)\\1*", "((a)\\2)+",
            "(a)(?:\\1)*", "(?i)(\u00b5)\\1", "(?iu)(\u00b5)\\1", "(?iu)(\u00ff)\\1", "(?iu)(\u01c5)\\1",
            "(\\w+) \\1", "(?i)(\\w+) \\1", "\\0", "(a)\\01", "(a)\\1(b)\\2", "(a)\\9", "()\\1", "(?:(a)|b)\\1",
        };
        String[] subjects = {
            "aa", "a0", "a 0", "abcdefghija", "abcdefghijj", "abcdefghija0", "abcdefghijb", "abcdefghija1", "a",
            "aA", "Aa", "\u00df\u00df", "\u00dfSS", "\u00df\u1e9e", "kK", "k\u212a", "\u212ak", "s\u017f", "\u017fS",
            "\u0130i", "\u0130\u0130", "i\u0130", "i\u0131", "iI", "\u03a3\u03c3", "\u03a3\u03c2", "\ud801\udc00\ud801\udc28",
            "\ud83d\ude00\ud83d\ude00", "\ud83d\ud83d", "\ud83d\ude00\ud83d", "onetwo", "oneonetwo", "aab", "ab", "b",
            "abab", "aaaa", "\u00b5\u039c", "\u00b5\u03bc", "\u00ff\u0178", "\u01c5\u01c4", "\u01c5\u01c6", "ab ab",
            "ab AB", "", "\u0000", "abab", "a\u0001", "ba", "aaab",
        };
        addAll("back", 'f', patterns, subjects);
        addAll("back", 'm', patterns, subjects);
    }

    // ---- classes ----

    void classes() {
        String[] patterns = {
            "[a[x]&&]", "[[x]a&&]", "[&&a]", "[a&&]", "[^a-c&&b]", "[a-c&&[^b]]", "[\\d-z]", "[a-\\d]", "[\\p{L}-z]",
            "[[:alpha:]]", "[a&b]", "[&]", "[a&]", "[&a]", "[-a]", "[a-]", "[a\\-z]", "[a-c-e]", "[--/]", "[a-[bc]]",
            "[a[bc]]", "[^a[bc]]", "[a&&b&&c]", "[a-z&&[^aeiou]&&[^x-z]]", "[[a-c]&&[b-d]]", "[[a-c]&&b-d]",
            "[a-c&&b-d&&c]", "[^[a]]", "[^[^a]]", "[[^a]]", "[^a&&[^b]]", "[a&&&b]", "[a&&&&b]", "[&&]?",
            "[a&&[b]]", "[[a]&&[b]]", "[ab&&b]", "[a[b]&&c]", "[a[b]&&b]", "[[b]a&&b]", "[a&&^b]", "[^&&a]",
            "[^^]", "[a^]", "[]a]", "[^]a]", "[]-a]", "[\\]]", "[\\[]", "[[]]", "(?x)[ a b ]", "(?x)[a - c]",
            "(?x)[a#b\n]", "(?x)[^ a]", "(?x)[a\\ b]", "(?i)[a-c]", "(?i)[^a]", "(?i)[A-C]", "(?i)[^A-C]",
            "(?iu)[\u00e0-\u00fe]", "(?i)[\u00e0-\u00fe]", "(?iu)[k]", "(?i)[k]", "(?iu)[^k]", "(?iu)[s]",
            "(?iu)[\u00b5]", "(?iu)[\u00ff]", "(?iu)[\u00c5]", "(?iu)[\u00e5]", "(?iu)[\u212b]", "(?iu)[i]",
            "(?iu)[I]", "(?i)[\u00e9]", "(?iu)[\u00e9]", "(?iu)[\u03a3]", "(?iu)[\u0130]", "(?iu)[\u0131]",
            "[\\x{1F600}-\\x{1F64F}]", "[\\uD83D\\uDE00-\\uD83D\\uDE4F]", "[\\w&&\\D]", "[\\s&&[^\\n]]",
            "[\\p{L}&&\\p{IsLatin}]", "[\\P{L}a]", "[^\\P{L}]", "[\\h\\v]", "[\\v-a]", "[a-\\v]", "[\\v]", "[\\cA-\\cZ]",
            "[\\t-\\r]", "[\\0101-\\0132]", "[\\x41-\\x5A]", "[\\N{LATIN SMALL LETTER A}-c]",
            "[a-\\N{LATIN SMALL LETTER C}]", "[\\Q-\\E]", "[\\Qa\\E-c]", "[a-\\Qc\\E]", "[\\u0041-\\u005A]",
            "(?i)[\\p{Lu}]", "(?i)[\\p{Ll}]", "(?i)\\p{Lu}", "(?iu)[\\p{Lu}]", "(?i)[^\\p{Lu}]", "(?i)[\\w&&[A-C]]",
            "(?i)[a-c&&[B]]", "(?c)[\u00e9]", "(?c)[^\u00e9]", "(?c)\\p{L}", "(?c)[e]",
        };
        StringBuilder subject = new StringBuilder();
        String extras = "aAbBcCxXzZ:-^&[]\\ /09\t\n\u000b\u000c\r\u0085\u00a0\u2028\u00e0\u00c0\u00fe\u00de\u00e9\u00c9"
            + "k\u212aK\u017fsS\u00b5\u039c\u03bc\u00ff\u0178\u00c5\u00e5\u212bi\u0130\u0131I\u03a3\u03c3\u03c2"
            + "\ud83d\ude00\ud83d\ude4f\u0001\u001a\u0663e\u0301";
        subject.append(extras);
        addAll("class", 'f', patterns, new String[] {subject.toString(), "e\u0301x\u00e9", "\u00e9", "e\u0301"});
    }

    // ---- flags ----

    void flags() {
        String[] patterns = {
            "(?i)a|b", "a(?i)|b", "(?i)a|B", "a(?i)b|c", "a(?i:b)c", "(a(?i)b)c", "(?i)(a)b", "(?i-i)a", "(?-i)a",
            "(?i)(?-i:a)", "(?)a", "(?-)a", "(?i)\u00e9", "(?iu)\u00e9", "(?iU)\u00e9", "(?i)(?u)\u00e9",
            "(?iu-u)\u00e9", "(?iU-U)\u00e9", "(?U)\\w", "(?U-U)\\w", "(?U)(?-u)\\w", "(?s).", "(?d).", "(?ds).",
            "(?x)a b", "(?x)a\\ b", "(?x)a#b\nc", "(?x)a#b\rc", "(?x)a#b\u0085c", "(?x)a#b\u2028c", "(?x)a#b\u2029c",
            "(?xd)a#b\rc", "(?xd)a#b\nc", "(?x)a{1, 2}", "(?x)a{ 1 , 2 }", "(?x)\\x4 1", "(?x)\\x{ 41}",
            "(?x)\\u00 41", "(?x)(?< n >a)\\k< n >", "(?x)\\p{L }", "(?x)\\p{ L}", "(?x)\\N{LATIN SMALL LETTER A}",
            "(?x)\\N{ LATIN SMALL LETTER A }", "(?x)[a b]", "(?x)[ a-b ]", "(?x)a *", "(?x)a * ?", "(?x)a* +",
            "(?x)a{2} +", "(?x)( ?:a)", "(?x)(? :a)", "(?x)(?i )a", "(?x)\\Q a \\E", "(?x)\\ ", "(?x)\\#", "(?x)[#]",
            "(?x)[\\#]", "(?x)a\u000bb", "(?x)a\u00a0b", "(?x)\\0 101", "(?x)\\c A", "(?m)a$", "(?ms)a.$", "(?c)e\u0301",
            "(?c)\u00e9", "(?c)[\u00e9]", "(?c)[\u00e9]+", "(?c)\\p{IsLatin}", "(?c)\\X", "(?c)a\u0301",
            "(?c)[a]\u0301", "(?ic)[\u00c9]", "(?iuc)[\u00c9]", "(?U)\\p{Lower}", "(?U)\\p{Alpha}", "(?U)[[:alpha:]]",
            "(?U)\\d", "(?U)\\s", "(?U)\\b", "(?U)[\\w]", "(?U)[^\\w]", "(?ix)A B", "(?i:a(?-i)b)", "(?i:a|(?-i)b)c",
            "((?i)a)b", "(?:(?i)a)b", "(?i)(?:a|b)(?-i)c", "(?u)\u00e9", "(?-u)\u00e9", "(?i)\u212a", "(?iu)\u212a",
        };
        String[] subjects = {
            "a", "A", "b", "B", "ab", "aB", "AB", "Ab", "abc", "aBc", "ABC", "\u00e9", "\u00c9", "e\u0301", "E\u0301", "\u00e0",
            "\u0663", "\n", "\r", "\u0085", "a b", "ab ", "c", "ac", "abC", "AbC", "aaa", "a#b", " ", "#", "\u000b",
            "\u00e9\u0301", "k", "K", "\u212a", "x\u00e9e\u0301", "\u2028", "\u00b2", "\u00aa",
        };
        addAll("flags", 'f', patterns, subjects);
        addAll("flags", 'm', patterns, subjects);
    }

    // ---- property name resolution (compile only) ----

    static final String[] CATEGORIES = {
        "Cn", "Lu", "Ll", "Lt", "Lm", "Lo", "Mn", "Me", "Mc", "Nd", "Nl", "No", "Zs", "Zl", "Zp", "Cc", "Cf", "Co",
        "Cs", "Pd", "Ps", "Pe", "Pc", "Po", "Sm", "Sc", "Sk", "So", "Pi", "Pf", "L", "M", "N", "Z", "C", "P", "S",
        "LC", "LD", "L1", "all", "ASCII", "L&", "Lr", "Cntrl",
    };

    static final String[] POSIX = {
        "Alnum", "Alpha", "Blank", "Cntrl", "Digit", "Graph", "Lower", "Print", "Punct", "Space", "Upper", "XDigit",
    };

    static final String[] JAVA_NAMES = {
        "javaLowerCase", "javaUpperCase", "javaTitleCase", "javaAlphabetic", "javaIdeographic", "javaDigit",
        "javaDefined", "javaLetter", "javaLetterOrDigit", "javaJavaIdentifierStart", "javaJavaIdentifierPart",
        "javaUnicodeIdentifierStart", "javaUnicodeIdentifierPart", "javaIdentifierIgnorable", "javaSpaceChar",
        "javaWhitespace", "javaISOControl", "javaMirrored", "javaEmoji", "javaLowercase", "javalowercase",
    };

    static final String[] BINARY = {
        "Alphabetic", "Assigned", "Control", "Emoji", "Emoji_Presentation", "Emoji_Modifier", "Emoji_Modifier_Base",
        "Emoji_Component", "Extended_Pictographic", "HexDigit", "Hex_Digit", "Ideographic", "JoinControl",
        "Join_Control", "Letter", "Lowercase", "NoncharacterCodePoint", "Noncharacter_Code_Point", "Titlecase",
        "Punctuation", "Uppercase", "WhiteSpace", "White_Space", "Word", "EmojiPresentation", "EmojiModifier",
        "EmojiModifierBase", "EmojiComponent", "ExtendedPictographic", "Hex Digit", "White Space", "Join Control",
        "Noncharacter Code Point", "Emoji Presentation", "Extended Pictographic", "Lower_case", "Math", "Dash",
    };

    static Set<String> variants(String name) {
        Set<String> out = new LinkedHashSet<>();
        out.add(name);
        out.add(name.toUpperCase(Locale.ROOT));
        out.add(name.toLowerCase(Locale.ROOT));
        out.add(name.replace("_", ""));
        out.add(name.replace('_', ' '));
        return out;
    }

    void propertyNames() {
        Set<String> names = new LinkedHashSet<>();
        for (String[] list : new String[][] {CATEGORIES, POSIX, JAVA_NAMES, BINARY}) {
            for (String name : list) {
                names.addAll(variants(name));
            }
        }
        for (Character.UnicodeScript script : Character.UnicodeScript.values()) {
            names.addAll(variants(script.name()));
            String title = script.name().substring(0, 1) + script.name().substring(1).toLowerCase(Locale.ROOT);
            names.add(title);
        }
        Set<String> blocks = new TreeSet<>();
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            Character.UnicodeBlock block = Character.UnicodeBlock.of(point);
            if (block != null) {
                blocks.add(block.toString());
            }
        }
        for (String block : blocks) {
            names.addAll(variants(block));
        }
        String[] prefixes = {
            "", "Is", "In", "is", "IS", "in", "sc=", "script=", "SC=", "Script=", "blk=", "block=", "BLK=", "Block=",
            "gc=", "general_category=", "GC=", "General_Category=", "sc =", "Isjava",
        };
        for (String name : names) {
            for (String prefix : prefixes) {
                add("prop", 'c', "\\p{" + prefix + name + "}", "");
            }
        }
        String[] singles = {"L", "M", "N", "Z", "C", "P", "S", "l", "X", "u", "{", "}", "1", "\u00e9"};
        for (String single : singles) {
            add("prop", 'c', "\\p" + single, "");
            add("prop", 'c', "\\P" + single, "");
        }
        for (String name : new String[] {"Lu", "IsLatin", "InGreek", "sc=Latn", "Foo", "javaFoo"}) {
            add("prop", 'c', "\\P{" + name + "}", "");
            add("prop", 'c', "[\\P{" + name + "}]", "");
            add("prop", 'c', "(?U)\\p{" + name + "}", "");
        }
    }

    // ---- stack thresholds (§9) ----

    void stack() {
        String[] patterns = {"(a|b)*", "(?:a|b)*", "(?:a*b)*c?", "[ab]*", "(ab)*", ".*", "(a|b)*c", "(?:a|b)+?"};
        int[] lengths = {500, 1000, 1500, 2000, 3000, 5000, 10000, 100000};
        for (String pattern : patterns) {
            for (int length : lengths) {
                StringBuilder subject = new StringBuilder(length);
                for (int index = 0; index < length; index++) {
                    subject.append(pattern.startsWith("(ab)") ? (index % 2 == 0 ? 'a' : 'b')
                        : pattern.startsWith("(?:a*b)") ? (index % 3 == 2 ? 'b' : 'a') : 'a');
                }
                String text = subject.toString();
                vectors.run("stack/" + pattern + "/" + length, input('m', pattern, text),
                    () -> outcome('m', pattern, text));
            }
        }
        for (int depth : new int[] {50, 100, 200, 500, 1000, 1500, 2000, 3000, 5000}) {
            String pattern = "(".repeat(depth) + "a" + ")".repeat(depth);
            vectors.run("stack-nest/" + depth, input('c', pattern, ""), () -> outcome('c', pattern, ""));
            String classes = "[".repeat(depth) + "a" + "]".repeat(depth);
            vectors.run("stack-class/" + depth, input('c', classes, ""), () -> outcome('c', classes, ""));
        }
    }

    // ---- mode case: partner sets ----

    static int[] parents;

    static int find(int point) {
        while (parents[point] != point) {
            parents[point] = parents[parents[point]];
            point = parents[point];
        }
        return point;
    }

    static void union(int left, int right) {
        int a = find(left);
        int b = find(right);
        if (a != b) {
            parents[Math.max(a, b)] = Math.min(a, b);
        }
    }

    static boolean rawSafe(int point) {
        if (point < 0x80) {
            return Character.isLetterOrDigit(point);
        }
        return true;
    }

    void caseSets() {
        int size = Character.MAX_CODE_POINT + 1;
        parents = new int[size];
        for (int point = 0; point < size; point++) {
            parents[point] = point;
        }
        for (int point = 0; point < size; point++) {
            int upper = Character.toUpperCase(point);
            union(point, upper);
            union(point, Character.toLowerCase(point));
            union(point, Character.toTitleCase(point));
            union(point, Character.toLowerCase(upper));
        }
        Map<Integer, List<Integer>> classes = new HashMap<>();
        for (int point = 0; point < size; point++) {
            classes.computeIfAbsent(find(point), key -> new ArrayList<>()).add(point);
        }
        String[] flags = {"(?i)", "(?iu)"};
        for (int point = 0; point < size; point++) {
            List<Integer> candidates = classes.get(find(point));
            String escaped = "\\x{" + hex(point) + "}";
            String raw = new String(Character.toChars(point));
            for (String flag : flags) {
                partnerRow("ci-esc", flag + escaped, candidates, point);
                partnerRow("ci-esc-class", flag + "[" + escaped + "]", candidates, point);
                if (rawSafe(point)) {
                    partnerRow("ci-raw", flag + raw, candidates, point);
                    partnerRow("ci-raw-class", flag + "[" + raw + "]", candidates, point);
                }
            }
        }
        String[] dumps = {
            "(?i)[a-z]", "(?i)[A-Z]", "(?i)[\u00e0-\u00fe]", "(?iu)[\u00e0-\u00fe]", "(?i)[\u00c0-\u00de]",
            "(?iu)[\u00c0-\u00de]", "(?iu)[\u01c5-\u01c6]", "(?iu)[\u2170-\u2179]", "(?iu)[\uff41-\uff5a]",
            "(?iu)[\u03ac-\u03ce]", "(?iu)[\u0430-\u044f]", "(?iu)[\u0410-\u042f]", "(?iu)[\\x{10400}-\\x{10427}]",
            "(?iu)[\\x{10428}-\\x{1044F}]", "(?iu)[a-z]", "(?iu)[A-Z]", "(?i)[^a-z]", "(?iu)[^a-z]", "(?i)[k-s]",
            "(?iu)[k-s]", "(?iu)[\u0100-\u017f]", "(?i)[\u0100-\u017f]", "(?iu)[\u1e00-\u1eff]", "(?iu)[\u0370-\u03ff]",
            "(?iu)[\u2c00-\u2c5f]", "(?iu)[\u10a0-\u10ff]", "(?iu)[\u13a0-\u13ff]", "(?iu)[\uab70-\uabbf]",
            "(?iu)[\u0130-\u0131]", "(?iu)[\u00b5]", "(?iu)[\u1e9e]", "(?iu)[\u00df]", "(?iu)\u00df",
            "(?iu)[\u212a]", "(?iu)[\u2126]", "(?iu)[\u03c9]", "(?iu)[\u0345]", "(?iu)[\u03b9]",
        };
        for (String pattern : dumps) {
            dumpRow("ci-dump", pattern, false);
        }
    }

    void partnerRow(String family, String pattern, List<Integer> candidates, int point) {
        Matcher matcher;
        try {
            matcher = Pattern.compile(pattern).matcher("");
        } catch (RuntimeException failure) {
            String id = family + "/" + hex(point) + pattern.substring(0, pattern.indexOf(')') + 1);
            vectors.run(id, input('m', pattern, ""), () -> outcome('c', pattern, ""));
            return;
        }
        List<Integer> matched = new ArrayList<>();
        for (int candidate : candidates) {
            if (matcher.reset(new String(Character.toChars(candidate))).matches()) {
                matched.add(candidate);
            }
        }
        if (matched.size() == 1 && matched.get(0) == point) {
            return;
        }
        String result = ranges(matched);
        String id = family + "/" + hex(point) + pattern.substring(0, pattern.indexOf(')') + 1);
        vectors.run(id, input('m', pattern, ""), () -> result);
    }

    static String[] allStrings;

    void dumpRow(String family, String pattern, boolean viaFind) {
        if (allStrings == null) {
            allStrings = new String[Character.MAX_CODE_POINT + 1];
            for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
                allStrings[point] = new String(Character.toChars(point));
            }
        }
        Matcher matcher;
        try {
            matcher = Pattern.compile(pattern).matcher("");
        } catch (RuntimeException failure) {
            vectors.run(family + "/" + pattern, input('m', pattern, ""), () -> outcome('c', pattern, ""));
            return;
        }
        List<Integer> matched = new ArrayList<>();
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            if (matcher.reset(allStrings[point]).matches()) {
                matched.add(point);
            }
        }
        String result = ranges(matched);
        vectors.run(family + "/" + pattern, input('m', pattern, ""), () -> result);
    }

    // ---- mode props ----

    void props() {
        List<String> patterns = new ArrayList<>();
        for (String name : CATEGORIES) {
            patterns.add("\\p{" + name + "}");
        }
        for (String name : POSIX) {
            patterns.add("\\p{" + name + "}");
            patterns.add("(?U)\\p{" + name + "}");
            patterns.add("\\p{Is" + name + "}");
        }
        for (String name : BINARY) {
            patterns.add("\\p{Is" + name + "}");
        }
        for (String name : JAVA_NAMES) {
            patterns.add("\\p{" + name + "}");
        }
        for (String shorthand : new String[] {"d", "D", "s", "S", "w", "W", "h", "H", "v", "V"}) {
            patterns.add("\\" + shorthand);
            patterns.add("(?U)\\" + shorthand);
            patterns.add("[\\" + shorthand + "]");
        }
        patterns.add(".");
        patterns.add("(?s).");
        patterns.add("(?d).");
        patterns.add("\\X");
        patterns.add("\\R");
        String[] caseFamilies = {
            "Lu", "Ll", "Lt", "Lower", "Upper", "javaLowerCase", "javaUpperCase", "javaTitleCase", "IsLowercase",
            "IsUppercase", "IsTitlecase", "IsLower", "IsUpper", "L", "Alpha", "IsAlphabetic", "LC", "Lm",
        };
        for (String name : caseFamilies) {
            patterns.add("(?i)\\p{" + name + "}");
            patterns.add("(?iu)\\p{" + name + "}");
            patterns.add("(?i)\\P{" + name + "}");
            patterns.add("(?i)[\\p{" + name + "}]");
        }
        patterns.add("(?U)\\p{IsPunctuation}");
        patterns.add("(?U)\\p{Punct}");
        patterns.add("\\p{IsLatin}");
        patterns.add("\\p{InGreek}");
        patterns.add("\\p{sc=Zinh}");
        patterns.add("\\p{IsCommon}");
        patterns.add("\\p{IsUnknown}");
        patterns.add("\\p{InHigh_Surrogates}");
        for (String pattern : patterns) {
            dumpRow("dump", pattern, false);
        }
    }

    // ---- mode fuzz ----

    static final String[] LITERALS = {
        "a", "b", "c", "A", "B", "x", "1", "0", " ", "-", "_", "\u00df", "\u017f", "\u212a", "k", "K", "s", "S",
        "\u00b5", "\u00ff", "\u0130", "\u0131", "i", "I", "\u00e9", "\u00c9", "e", "\u0301", "\ud83d\ude00",
        "\ud835\udc00", "\\n", "\\r", "\\t", "\\.", "\\-", "\\x{1F600}", "\\uD83D", "\\uDE00", "\\u00E9", "\\0141",
        "\\x41", "\\N{LATIN SMALL LETTER A}", "\\cJ", "\\e", "\u03a3", "\u03c3", "\u03c2",
    };

    static final String[] SHORTHANDS = {
        "\\d", "\\D", "\\s", "\\S", "\\w", "\\W", "\\h", "\\H", "\\v", "\\V", "\\R", "\\X", ".", "\\p{L}", "\\p{Lu}",
        "\\p{Ll}", "\\P{L}", "\\p{IsLatin}", "\\p{InBasic_Latin}", "\\p{Alpha}", "\\p{IsAlphabetic}", "\\p{Mn}",
        "\\p{javaLowerCase}", "\\p{Punct}", "\\p{IsPunctuation}", "\\p{Lower}", "\\p{IsLowercase}", "\\pL",
        "\\p{So}", "\\p{Cs}", "\\p{ASCII}",
    };

    static final String[] ASSERTIONS = {
        "^", "$", "\\A", "\\z", "\\Z", "\\G", "\\b", "\\B", "\\b{g}",
    };

    static final String[] FLAGS = {
        "(?i)", "(?u)", "(?iu)", "(?m)", "(?s)", "(?d)", "(?x)", "(?U)", "(?c)", "(?-i)", "(?iU)", "(?ms)", "(?ix)",
    };

    static final String[] CLASS_ITEMS = {
        "a", "b", "c", "a-c", "x-z", "A-Z", "\\d", "\\w", "\\s", "\\p{L}", "\\P{L}", "\u00e0-\u00fe", "\u00df", "k",
        "\u212a", "\ud83d\ude00", "\\x{1F600}-\\x{1F64F}", "\\uD83D", "\u0301", "-", "&", "^", "[ab]", "[^a]",
        "\\h", "\\v", "\u00e9", "s", "\u017f", "\\Q-]\\E",
    };

    static final String[] SUBJECT_ALPHABET = {
        "a", "b", "c", "A", "B", "x", "1", " ", "-", "_", "\u00df", "S", "s", "\u017f", "K", "k", "\u212a", "\u00b5",
        "\u039c", "\u00ff", "\u0178", "\u0130", "\u0131", "i", "I", "\u00e9", "\u00c9", "e", "\u0301", "\u0308",
        "\r", "\n", "\r\n", "\ud83d\ude00", "\ud835\udc00", "\ud83d", "\ude00", "\u03a3", "\u03c3", "\u03c2", "\u0085",
    };

    final class Generator {
        final SplittableRandom random;
        int groups;
        final List<String> names = new ArrayList<>();

        Generator(SplittableRandom random) {
            this.random = random;
        }

        String pick(String[] options) {
            return options[random.nextInt(options.length)];
        }

        String pattern() {
            groups = 0;
            names.clear();
            StringBuilder out = new StringBuilder();
            if (random.nextInt(4) == 0) {
                out.append(pick(FLAGS));
            }
            out.append(alternation(0));
            return out.toString();
        }

        String alternation(int depth) {
            StringBuilder out = new StringBuilder(sequence(depth));
            while (random.nextInt(5) == 0) {
                out.append('|').append(sequence(depth));
            }
            return out.toString();
        }

        String sequence(int depth) {
            int length = random.nextInt(0, 5);
            StringBuilder out = new StringBuilder();
            for (int index = 0; index < length; index++) {
                out.append(quantified(depth));
            }
            return out.toString();
        }

        String quantified(int depth) {
            String atom = atom(depth);
            int choice = random.nextInt(10);
            if (choice < 6) {
                return atom;
            }
            String[] quantifiers = {"?", "*", "+", "{2}", "{0,2}", "{1,}", "{1,3}", "{0}"};
            String quantifier = pick(quantifiers);
            int mode = random.nextInt(4);
            if (mode == 1) {
                quantifier += "?";
            } else if (mode == 2) {
                quantifier += "+";
            }
            return atom + quantifier;
        }

        String atom(int depth) {
            int choice = random.nextInt(depth >= 3 ? 7 : 12);
            switch (choice) {
                case 0, 1, 2:
                    return pick(LITERALS);
                case 3:
                    return pick(SHORTHANDS);
                case 4:
                    return characterClass(0);
                case 5:
                    return pick(ASSERTIONS);
                case 6:
                    if (groups > 0 && random.nextInt(2) == 0) {
                        return "\\" + random.nextInt(1, groups + 1);
                    }
                    if (!names.isEmpty() && random.nextInt(2) == 0) {
                        return "\\k<" + names.get(random.nextInt(names.size())) + ">";
                    }
                    return random.nextInt(3) == 0 ? "\\Q" + pick(LITERALS).replace("\\", "") + ".\\E" : pick(FLAGS);
                default:
                    return group(depth);
            }
        }

        String group(int depth) {
            String body = alternation(depth + 1);
            int choice = random.nextInt(11);
            switch (choice) {
                case 0, 1, 2:
                    groups++;
                    return "(" + body + ")";
                case 3:
                    groups++;
                    String name = "g" + names.size();
                    names.add(name);
                    return "(?<" + name + ">" + body + ")";
                case 4:
                    return "(?:" + body + ")";
                case 5:
                    return "(?>" + body + ")";
                case 6:
                    return "(?=" + body + ")";
                case 7:
                    return "(?!" + body + ")";
                case 8:
                    return "(?<=" + body + ")";
                case 9:
                    return "(?<!" + body + ")";
                default:
                    String flag = pick(FLAGS);
                    return "(" + flag.substring(1, flag.length() - 1) + ":" + body + ")";
            }
        }

        String characterClass(int depth) {
            StringBuilder out = new StringBuilder("[");
            if (random.nextInt(3) == 0) {
                out.append('^');
            }
            int count = random.nextInt(1, 4);
            for (int index = 0; index < count; index++) {
                if (depth < 1 && random.nextInt(8) == 0) {
                    out.append(characterClass(depth + 1));
                } else {
                    out.append(pick(CLASS_ITEMS));
                }
            }
            if (random.nextInt(5) == 0) {
                out.append("&&");
                out.append(random.nextInt(2) == 0 ? characterClass(depth + 1) : pick(CLASS_ITEMS));
            }
            return out.append(']').toString();
        }

        String subject() {
            int length = random.nextInt(0, 8);
            StringBuilder out = new StringBuilder();
            for (int index = 0; index < length; index++) {
                out.append(pick(SUBJECT_ALPHABET));
            }
            return out.toString();
        }
    }

    // ---- mode lookbehind ----

    static final String[] LB_UNITS = {
        "a", "\\1", "(a)", "(?:a)", "(?:a|bc)", "(?>a)", "(?=a)", "[ab]", "\\R", "ab", "(?:ab)",
    };

    static final String[] LB_QUANTIFIERS = {
        "", "?", "*", "+", "??", "*?", "+?", "?+", "*+", "++", "{0}", "{1}", "{2}", "{0,2}", "{1,}",
        "{2,}", "{0}?", "{0}+", "{1,}?", "{1,}+", "{2,5}?", "{2,5}+",
    };

    /**
     * Which lookbehind bodies have an obvious maximum length: single
     * quantified units, pairs of them, quantified groups around them and
     * alternations, compiled after a group `(x)` so that `\1` is legal;
     * singles and pairs also run find() over a short subject.
     */
    void lookbehindGrid() {
        List<String> singles = new ArrayList<>();
        for (String unit : LB_UNITS) {
            for (String quantifier : LB_QUANTIFIERS) {
                singles.add(unit + quantifier);
            }
        }
        for (String single : singles) {
            add("lbw-single", 'f', "(x)(?<=" + single + ")c", "xaabcabcc");
        }
        for (String first : singles) {
            for (String second : singles) {
                add("lbw-pair", 'c', "(x)(?<=" + first + second + ")c", "");
            }
        }
        for (String single : singles) {
            for (String quantifier : LB_QUANTIFIERS) {
                add("lbw-nest", 'c', "(x)(?<=(?:" + single + ")" + quantifier + ")c", "");
                add("lbw-nest", 'c', "(x)(?<=(" + single + ")" + quantifier + ")c", "");
                add("lbw-nest", 'c', "(x)(?<=z(?:" + single + ")" + quantifier + ")c", "");
            }
        }
        for (String first : singles) {
            for (String second : singles) {
                add("lbw-alt", 'c', "(x)(?<=" + first + "|" + second + ")c", "");
            }
        }
    }

    // ---- mode grids: follow-up grids of the second WP7 session ----

    void grids() {
        classGrid();
        caseBitsGrid();
        lookbehindNestGrid();
        captureGrid();
        graphemeGrid();
        possessiveGrid();
        steppingGrid();
        canonicalGrid();
        minimumLengthGrid();
        codePointBehindGrid();
        wrappedChoiceGrid();
        lazyLookGrid();
        clusterBehindGrid();
        emptyRepeatGrid();
        classEscapeRound();
        anchorRound();
        lookbehindRound();
        steppingRound();
    }

    /** `[L&&...]` with one to three right-operand tokens: how `&&` groups its operands. */
    void classGrid() {
        for (String left : GRID_CLS_LEFT) {
            for (int length = 1; length <= 3; length++) {
                int total = (int) Math.pow(GRID_CLS_TOKENS.length, length);
                for (int index = 0; index < total; index++) {
                    StringBuilder right = new StringBuilder();
                    int rest = index;
                    String[] picked = new String[length];
                    for (int slot = length - 1; slot >= 0; slot--) {
                        picked[slot] = GRID_CLS_TOKENS[rest % GRID_CLS_TOKENS.length];
                        rest /= GRID_CLS_TOKENS.length;
                    }
                    for (String token : picked) {
                        right.append(token);
                    }
                    add("cls", 'f', "[" + left + "&&" + right + "]", "abc&-");
                }
            }
        }
    }

    /** Which lone code points below U+0100 an empty `&&` operand treats as a nested member. */
    void caseBitsGrid() {
        String meta = "[]\\&^-";
        String[] flags = {"(?iu)", "(?i)", "(?iU)", "(?u)", ""};
        int[] extra = {0x130, 0x131, 0x17F, 0x212A, 0x212B, 0x1E9E, 0x39C, 0x3BC};
        for (String flag : flags) {
            List<Integer> points = new ArrayList<>();
            for (int point = 0x20; point < 0x7F; point++) {
                points.add(point);
            }
            for (int point = 0xA0; point < 0x100; point++) {
                points.add(point);
            }
            for (int point : extra) {
                points.add(point);
            }
            for (int point : points) {
                String escaped = "\\x{" + Integer.toHexString(point) + "}";
                String literal = new String(Character.toChars(point));
                if (meta.indexOf(point) < 0) {
                    add("iub", 'c', flag + "[x-z" + literal + "&&&]", "");
                }
                add("iub", 'c', flag + "[x-z" + escaped + "&&&]", "");
            }
        }
    }

    /** Lookbehind maxima of nested quantified groups. */
    void lookbehindNestGrid() {
        for (String inner : GRID_LBN_INNER) {
            for (String innerQuantifier : GRID_LBN_Q2) {
                for (String wrap : GRID_LBN_WRAP) {
                    for (String outerQuantifier : GRID_LBN_Q1) {
                        String body = wrap.replace("%s", inner + innerQuantifier);
                        add("lbn", 'c', "(?<=" + body + outerQuantifier + ")", "");
                    }
                }
            }
        }
    }

    /** Group values after each backtracking shape of a repeated capture. */
    void captureGrid() {
        String[] subjects = {"ab", "aab", "aaz"};
        for (String body : GRID_CAPT_BODY) {
            for (String quantifier : GRID_CAPT_QUANTIFIER) {
                for (String wrap : GRID_CAPT_WRAP) {
                    for (String inner : GRID_CAPT_INNER) {
                        String pattern = wrap.replace("%s", inner.replace("%s", body) + quantifier);
                        for (String subject : subjects) {
                            add("capt", 'f', pattern, subject);
                        }
                    }
                }
            }
        }
    }

    /** Which sub-match ends `\b{g}` measures from. */
    void graphemeGrid() {
        for (String item : GRID_BGY_ITEM) {
            for (String quantifier : GRID_BGY_QUANTIFIER) {
                for (String subject : new String[] {"abcd", "ab"}) {
                    add("bgy", 'f', "^" + item + quantifier + "\\b{g}", subject);
                }
            }
        }
        for (String single : GRID_BGY_SINGLE) {
            for (String subject : new String[] {"abcd", "ab", "abx"}) {
                add("bgy", 'f', "^" + single + "\\b{g}", subject);
                add("bgy", 'f', "^(?:" + single + ")\\b{g}", subject);
                add("bgy", 'f', single + "\\b{g}", "z" + subject);
            }
        }
        for (String item : GRID_BGY2) {
            for (String subject : GRID_BGY2_SUBJECTS) {
                add("bgy2", 'f', "^" + item + "\\b{g}", subject);
                add("bgy2", 'f', item + "\\b{g}", "z" + subject);
                add("bgy2", 'f', "^" + item + "\\b{g}c", subject);
            }
        }
        for (String item : GRID_BGC) {
            for (String subject : GRID_BGC_SUBJECTS) {
                add("bgc", 'f', item + "\\b{g}", subject);
                add("bgc", 'f', "^" + item + "\\b{g}", subject);
                add("bgc", 'f', "\\b{g}" + item + "\\b{g}", subject);
            }
        }
    }

    /** Possessive repetitions of bodies with choices. */
    void possessiveGrid() {
        String[] subjects = {"abab", "aab", "ab", "aabab", "a", "abc", "aabc", "ababc", "aaab"};
        for (String pattern : GRID_POSSESSIVE) {
            for (String subject : subjects) {
                add("ps", 'f', pattern, subject);
            }
        }
    }

    /** Whether `find` steps over a low surrogate, with and without `(?c)`. */
    void steppingGrid() {
        String[] prefixes = {"", "(?c)", "(?c:", "(?i)(?c)", "(?u)(?c)"};
        String grinning = new String(Character.toChars(0x1F600));
        for (String item : GRID_STEP_ITEMS) {
            for (String prefix : prefixes) {
                String close = prefix.equals("(?c:") ? ")" : "";
                add("st", 'f', prefix + "(?:" + item + "x)?" + close, grinning + "b");
                add("st", 'f', "(?:" + item + "x)?" + prefix + close, grinning + "b");
            }
        }
    }

    // ---- third WP7 session: grids that pinned the last full-fuzz rows ----

    static final String SMILE = "😀";

    /**
     * Where `find` stops trying starts, seen through `\b{g}` reading past the
     * end: the first subject length that throws, less one, is the minimum
     * length (family `mlx`).
     */
    void minimumLengthGrid() {
        String[] suffixes = {
            "z", SMILE, SMILE + SMILE, "x" + SMILE + "y", "(?i)" + SMILE + SMILE, "\\x{1F600}\\x{1F600}",
            "[" + SMILE + "]{2}", "\\X{2}", "\\R{2}", "(?:x?y){1,}", "(?:x?y){2,}", "(?:x?y){1,}zz",
            "z(?:x?y){1,}", "zz(?:x?y){1,}zz", "(?:x?y){1}z", "(?:x?y){2}", "(?:x?y){1,}?zz", "(?:x?y)+zz",
            "(?:x?y)*zz", "(x?y)+zz", "(?:x?y){1,}+zz", "(?:x?y){0,3}zz", "(?:yy){1,}zz", "(?:yy){2}zz",
            "(?:(y)y){1,}zz", "(?:y|z){1,}zz", "(?:yy|zz){1,}zz", "(?:y\\b{g}){1,}zz", "(?>x?y){1,}zz",
            "(?:(?>x?y)){1,}zz", "(?:x?y)zz", "(?:(?:x?y){1,}zz)zz", "((?:x?y){1,}zz)zz", "(?:(?:x?y){1,}|q)zz",
            "(?:q|(?:x?y){1,})zz", "(?:(?:x?y){1,}zz|qqqqq)", "(?:(?:x?y){1,}zz){1,}zz", "(?=(?:x?y){1,})zz",
            "(?:\\X){1,}zz", "(?:\\R){1,}zz", "(?:[xy]){1,}zz", "(?:" + SMILE + "){1,}zz", "(?:x){2,}zz",
            "(?:x?y)?zz", "(?:x?y)??zz", "(?:x?y){0,1}zz", "(?:x?y){0}zz", "(?:x?y)?zz(?:x?y)?zz",
            "(?:(?:x?y){1,})?zz", "(?>(?:x?y){1,}zz)zz", "(?i:(?:x?y){1,}zz)zz", "(?:(?:x?y){1,}zz){2}+zz",
            "(?:zz(?:x?y){1,}zz){2}+zz", "(?c)e\\u0301zz", "(?:ab|cd){1,}zz",
        };
        for (String suffix : suffixes) {
            for (int length = 1; length <= 9; length++) {
                add("mlx", 'f', "\\b{g}a{0,9}+" + suffix, "a".repeat(length));
            }
        }
    }

    /**
     * Which starts a lookbehind tries when the pattern holds a supplementary
     * literal and the window's maximum wrapped below 0 (families `lbx`, `lbs`).
     */
    void codePointBehindGrid() {
        String[] subjects = {"bbbb", "bbbb" + SMILE, SMILE + "bbb", "b" + SMILE + "bb" + SMILE + SMILE + "b",
            SMILE + SMILE + SMILE, "bbbbc", "bbbbcc", "bbbbbbbb"};
        int[][] bounds = {{0, 1}, {0, 2}, {1, 1}, {1, 2}, {2, 3}, {0, 3}, {1, 3}, {2, 2}, {3, 4}};
        for (int[] bound : bounds) {
            String b = "b{" + bound[0] + "," + bound[1] + "}";
            String[] bodies = {"(?<=" + b + SMILE + "*)", "(?<=" + SMILE + "*" + b + ")", "(?<=" + b + SMILE + "+)",
                "(?<=[b" + SMILE + "]{" + bound[0] + "," + bound[1] + "}" + SMILE + "*)", "(?<!" + b + SMILE + "*)",
                "(?<=" + b + "x*)", "(?<=" + b + "\\x{1F600}*)"};
            for (String body : bodies) {
                for (String subject : subjects) {
                    add("lbx", 'f', body, subject);
                }
                add("lbx", 'm', "b*" + body + "c*", "bbbbc");
                add("lbx", 'm', "b*" + body + "c*", "bbbbcc");
            }
        }
        String[] atoms = {SMILE, "\\x{1F600}", "[" + SMILE + "]", "𝐀", "(?i)" + SMILE, "a"};
        String[] shapes = {"(?<=%s*)", "(?<=}?%s*)", "(?<=}?%s+)", "(?<=}}?%s*)", "(?<=(?:}|)%s*)", "(?<=%s*}?)",
            "(?<!}?%s*)", "(?<=}{0,1}%s*)", "(?<=}??%s*)", "(?<=}?+%s*)"};
        for (String atom : atoms) {
            for (String shape : shapes) {
                for (String subject : new String[] {"", "a", SMILE, "a" + SMILE, "}", "}" + SMILE}) {
                    add("lbs", 'f', shape.replace("%s", atom), subject);
                }
            }
        }
    }

    /**
     * Lookbehind maxima of repeated bodies holding an alternation whose
     * branches all wrapped below 0 (family `lbw3`).
     */
    void wrappedChoiceGrid() {
        String choice = "(?>b+a|xy+)";
        String[] around = {"", "B", "BC", "(?=x)", "\\b", "(?:)", "x?", "x*", "x{0}", "(x)", "(?:x|y)", "B*",
            choice, "B" + choice, "(?<=x)", "$", "x{2}", "(?>x)", "\\X", "\\R"};
        String[] shapes = {"(?<=(?:%s){1}+)", "(?<=(?:%s)++)", "(?<=(?:%s){2}+)", "(?<=(?>%s){1})",
            "(?<=(?>%s){1,})", "(?<=(?:%s)?+)", "(?<=(?:%s){0,1}+)", "(?<=(?:%s){0}+)", "(?<=(?:%s){1})"};
        for (String extra : around) {
            for (String shape : shapes) {
                add("lbw3", 'c', shape.replace("%s", choice + extra), "");
                add("lbw3", 'c', shape.replace("%s", extra + choice), "");
            }
        }
        String[] choices = {"(?>b+a|xy)", "(?>b+|xy+)", "(?:b+a|xy+|z+)", "(?>b+a)", "(?:b*a)", "(?:b+a|b+a)",
            "(?:b+ab+a|xy+)", "(?>b+a)B"};
        for (String other : choices) {
            for (String shape : shapes) {
                add("lbw3", 'c', shape.replace("%s", other), "");
                add("lbw3", 'c', shape.replace("%s", other + "B"), "");
            }
        }
    }

    /** Lazy quantifiers on lookarounds and anchors, before back-references and `\b{g}` (families `lzq`, `lzb`). */
    void lazyLookGrid() {
        String[] looks = {"(?=(a))", "(?<=(a))", "(?!(b))", "(?=(a)|(b))", "(?=a*(a))", "(?=())", "(?=(){2})"};
        String[] quantifiers = {"??", "?", "{0,1}?", "*?", "{1,2}?", "{0,2}?", "+?", "{1}?", "{0}?", "{1,}?",
            "?+", "{0,1}", "*"};
        for (String look : looks) {
            for (String quantifier : quantifiers) {
                for (String tail : new String[] {"\\w", "\\1", "\\w\\1", "(?:\\1|\\w)", "\\w*"}) {
                    for (String subject : new String[] {"a", "aa", "ba", ""}) {
                        add("lzq", 'f', look + quantifier + tail, subject);
                    }
                }
            }
        }
        String[] lazy = {"(?!x)??", "(?=\\w)??", "(?!x)?", "(?=\\w)?", "\\b{g}??", "\\b??", "(?!x){0,1}?",
            "(?=\\w\\w)??", "(?!\\w)??", "(?=)??", "(?<=\\w)??", "(?<!x)??", "(?=(\\w))??"};
        for (String look : lazy) {
            for (String before : new String[] {"", "a", "\\w", "a?"}) {
                for (String after : new String[] {"\\b{g}", "\\b{g}a", "a\\b{g}", "\\w\\b{g}", "\\b{g}$",
                    "\\w\\w\\b{g}", "\\w+\\b{g}b"}) {
                    for (String subject : new String[] {"ab", "a", "é", "abc"}) {
                        add("lzb", 'f', before + look + after, subject);
                    }
                }
            }
        }
    }

    /**
     * `\X` and `(?c)` classes inside lookbehinds, and `\b{g}` after a
     * repeated `(?c)` class (families `lbg`, `cbg`).
     */
    void clusterBehindGrid() {
        String[] inners = {"()", "(x?)", "(\\G*?)", "(\\G*)", "(\\b*?)", "(\\G)"};
        for (String inner : inners) {
            for (String quantifier : new String[] {"{0,2}+", "*+", "{0,2}", "*", "?+", "{1,2}+", ""}) {
                for (String shape : new String[] {"(?<!a%s\\X)", "(?<!a%sb)", "(?<=a%sb)|", "(?<!a%s(?c)[b])"}) {
                    for (String subject : new String[] {"xAa", "Aaz", "aa", "ab"}) {
                        add("lbg", 'f', "(?i)" + shape.replace("%s", inner + quantifier), subject);
                    }
                }
            }
        }
        String[] cores = {"(?c:[^\\d]*\\b{g}s)", "(?c)[^\\d]*\\b{g}s", "(?c)[^\\d]+\\b{g}s", "(?c)[^\\d]*?\\b{g}s",
            "(?c)[^\\d]*+\\b{g}s", "(?c)[^\\d]{0,9}\\b{g}s", "(?c)[a-z]*\\b{g}s", "(?c)\\p{L}*\\b{g}s",
            "(?c)[^\\d]\\b{g}s", "(?c)[^\\d]{2}\\b{g}s", "(?c)(?:[^\\d])*\\b{g}s", "\\X*\\b{g}s", "(?c)[^\\d]*\\b{g}",
            "(?c)\\w*\\b{g}s"};
        for (String core : cores) {
            for (String subject : new String[] {"ßb_\uD83D", "ab", "abc", "a", "é", "ss", "xs", "a\r\n"}) {
                for (char op : new char[] {'m', 'f', 'l'}) {
                    add("cbg", op, core, subject);
                }
            }
        }
    }

    /** Quantified flag groups and empty groups before `\b{g}` (family `bge`). */
    void emptyRepeatGrid() {
        String[] middles = {"(?ms){1,}", "(?ms)*", "(?ms){2}", "(?ms){0,3}", "(?ms){1,}?", "(?ms){1,}+",
            "(?:){1,}", "(?:)*", "(?:){2}", "(?ms)", "", "\\b+", "(?=)+", "(?ms){1,}(?ms){1,}", "(?i){0}",
            "(?ms:){1,}", "(?ms){1,3}"};
        for (String middle : middles) {
            for (String head : new String[] {"a{1,3}", "a", "a+", "a{1,3}?", "(?:a|b){1,3}"}) {
                for (String subject : new String[] {"ab", "aab", "aaaa", "a", "ba", "á"}) {
                    add("bge", 'f', head + middle + "\\b{g}", subject);
                    add("bge", 'm', head + middle + "\\b{g}", subject);
                }
            }
        }
    }

    /** Escapes before `-` in a class, and digit escapes as range ends (families `esc`, `cde`). */
    void classEscapeRound() {
        String subject = "\u000B\n\u0085-a\t b ";
        for (String escape : ROUND_ESC) {
            for (String shape : ROUND_ESC_SHAPES) {
                String pattern = shape.replace("%s", escape);
                add("esc", 'f', pattern, subject);
                add("esc", 'c', pattern, "");
            }
        }
        for (String pattern : ROUND_CDE) {
            add("cde", 'c', pattern, "");
            add("cde", 'f', pattern, "3a5\bb9");
        }
    }

    /**
     * What `\b{g}` measures from after optional and zero-width constructs,
     * repeated atomic alternations and repeated empty groups (families
     * `bga`, `bgl`, `cge`).
     */
    void anchorRound() {
        for (String item : ROUND_BGA) {
            for (String subject : ROUND_BGA_SUBJECTS) {
                add("bga", 'f', item + "\\b{g}", subject);
                add("bga", 'f', item + "\\b{g}\\V|", subject);
                add("bga", 'f', "(?<=" + item + "\\b{g})", subject);
                add("bga", 'f', "(?=" + item + "\\b{g})", subject);
                add("bga", 'f', "(?<=" + item + "(?:\\b{g}))", subject);
            }
        }
        for (String item : ROUND_BGL) {
            for (String subject : new String[] {"éÉAµ\u0085", "xyAz", "abAc", "xxx", "AAx"}) {
                add("bgl", 'f', item, subject);
            }
        }
        for (String group : ROUND_CGE) {
            for (String quantifier : ROUND_CGE_QUANTIFIERS) {
                for (String subject : new String[] {"xa", "a", "aa", "ab"}) {
                    add("cge", 'f', group + quantifier, subject);
                    add("cge", 'f', "(?U)" + group + quantifier, subject);
                }
            }
        }
    }

    /** Lookbehind maxima: lazy and alternated parts, optional parts, counted atomic groups (`lbm`, `lbo`, `lbw`, `lbc`). */
    void lookbehindRound() {
        for (String body : ROUND_LBM) {
            for (String kind : new String[] {"(?<!%s)", "(?<=%s)"}) {
                String pattern = kind.replace("%s", body);
                add("lbm", 'c', pattern, "");
                for (String subject : new String[] {"ÉsSŸ", "xb", "a}b", "bbb", "Ab"}) {
                    add("lbm", 'f', pattern, subject);
                }
            }
        }
        for (String prefix : ROUND_LBO_PREFIXES) {
            for (String optional : ROUND_LBO_OPTIONAL) {
                for (String quantifier : ROUND_LBO_QUANTIFIERS) {
                    add("lbo", 'c', "(?<=" + prefix + optional + quantifier + ")", "");
                    add("lbo", 'c', "(?<!" + prefix + optional + quantifier + "x)", "");
                }
            }
        }
        for (String item : ROUND_LBW) {
            for (String wrap : new String[] {"%s", "%s|x"}) {
                String pattern = wrap.replace("%s", item);
                String positive = wrap.replace("<!", "<=").replace("%s", item.replace("<!", "<="));
                add("lbw", 'c', pattern, "");
                for (String subject : new String[] {"I_\ra", "a", "", "ba", "}0a"}) {
                    add("lbw", 'f', pattern, subject);
                    add("lbw", 'f', positive, subject);
                }
            }
        }
        for (String body : ROUND_LBC_BODIES) {
            for (String quantifier : ROUND_LBC_QUANTIFIERS) {
                for (String after : new String[] {"", "c", "c{2}\\b{g}"}) {
                    for (String kind : new String[] {"(?<=", "(?<!"}) {
                        add("lbc", 'c', kind + "(?>" + body + ")" + quantifier + after + ")", "");
                    }
                    add("lbc", 'c', "(?<=(?:" + body + ")" + quantifier + after + ")", "");
                }
            }
        }
    }

    /** Which sets make `find` step by code point, with and without `(?c)` (families `cst`, `stp`, `stq`). */
    void steppingRound() {
        for (String item : ROUND_CST) {
            for (String prefix : new String[] {"(?c)", ""}) {
                for (String subject : ROUND_CST_SUBJECTS) {
                    add("cst", 'f', prefix + item, subject);
                }
                add("cst", 'f', prefix + "b|" + item, ROUND_CST_SUBJECTS[0]);
                add("cst", 'f', prefix + "(?:" + item + ")", ROUND_CST_SUBJECTS[0]);
            }
        }
        String letter = "𝐀";
        for (String item : ROUND_STP) {
            for (String prefix : ROUND_STP_PREFIXES) {
                String pattern = prefix.contains("%s") ? prefix.replace("%s", item) : prefix + item;
                for (String subject : new String[] {letter, "a" + letter + "b", letter + letter}) {
                    add("stp", 'f', pattern, subject);
                }
            }
        }
        for (String item : ROUND_STQ) {
            for (String prefix : new String[] {"(?c)", ""}) {
                String[] patterns = {prefix + item + "|[^\\x{1D400}]", prefix + "[^\\x{1D400}]|" + item,
                    prefix + "(?:" + item + ")?[^\\x{1D400}]"};
                for (String pattern : patterns) {
                    for (String subject : new String[] {letter, "a" + letter + "b"}) {
                        add("stq", 'f', pattern, subject);
                    }
                }
            }
        }
    }

    /** `(?c)` classes and properties over decomposed sequences, marks in every order. */
    void canonicalGrid() {
        for (String base : GRID_CANON_BASES) {
            for (String prefix : new String[] {"", "(?c)"}) {
                for (String subject : GRID_CANON_SUBJECTS) {
                    add("cn1", 'f', prefix + base, subject);
                }
            }
        }
        for (String flag : GRID_CANON_FLAGS) {
            for (String body : GRID_CANON_BODIES) {
                for (String subject : GRID_CANON_CASE_SUBJECTS) {
                    add("cn2", 'f', flag + body, subject);
                }
            }
        }
        List<String> sequences = new ArrayList<>();
        for (String base : GRID_NFD_BASES) {
            sequences.add(base);
            markOrders(base, new boolean[GRID_NFD_MARKS.length], 3, sequences);
        }
        for (String cls : GRID_NFD_CLASSES) {
            for (int index = 0; index < sequences.size(); index += 3) {
                String subject = sequences.get(index);
                add("cn3", 'f', "(?c)" + cls, subject);
                add("cn3", 'f', "(?c)" + cls + "+", subject + "x");
            }
        }
        for (String subject : sequences) {
            add("cn4", 'f', "(?c)[éếệê]", subject);
            add("cn4", 'f', "(?c)[^é]", subject);
            add("cn4", 'f', "(?c)\\p{L}", subject);
            add("cn4", 'f', "(?c)é", subject);
        }
    }

    /** Every ordering of up to `depth` distinct marks after `prefix`. */
    static void markOrders(String prefix, boolean[] used, int depth, List<String> out) {
        if (depth == 0) {
            return;
        }
        for (int mark = 0; mark < GRID_NFD_MARKS.length; mark++) {
            if (used[mark]) {
                continue;
            }
            used[mark] = true;
            String next = prefix + GRID_NFD_MARKS[mark];
            out.add(next);
            markOrders(next, used, depth - 1, out);
            used[mark] = false;
        }
    }

    static final String[] ROUND_ESC = {
        "\\v", "\\h", "\\s", "\\d", "\\w", "\\V", "\\H", "\\S", "\\R", "\\e", "\\t", "\\n", "\\cK", "\\x0B",
        "\\p{L}", "\\N{LATIN SMALL LETTER A}", "\\b", "\\X", "\\a", "\\f", "\\0141", "\\u000B",
    };
    static final String[] ROUND_ESC_SHAPES = {
        "[%s-]", "[^%s-]", "[%s-a]", "[%s-\\x{FFFF}]", "[a%s-]", "[%s-[b]]", "[%s-&&a]", "[b-%s]",
        "[[ab]%s-]", "[%s-%s]", "[%s]", "[%s-x-z]",
    };
    static final String[] ROUND_BGA = {
        "(?!a)?", "(?!a)", "(?=)?", "(?=)", "(?:)?", "(?:(?!a))?", "()?", "(?>)?", "(?!a)??", "(?!a)?+",
        "(?:(?!a)|)", "(?!a)*", "(?!a){0,1}", "(?!a){1}", "(?=k|)?", "(?!^_.c)?", "(?!^)?", "(?!^_)?",
        "(?=a)?", "(?<=a)?", "(?<!a)?", "\\b+", "\\b", "\\b{1}", "\\b*", "\\B?", "^?", "$?", "\\b?",
        "(?:\\b)?", "(?:\\b)+", "(?:\\b){1,2}", "\\b{g}+", "\\b{g}?", "\\b{g}{2}", "\\Z+", "\\Z", "(?:\\Z)+",
        "\\z+", "\\G+", "\\A+", "x?", "x*", "(?:x)?", "(x)?", "(?:x|)", "\\b+?", "\\b++", "(?:\\b+)",
    };
    static final String[] ROUND_BGA_SUBJECTS = {
        "k\u0131\r\u0308", "abcd", "\u00DFx\u017F_", "B\n", "a\u0301b", "ab",
    };
    static final String[] ROUND_CGE = {
        "(a(?:()){0,2})", "(a(()){0,2})", "(a(){0,2})", "(a(?:()){0,2}?)", "(a(?:()){1,2})", "(a(?:()){2})",
        "(a(?:()){0,1})", "(a(?:()){0,})", "(a(?:()){0,2}+)", "(a(?:(b?)){0,2})", "(a(?:(x*)){0,2})",
        "(a(?:()|x){0,2})", "(a(?i:()){0,2})", "(a(?:()b?){0,2})",
    };
    static final String[] ROUND_CGE_QUANTIFIERS = {
        "{1,}?", "{1,}", "", "+", "*?", "{1,2}?", "{1}",
    };
    static final String[] ROUND_CST = {
        "\\P{L}", "[\\P{L}]", "[\\P{L}a]", "[^a]", "[^\\x{1F600}]", "\\p{So}", "[\\p{So}]", "\\S", "[\\S]",
        "\\W", ".", "[^\\d]", "\\D", "\\x{1F600}", "[\\x{1F600}]", "[a-\\x{1F600}]", "[\\P{L}[kk\u00E9]k]",
        "[kk\u00E9]", "[[k]\\P{L}]", "[a[^b]]", "[^a[b]]", "\\p{Cs}", "[\\p{Cs}]", "\\p{IsAlphabetic}",
        "[^\\p{L}]", "\\P{Lu}", "[\\D]", "[\\W]", "\\p{InBasic_Latin}", "[^\\uD83D]", "\\uDE00", "[\\uDE00]",
        "\\x{DE00}", "[^\u00E9]", "[\\x{1F600}-\\x{1F64F}]", "\\N{GRINNING FACE}", "\\p{Lower}",
        "[\\p{Lower}]", "\\p{javaLowerCase}", "\\h", "\\V", "[\\V]", "\\H", "\\w", "[\\w]", "\\s", "\\X",
        "\\R",
    };
    static final String[] ROUND_CST_SUBJECTS = {
        "1\uD835\uDC00\u00E9i", "a\uD83D\uDE00b", "\uD835\uDC00", "\uD83D\uDE00\uD83D\uDE00",
        "x\uDC00\uD800y",
    };
    static final String[] ROUND_LBM = {
        "a*?}", "a*?}|A", "A|a*?}", "[a\\w]*?}|A*(?<=)([^b])", "[a\\w]*?}|A*([^b])", "a*?}|A*b", "a+?}|b",
        "a*?|b", "a{0,}?}|b", "a{1,}?}|b", "a??}|b", "(?:a*?)}|b", "(?:a)*?}|b", "a*?b*?|c", "a*}|b", "a+}|b",
        "a*+}|b", "b|a*?", "A*([^b])", "A*b", "(?:a*?}|b)", "a*?}|bb", "a*?}|b{2}", "x(?:a*?}|b)",
        "(?:a*?}|b)x", "a*?", "a*?}", "}a*?", "a*?a*?",
    };
    static final String[] ROUND_STP = {
        "\\P{L}", "[\\P{L}]", "[^\\p{L}]", "\\p{Cs}", "[\\p{Cs}]", "\\P{Lu}", "[^\\p{Lu}]", "[^\\x{1D400}]",
        "\\P{IsAlphabetic}", "[^\\p{IsAlphabetic}]", "[^\\p{L}a]", "[\\x{DC00}]", "[\\uDC00]", "\\uDC00",
        "\\x{DC00}", "[^\\x{1D400}-\\x{1D4FF}]", "[\\x{DC00}-\\x{DFFF}]", "[^\\P{Cs}]", "[\\P{L}&&[^a]]",
        "[\\P{L}&&\\P{N}]", "[^\\x{1D400}\\x{1F600}]", "\\P{Alpha}", "\\P{javaLetter}", "[^\\p{javaLetter}]",
        "\\p{IsSurrogate}", "\\P{IsLatin}", "[\\P{L}a]", "[a\\P{L}]", "[[a]\\P{L}]", "[\\P{L}[a]]",
        "[^a&&\\P{L}]", "\\P{InMathematical_Alphanumeric_Symbols}",
        "[^\\p{InMathematical_Alphanumeric_Symbols}]", "[\\p{Cs}a]", "[^[\\p{L}]]", "[^\\p{L}[a]]", "\\p{Cn}",
        "\\P{Lu}\\P{Lu}", "(?:\\P{L})", "(?:\\P{L}|x)",
    };
    static final String[] ROUND_STP_PREFIXES = {
        "(?c)", "", "(?c:%s)", "x|(?c)", "(?c)x|", "(?i)(?c)", "(?u)(?c)",
    };
    static final String[] ROUND_LBO_PREFIXES = {
        "", "a", "a*?", "a*", "a+?", "\\B+", "a{0,2147483646}", "a*?b", "(?:a|b)", "a{2147483647}",
    };
    static final String[] ROUND_LBO_OPTIONAL = {
        "c", "c*?", "c*", "c+?", "c++", "(?:c*?)", "(?>c*?)", "(?>c+?)", "(?>c++)", "(?:c|d)",
        "(?>c++\\b{1,})", "(c*?)", "(?:c*)",
    };
    static final String[] ROUND_LBO_QUANTIFIERS = {
        "?", "??", "?+", "{0,1}", "*", "{0,2}",
    };
    static final String[] ROUND_STQ = {
        "\\w", "\\W", "\\s", "\\S", "\\d", "\\D", "\\h", "\\H", "\\v", "\\V", ".", "\\X", "\\R", "[\\w]",
        "[\\W]", "[\\S]", "[\\D]", "\\p{L}", "\\p{Lu}", "[\\p{L}]", "\\P{L}", "[^a]", "x", "\\x{1D400}",
        "\\uD835", "[\\x{1D400}]", "\\p{javaLowerCase}", "\\p{Alpha}", "\\p{IsAlphabetic}",
        "\\N{LATIN SMALL LETTER A}",
    };
    static final String[] ROUND_BGL = {
        "(?>\\b{g}|A){1,}", "(?:\\b{g}|A){1,}", "(?>\\b{g}|A)+", "(?>\\b{g}|A)", "(?>\\b{g}|A){1,}\u00FF*",
        "(?>\\b{g}){1,}", "\\b{g}{1,}", "(?:\\b{g}){1,}", "(?>\\b{g}|A){2,}", "(?>\\b{g}|A)*",
        "(?>\\b{g}|A){1,3}", "(\\b{g}|A){1,}", "(?>\\b{g}|A)++", "(?>\\b{g}|A)+?", "(?>A|\\b{g}){1,}",
        "(?>\\b{g}|A){1}", "(?>\\b{g}|A){1,}x*", "(?>\\b{g}|(?i)[[\u0301&][ab]]){1,}\u00FF*", "(?>\\b{g})+",
        "(?>\\b{g})", "(?:\\b{g})+", "(?:\\b{g}|A)+", "(?:\\b{g}|A)",
    };
    static final String[] ROUND_LBW = {
        "(?<!(}0{1,}\\A)?\\Ga?+)", "(?<!(}0{1,})?\\Ga?+)", "(?<!(}0{1,})?)", "(?<!(?:}0{1,})?)",
        "(?<!(?:0{1,})?)", "(?<!(?:}0*)?)", "(?<!}?0*)", "(?<!(?:}0{1,})?a?+)", "(?<!(?:}0{1,})?a?)",
        "(?<!(?:}0{1,})?a)", "(?<!(?:}0{1,})?\\G)", "(?<!0*a)", "(?<!}0*a?+)", "(?<!(?:}0*)?a?+)",
        "(?<!(?:}0*)?a?+x?+)", "(?<!(?:}0*){0,1}a?+)", "(?<!(?:}0*)??a?+)", "(?<!(?>}0*)?a?+)",
        "(?<!(}0*)?a{0,1}+)", "(?<!(?:}0*)?(?:a)?+)", "(?<!(?:}0*)?[a]?+)", "(?<!(?:0*)?a?+)",
        "(?<!(?:}}0*)?a?+)",
    };
    static final String[] ROUND_CDE = {
        "[\\1]", "[\\3]", "[\\9]", "[a-\\3]", "[\\3-5]", "[\\x{1F600}-\\3]", "[0-\\3D]", "[\\0]", "[\\8]",
        "[0-\\9]", "[\\3a]", "[^\\3]", "[\\3&&3]", "[\\k<a>]", "[\\g]", "[\\i]", "[\\y]", "[a-\\y]",
        "[a-\\k]", "[a-\\1]", "[\\B]", "[a-\\B]", "[\\b]", "[a-\\b]", "[\\X]", "[\\R]", "[\\G]", "[\\Z]",
        "[\\A]", "[\\z]", "[\\Q]\\E]", "[a-\\Q]\\E]", "[a-\\E]", "[a-\\Qb\\E]", "[a-\\p{L}]", "[a-\\P{L}]",
        "[a-\\N{LATIN SMALL LETTER B}]",
    };
    static final String[] ROUND_LBC_BODIES = {
        "b{1,}a|x", "b*a|x", "a|bc", "b+|x", "b{1,}a\u0130{1,3}|x\\D.\\p{IsPunctuation}{1,}", "a|b", "b*|x",
        "b{1,}|x", "b+a|xy+", "ab|c*", "a*?b|c",
    };
    static final String[] ROUND_LBC_QUANTIFIERS = {
        "{0,2}?", "{0,2}", "{0,2}+", "{2}", "{1,3}", "{1,3}?", "?", "*", "+", "{0,1}", "{1}",
    };

    static final String[] GRID_CLS_TOKENS = {
        "[a]", "[b]", "[c]", "a", "b", "c", "&", "&&",
    };

    static final String[] GRID_CLS_LEFT = {
        "a", "ab", "abc", "[a]", "[ab]", "",
    };

    static final String[] GRID_LBN_INNER = {
        "a", "(?:a|bc)", "(?>a|bc)", "(?>a)", "(?=a|bc)", "(?!a|bc)", "(?<=a|bc)", "(a|bc)", "\\X", "(?:a)",
        "(a)", "(?:a{1,2})", "(?>a{1,2})", "\\b", "(?i)", "(?:)", "[a]", "(?:a|b)",
    };

    static final String[] GRID_LBN_Q2 = {
        "", "{0}", "{0}?", "{0}+", "?", "??", "?+", "{2}", "{2}?", "{1,2}", "{1,2}?", "{1,2}+", "*",
    };

    static final String[] GRID_LBN_WRAP = {
        "(?:%s)", "(%s)", "(?>%s)", "(?:%s|)", "(?:z%s)",
    };

    static final String[] GRID_LBN_Q1 = {
        "", "{0}", "{0,2}?", "{2}", "{1,3}", "?", "*?", "{2}+",
    };

    static final String[] GRID_CAPT_BODY = {
        "a", "a|b", "a+?", "a*", "(?:a)", "a(?=.)", "a{1,}?", "(?:a|b)c?", "[ab]",
    };

    static final String[] GRID_CAPT_QUANTIFIER = {
        "{2}", "{2}?", "{2}+", "{2,}", "{2,}?", "{2,}+", "{2,3}", "{2,3}?", "{2,3}+", "+", "+?", "++", "*",
        "*?", "*+", "?", "??", "?+", "{3}", "{3}+",
    };

    static final String[] GRID_CAPT_WRAP = {
        "(?:%sz)?", "%sz|", "(?:%s)?+", "(?:%sz)?+", "(?>%sz)?", "%s(?!a)",
    };

    static final String[] GRID_CAPT_INNER = {
        "(%s)", "((%s))", "(?:(%s))", "(%s)()",
    };

    static final String[] GRID_BGY_ITEM = {
        "[ab]", "(?:a|b)", "(a|b)", "(?>a|b)", "(?:[ab])", "([ab])", "(?>[ab])", "(?:[ab]|xy)", "(?:xy|[ab])",
        "(?=[ab])[ab]", "[ab](?=[a-d])", "(?:[ab](?=.))", "(?:[ab]x?)", "(?:[ab]x??)", "(?:[ab]x?+)",
        "(?:[ab]x*)", "(?:[ab]x{0})", "(?:(?:a|b))", "(?:(?:a|b)x?)", "(?:\\w(?<=[ab]))", "[ab](?<=[ab])",
        "(?:[ab](?!x))", "(?:[ab](?:))", "(?:[ab]\\b{g})", "(?:)[ab]", "(?:[ab]|)",
    };

    static final String[] GRID_BGY_QUANTIFIER = {
        "{2}", "{2}?", "{2}+", "{1,2}", "{1,2}?", "{1,2}+", "*", "*?", "*+", "+", "+?", "++", "{2,}", "{0,2}",
        "{2,}?", "{2,}+", "{0,2}+",
    };

    static final String[] GRID_BGY_SINGLE = {
        "(?:ab)", "(ab)", "(?>ab)", "(?=ab)ab", "a(?=b)b", "ab(?=c)", "ab(?!x)", "(?<=)ab", "ab(?<=b)",
        "(?:ab)?", "(?:ab)??", "(?:ab)?+", "(?:ab|x)", "(?:x|ab)", "(?:ab){1}", "(?:ab){1}+", "(?:ab){1}?",
        "(ab)?+", "a(?:b)?+", "a(?:b|x)?+", "ab", "a[b]", "a(?:b)", "a(b)", "a(?>b)", "a(?:b|x)", "a(?:x|b)",
        "a(b|x)", "ab?", "ab??", "ab?+", "ab*+", "ab++", "ab{1}+", "a(?:b)*+", "a(?:b)++", "a(?:b)*",
        "a(?:b)+?", "a\\X", "\\X\\X", "\\X{2}", "(?:\\X){2}", "\\X+?", "a(?:b\\b)", "a(?=b).", "a(?!x).",
        "(?:a(?=b))b", "(?>a)b", "(?>a)(?>b)", "(?:a)(?:b)", "(a)(b)", "a(?:(?:b))", "a(?:(?:b)|x)",
        "a(?:(?>b)|x)", "(?:a|x)(?:b|x)", "(?:(?:a|x)b)", "(?:a(?:b|x))", "(?:(?:a|x)(?:b|x))", "a(?:b){1,1}",
        "a(?:b|x){1}", "a(?:b|x){1}+", "a(?:b|x){1}?", "a(?:b|x){1,2}", "a(?:b|x)?", "a(?:b|x)??",
    };

    static final String[] GRID_BGY2 = {
        "ab(?<=a.)", "ab(?<=(?:b))", "ab(?<!x)", "a(?<=a)b", "ab(?=)", "ab(?!)?", "a{1}b", "ab{1}",
        "a(?:b){1}", "a(?:b){0}b", "a(?:x){0}b", "ab(?:x){0}", "ab(?:x){0}+", "ab(?:x){0}?", "ab(?:x|y){0}",
        "ab(x){0}", "ab++", "ab*+", "ab?+", "a[b]++", "a\\w{1}+", "a\\w{1,2}+", "a\\w{1}?", "a\\w{1,2}?",
        "a\\w??", "(ab)\\1{0}", "(a)(?:\\1|b)", "(b)?a(b)", "a\\b{g}b", "ab\\b{g}", "a\\Rb", "ab$", "ab\\b",
        "ab\\B?", "a(?:)*b", "a(?:x?)*b", "a(?:x?){2}b", "a(?:b)+?", "a(?:b){1,2}?", "a(?:b|x)+?",
        "(?:a|x)+?b", "a(?:b|x)*?", "a(?=b)(?:b)", "a(?:(?=b)b)", "a(?:b(?=c))", "a(?:b(?=c))?",
        "a(?:b(?=c))?+", "a(?:b(?=c))??", "a(?>b(?=c))", "a(?:b(?<=b))", "a(?:b(?<=(?=b).))",
        "ab(?<=(?:a|b){1})", "ab(?<=(?>b))", "ab(?<=b{1})", "ab(?<=b{1}+)", "a(?:b\\b{g})", "a(?:b\\b{g}){1}",
        "(?:a\\b{g}b)", "a(?:\\b{g}b)", "a(?:\\b{g}b)+", "a(?:\\b{g}b)*", "(?=a)ab", "(?=ab)ab", "(?=abc)ab",
        "(?!x)ab", "(?=a(?=b))ab", "(?:(?=a)a)b", "a(?:(?!x)b)", "a\\X", "a\\X?", "a\\X*", "a\\X+", "a\\X{1}",
        "a(?:\\X)", "a(?>\\X)", "a(\\X)", "a(?=\\X)b", "a\\X{0}b", "a[\\x{1F600}b]", "a.", "a(?s:.)",
        "a\\p{L}", "a\\N{LATIN SMALL LETTER B}", "\\Qab\\E", "a(?i)b", "a(?i:b)", "(?i)ab", "(?iu)ab",
        "a(?:b|bc)", "a(?:bc|b)", "a(?:b|bc)c?", "(?:a|ab)b?", "a(?>b|bc)", "a(b|bc)",
    };

    static final String[] GRID_BGY2_SUBJECTS = {
        "abcd", "ab", "abc",
    };

    static final String[] GRID_BGC = {
        ".", "..", "\\X", "(?:.)", "(?:.){1}", ".{1}", "(?=.).", ".(?=.)", "(?>.)", ".(?<=.)", "(.)", "..?",
        ".+?", "(?:.)+?", "(?:.)?+", ".++", ".{2}", "(?:.){2}", "(?:..)", "\\w", "\\p{M}", "[^x]", "\\R",
        "(?=..)", "(?=...)", "(?=.)", "(?=.)..", "\\X\\X", "(?:\\X)",
    };

    static final String[] GRID_BGC_SUBJECTS = {
        "e\u0301x", "xe\u0301", "\r\nx", "x\r\n", "\uD83D\uDC68\u200D\uD83D\uDC69x", "\u1100\u1161x",
        "e\u0301\u0302x", "\uD83C\uDDEB\uD83C\uDDF7x",
    };

    static final String[] GRID_POSSESSIVE = {
        "(?:a|ab){2}+$", "(?:a|ab){2,}+$", "(?:a|ab)++$", "(?:a|ab)*+$", "(?:a|ab){1,3}+$", "(a|ab){2}+$",
        "(?:a|ab)?+b$", "(?:a+?){2}+$", "(?:a+?)++$", "(?:a*?b)++$", "(?:ab|a){2}+$", "(?:a|ab){2}+",
        "(a|ab){2}+", "((?:a|ab)){2}+c", "(?:(a)|(ab)){2}+c", "(?:a|ab){2}+c", "(?:(a|ab)c?){2}+$",
        "(a+?){2}+$", "(a*?){2}+b", "(?:a|ab|abab){2}+", "(?:(?:a|ab)(?=b)){2}+",
    };

    static final String[] GRID_STEP_ITEMS = {
        "\\x{1F600}", "[\\x{1F600}]", "[^a\\x{1F600}]", "[\\x{1F600}-\\x{1F64F}]", "[^\\x{1F600}-\\x{1F64F}]",
        "\\x{1F600}x", "\uD83D\uDE00", "[\uD83D\uDE00]", "\\x{DE00}", "[\\x{DE00}]", "\\p{So}", "[\\p{So}]",
        "\uD83D\uDE00", "[\uD83D\uDE00]", "\\N{GRINNING FACE}", "[\\N{GRINNING FACE}]", "[a-\\x{1F600}]",
        "[\\x{100}-\\x{1F600}]", "(?i)\\x{1F600}", "(?iu)[\\x{1F600}]", "[\\x{D800}-\\x{DFFF}]",
        "[^\\x{D800}]",
    };

    static final String[] GRID_CANON_BASES = {
        "[^\\x{1F600}-\\x{1F64F}]", "[^a]", "[\\x{1F600}]", "[\uD83D\uDE00]", "[^\uD83D\uDE00]",
        "[^a\\x{1F600}]", "\\x{1F600}|[^a]", "[^a]|\\x{1F600}", "\\p{L}", "\\P{L}", ".", "[^a]{1,3}",
        "[^\\x{1F600}]{1,3}", "\uD83D\uDE00|[^a]",
    };

    static final String[] GRID_CANON_SUBJECTS = {
        "a\uD83D\uDE00b", "\uD83D\uDE00", "\uD83D", "\uDE00x", "x\uDE00", "\uD83D\uDE00\uD83D\uDE00", "\r\n",
        "i\uD83D\uDE00\r\n", "e\u0301", "\u00E9\u0301",
    };

    static final String[] GRID_CANON_FLAGS = {
        "(?iu)(?c)", "(?c)(?iu)", "(?i)(?c)", "(?ic)", "(?iuc)", "(?c)", "(?iu)",
    };

    static final String[] GRID_CANON_BODIES = {
        "\\p{Lower}", "\\p{Upper}", "\\p{IsLowercase}", "\\p{Ll}", "[a-z]", "[^A-Z]", "\\p{javaLowerCase}",
        "\\p{Lower}{2}+", "[\\p{Lower}]", "\\p{IsLatin}", "b", "[b]", "\\p{Alpha}",
    };

    static final String[] GRID_CANON_CASE_SUBJECTS = {
        "IB", "ib", "K\u212A\u017Fs", "\u00C9\u00E9",
    };

    static final String[] GRID_NFD_BASES = {
        "e", "a", "\u00E9", "\u00EA", "E", "x",
    };

    static final String[] GRID_NFD_MARKS = {
        "\u0301", "\u0302", "\u0323", "\u0327", "\u0308",
    };

    static final String[] GRID_NFD_CLASSES = {
        "[\u00E9]", "[\u00EA]", "[\u1EBF]", "[\u1EC7]", "[e]", "[^e]", "[^\u00E9]", "[\u0301]", "[\u1EA1]",
        "[\\p{L}]", "\\p{L}", "[a-z]", "[\u00E0-\u00FF]", "[^x]", "[\u0323]", "\\p{M}", "[e\u0301]",
        "[\u00E9\u00EA]", "[^\u0301]", "[\u1E17]", "[\u0229]", "[\u1E1D]",
    };


    // ---- mode followup ----

    static final String[][] FOLLOWUP = {
        {"fu-quote", "c", "\\Q0\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q01\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q0.\\E(?i)*", ""},
        {"fu-quote", "c", "\\Qa1\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q.1\\E(?i)*", ""},
        {"fu-quote", "c", "\\Qa.1\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q 1\\E(?i)*", ""},
        {"fu-quote", "c", "a\\Q1\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q1a1\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q9\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q\u00E91\\E(?i)*", ""},
        {"fu-quote", "c", "[\\Q0\\E-9](?i)*", ""},
        {"fu-quote", "c", "[\\Q01\\E](?i)*", ""},
        {"fu-quote", "c", "[a\\Q1\\E](?i)*", ""},
        {"fu-quote", "c", "\\Q0\\E\\Q1\\E(?i)*", ""},
        {"fu-quote", "c", "(?x)\\Q0\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q0141.\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q-]\\E(?i)*", ""},
        {"fu-quote", "c", "[\\Q-]\\E](?i)*", ""},
        {"fu-quote", "c", "\\Qab\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q1.2\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q.\\E1(?i)*", ""},
        {"fu-quote", "c", "\\Q1\\E\\Q2\\E(?i)*", ""},
        {"fu-quote", "c", "\\Q12\\E3(?i)*", ""},
        {"fu-quote", "c", "\\0\\Q12\\E", ""},
        {"fu-quote", "c", "\\x\\Q41\\E", ""},
        {"fu-quote", "c", "\\Q1\\E{2}(?i)*", ""},
        {"fu-quote", "f", "\\Q0141.\\E", "0141."},
        {"fu-quote", "f", "(a)\\1\\Q0\\E", "aa0"},
        {"fu-quote", "f", "(a)\\1\\Q0\\E", "aa"},
        {"fu-quote", "f", "\\Q1\\E{2}", "11"},
        {"fu-quote", "f", "[\\Q0\\E-9]+", "0189"},
        {"fu-quote", "f", "\\Q0\\E+", "000"},
        {"fu-quote", "f", "a\\Q1\\E+", "a11"},
        {"fu-class", "c", "[a&&&[b]]", ""},
        {"fu-class", "f", "[a&&&[b]]", "a&bc-]"},
        {"fu-class", "c", "[a&&&b]", ""},
        {"fu-class", "f", "[a&&&b]", "a&bc-]"},
        {"fu-class", "c", "[a&&&[b]c]", ""},
        {"fu-class", "f", "[a&&&[b]c]", "a&bc-]"},
        {"fu-class", "c", "[a&&&b[c]]", ""},
        {"fu-class", "f", "[a&&&b[c]]", "a&bc-]"},
        {"fu-class", "c", "[\u017F\\Q-]\\E&&&[^c]]", ""},
        {"fu-class", "f", "[\u017F\\Q-]\\E&&&[^c]]", "a&bc-]"},
        {"fu-class", "c", "[\\-\\]&&&[^c]]", ""},
        {"fu-class", "f", "[\\-\\]&&&[^c]]", "a&bc-]"},
        {"fu-class", "c", "[a&&&&[b]]", ""},
        {"fu-class", "f", "[a&&&&[b]]", "a&bc-]"},
        {"fu-class", "c", "[a&&[b]&]", ""},
        {"fu-class", "f", "[a&&[b]&]", "a&bc-]"},
        {"fu-class", "c", "[a&&&]", ""},
        {"fu-class", "f", "[a&&&]", "a&bc-]"},
        {"fu-class", "c", "[&&&[b]]", ""},
        {"fu-class", "f", "[&&&[b]]", "a&bc-]"},
        {"fu-class", "c", "[a&&&[b]&&c]", ""},
        {"fu-class", "f", "[a&&&[b]&&c]", "a&bc-]"},
        {"fu-class", "c", "[a&&&&]", ""},
        {"fu-class", "f", "[a&&&&]", "a&bc-]"},
        {"fu-class", "c", "[[a]&&&b]", ""},
        {"fu-class", "f", "[[a]&&&b]", "a&bc-]"},
        {"fu-class", "c", "[a&&&[^c]]", ""},
        {"fu-class", "f", "[a&&&[^c]]", "a&bc-]"},
        {"fu-class", "c", "[a&&&-]", ""},
        {"fu-class", "f", "[a&&&-]", "a&bc-]"},
        {"fu-class2", "c", "[abc&&&[^c]]", ""},
        {"fu-class2", "f", "[abc&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017F&&&[^c]]", ""},
        {"fu-class2", "f", "[\u017F&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fa&&&[^c]]", ""},
        {"fu-class2", "f", "[\u017Fa&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a\u017F&&&[^c]]", ""},
        {"fu-class2", "f", "[a\u017F&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u00E9a&&&[^c]]", ""},
        {"fu-class2", "f", "[\u00E9a&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u0100a&&&[^c]]", ""},
        {"fu-class2", "f", "[\u0100a&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u00FFa&&&[^c]]", ""},
        {"fu-class2", "f", "[\u00FFa&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a-ca&&&[^c]]", ""},
        {"fu-class2", "f", "[a-ca&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\\pLa&&&[^c]]", ""},
        {"fu-class2", "f", "[\\pLa&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\\da&&&[^c]]", ""},
        {"fu-class2", "f", "[\\da&&&[^c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fa&&]", ""},
        {"fu-class2", "f", "[\u017Fa&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017F&&]", ""},
        {"fu-class2", "f", "[\u017F&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a\u017F&&]", ""},
        {"fu-class2", "f", "[a\u017F&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fa&&b]", ""},
        {"fu-class2", "f", "[\u017Fa&&b]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fa&&[b]]", ""},
        {"fu-class2", "f", "[\u017Fa&&[b]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fab&&]", ""},
        {"fu-class2", "f", "[\u017Fab&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017F\u0100&&]", ""},
        {"fu-class2", "f", "[\u017F\u0100&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017F\u0100a&&]", ""},
        {"fu-class2", "f", "[\u017F\u0100a&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a-c\u017F&&]", ""},
        {"fu-class2", "f", "[a-c\u017F&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\u017Fa-c&&]", ""},
        {"fu-class2", "f", "[\u017Fa-c&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[\\x{17f}a&&]", ""},
        {"fu-class2", "f", "[\\x{17f}a&&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[b]&]", ""},
        {"fu-class2", "f", "[a&&[b]&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[b]c]", ""},
        {"fu-class2", "f", "[a&&[b]c]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[ab]c]", ""},
        {"fu-class2", "f", "[a&&[ab]c]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[b]c]", ""},
        {"fu-class2", "f", "[ab&&[b]c]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&b[b]]", ""},
        {"fu-class2", "f", "[a&&b[b]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[b]&&[c]]", ""},
        {"fu-class2", "f", "[a&&[b]&&[c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[a]&]", ""},
        {"fu-class2", "f", "[ab&&[a]&]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[a]c&&[c]]", ""},
        {"fu-class2", "f", "[ab&&[a]c&&[c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&c[b]]", ""},
        {"fu-class2", "f", "[a&&c[b]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ac&&c[b]]", ""},
        {"fu-class2", "f", "[ac&&c[b]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[a]b]", ""},
        {"fu-class2", "f", "[a&&[a]b]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[a]b]", ""},
        {"fu-class2", "f", "[ab&&[a]b]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[ab][c]]", ""},
        {"fu-class2", "f", "[ab&&[ab][c]]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[ab&&[a]bc]", ""},
        {"fu-class2", "f", "[ab&&[a]bc]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[b]-]", ""},
        {"fu-class2", "f", "[a&&[b]-]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a&&[^b]c]", ""},
        {"fu-class2", "f", "[a&&[^b]c]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-class2", "c", "[a-c&&[b]a]", ""},
        {"fu-class2", "f", "[a-c&&[b]a]", "abc\u017F\u00E9&-\u0100\u00FF]"},
        {"fu-look", "c", "(x)(?<=a*(?:a{1}|bc))c", ""},
        {"fu-look", "c", "(x)(?<=a*(?:bc|a{1}))c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a*?|b))c", ""},
        {"fu-look", "c", "(x)(?<=z(?:b|a*?))c", ""},
        {"fu-look", "c", "(x)(?<=a*(?:a{1}))c", ""},
        {"fu-look", "c", "(x)(?<=a*(a{1}))c", ""},
        {"fu-look", "c", "(x)(?<=z(a*?))c", ""},
        {"fu-look", "c", "(x)(?<=z(?>a*?))c", ""},
        {"fu-look", "c", "(x)(?<=z(?=a*?))c", ""},
        {"fu-look", "c", "(x)(?<=z(?<=a*?))c", ""},
        {"fu-look", "c", "(x)(?<=a*(?:a{1}|bc)?)c", ""},
        {"fu-look", "c", "(x)(?<=a*?(?:ab)??)c", ""},
        {"fu-look", "c", "(x)(?<=a*?(?:ab)?)c", ""},
        {"fu-look", "c", "(x)(?<=(?:a|bc)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:(?:a|b)a*?))c", ""},
        {"fu-look", "c", "(x)(?<=z(?:(?:a|b))a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?>(?:a|b))a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)(?:a*?))c", ""},
        {"fu-look", "c", "(x)(?<=z\\R{1})c", ""},
        {"fu-look", "c", "(x)(?<=\\R{2}a*?)c", ""},
        {"fu-look", "c", "(x)(?<=a{2147483647})c", ""},
        {"fu-look", "c", "(x)(?<=a{2147483646}a)c", ""},
        {"fu-look", "c", "(x)(?<=aa{2147483647})c", ""},
        {"fu-look", "c", "(x)(?<=a{1073741824}a{1073741824})c", ""},
        {"fu-look", "c", "(x)(?<=a{1073741823}a{1073741824})c", ""},
        {"fu-look", "c", "(x)(?<=(?:ab){1073741824})c", ""},
        {"fu-look", "c", "(x)(?<=(?:ab){1073741823})c", ""},
        {"fu-look", "c", "(x)(?<=a+a+)c", ""},
        {"fu-look", "c", "(x)(?<=a+a+a+)c", ""},
        {"fu-look", "c", "(x)(?<=a+a{1,}?)c", ""},
        {"fu-look", "c", "(x)(?<=a+a+?)c", ""},
        {"fu-look", "c", "(x)(?<=(?:a|bc)?+a*?)c", ""},
        {"fu-look", "c", "(x)(?<=(?=a|b)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?=(?:a|b))a*?)c", ""},
        {"fu-look", "c", "(x)(?<=(?:(?:a|b)?)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=(?:a?)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=\\Xa*?)c", ""},
        {"fu-look", "c", "(x)(?<=z\\X)c", ""},
        {"fu-look", "c", "(x)(?<=z\\X*?)c", ""},
        {"fu-look", "c", "(x)(?<=a(?:)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=(?<=a|bc)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=(?:a|b)(?:a|b)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)?+a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:(?:a|b)|c)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)a*?|c)c", ""},
        {"fu-look", "c", "(x)(?<=c|z(?:a|b)a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)ca*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)c{1}a*?)c", ""},
        {"fu-look", "c", "(x)(?<=z(?:a|b)ca{1})c", ""},
        {"fu-canon", "c", "(?c)(?<=a)x", ""},
        {"fu-canon", "c", "(?c)(?<=[a]{1,}+)x", ""},
        {"fu-canon", "c", "(?c)(?<=a[b]*?)x", ""},
        {"fu-canon", "c", "(?c)(?<=[a][b]*?)x", ""},
        {"fu-canon", "c", "(?c)(?<=\\P{L}{2})x", ""},
        {"fu-canon", "c", "(?<![c]{1,}+\\0141\\cJ{1,}?)x", ""},
        {"fu-canon", "c", "(?c)(?<![c]{1,}+\\0141\\cJ{1,}?)x", ""},
        {"fu-canon", "c", "(?c)(?<=(?s:\\cJ(?>\\P{L}(?ix){1,3}?)))x", ""},
        {"fu-canon", "c", "(?c)(?<=[a]{1,}+a)x", ""},
        {"fu-canon", "c", "(?c)(?<=a[b]{1})x", ""},
        {"fu-canon", "c", "(?c)(?<=[a])x", ""},
        {"fu-canon", "c", "(?c)(?<=[a]?)x", ""},
        {"fu-canon", "c", "(?c)(?<=[a]*)x", ""},
        {"fu-canon", "c", "(?c)(?<=a[b]*)x", ""},
        {"fu-canon", "c", "(?c)(?<=\\pL)x", ""},
        {"fu-canon", "c", "(?c)(?<=a\\pL*?)x", ""},
        {"fu-canon", "c", "(?c)(?<=[a]b)x", ""},
        {"fu-canon", "c", "(?c) {2}\\p{ASCII}(?<!(?s:\\cJ(?>\\P{L}(?ix){1,3}?)(?<![cs\\uD83D&&[^\u017F[^a]]]{1,}+\\0141\\cJ{1,}?))x", ""},
        {"fu-run", "f", "()*+", "ab"},
        {"fu-run", "f", "()++", "ab"},
        {"fu-run", "f", "(){0,3}+", "ab"},
        {"fu-run", "f", "()*", "ab"},
        {"fu-run", "m", "()??\\1", ""},
        {"fu-run", "f", "()??\\1", "ab"},
        {"fu-run", "f", "()*?\\1", "ab"},
        {"fu-run", "f", "(a?)??\\1", "ab"},
        {"fu-run", "f", "(a|)??\\1b", "b"},
        {"fu-run", "f", "(?i)()??\\1", "ab"},
        {"fu-run", "f", "()??\\1()??\\2", "ab"},
        {"fu-run", "f", "(a)?+", "ab"},
        {"fu-run", "f", "(a?)*+", "ab"},
        {"fu-run", "f", "(a?)++b", "ab"},
        {"fu-run", "f", "(?:(a)|b)*+", "ab"},
        {"fu-run", "f", "(?c)[^a]{1,3}(?<=[A-Z])", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]{1,3}(?<=[A-Z])", "A1\u212A"},
        {"fu-run", "f", "(?c)(?>[^b]{1,3}(?<=[A-Z]))", "A1\u212A"},
        {"fu-run", "f", "[^b]{1,3}(?<=[A-Z])", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]{1,3}", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]{1,3}(?<=1)", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]{1,3}?(?<=1)", "A1\u212A"},
        {"fu-run", "f", "(?c)(?>[^b]{1,3})", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]{2}", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b][^b]", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]+(?<=1)", "A1\u212A"},
        {"fu-run", "f", "(?c)[^b]*(?<=1)", "A1\u212A"},
        {"fu-run", "f", "(?c)\\w{1,3}(?<=1)", "A1\u212A"},
        {"fu-run", "f", "(?c)[^\uD83D\uDE00a]{1,3}(?<=[A-Z])", "A1\u212A\u00DF\u03A3"},
        {"fu-run", "f", "(?c)(?<g0>(?>[^\uD83D\uDE00a]{1,3}(?<=[A-Z])(?=\\x{1F600}*\u03A3+||){0}|(\u00C9??[c\u017F[^\\v\\p{L}A-Z]&&[^\u00E0-\u00FE]]?[^\\w-])( )))A1\u212A\u00DF\u03A3", "A1\u212A\u00DF\u03A3"},
    };

    void followup() {
        for (String[] row : FOLLOWUP) {
            add(row[0], row[1].charAt(0), row[2], row[3]);
        }
    }

    void fuzz(SplittableRandom random, int count) {
        Generator generator = new Generator(random);
        for (int number = 0; number < count; number++) {
            String pattern = generator.pattern();
            try {
                Pattern.compile(pattern);
            } catch (StackOverflowError overflow) {
                continue;
            } catch (Throwable thrown) {
                // One row for a pattern that does not compile.
                vectors.run("fuzz/" + number + "/c", input('c', pattern, ""), () -> outcome('c', pattern, ""));
                continue;
            }
            int subjects = 6;
            for (int index = 0; index < subjects; index++) {
                String subject = generator.subject();
                char[] ops = random.nextInt(6) == 0 ? new char[] {'m', 'f', 'l'} : new char[] {'m', 'f'};
                for (char op : ops) {
                    try {
                        outcome(op, pattern, subject);
                    } catch (StackOverflowError overflow) {
                        continue;
                    } catch (Throwable thrown) {
                        // recorded below
                    }
                    vectors.run("fuzz/" + number + "/" + index + op, input(op, pattern, subject),
                        () -> outcome(op, pattern, subject));
                }
            }
        }
    }


    // ---- Copy everything below into a new probe unchanged. ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
