// WP9 probe: java.text.Collator as froe's CollationKeyFilter uses it —
// RuleBasedCollator(rules) and Collator.getInstance(locale), their
// CollationKey bytes at every strength and decomposition, and the failures
// of the rule parser and its pre-normalisation.
// Spec: docs/clean-room/spec-java-collator.md.
//
// Public API only (process.md §2.1.5): Collator.getAvailableLocales,
// Collator.getInstance, RuleBasedCollator(String), getRules, clone,
// setStrength, setDecomposition, getCollationKey(..).toByteArray,
// getCollationElementIterator.
//
//   java CollatorProbe.java data              root rules, every distinct tailoring,
//                                             and which one each available locale uses
//   java CollatorProbe.java hand              hand-written rule strings x standard texts
//   java CollatorProbe.java faults            pre-normalisation overflow and step grids
//   java CollatorProbe.java display           "< a < 'X' < 'X'" for every BMP unit X
//   java CollatorProbe.java points            root collator, one key pair per code point
//   java CollatorProbe.java locales           every available locale x texts x settings
//   java CollatorProbe.java tailorings        per distinct tailoring: tailoring-sensitive texts
//   java CollatorProbe.java fuzz SEED COUNT   seeded random rules and texts
//
// A key row's result is twelve lower-case hex keys separated by spaces,
// decomposition NO, CANONICAL, FULL (outer) x strength PRIMARY, SECONDARY,
// TERTIARY, IDENTICAL (inner); `points` writes TERTIARY at NO and FULL only.
// The probe re-runs itself in a child JVM with -XX:-OmitStackTraceInFastThrow
// so that every out-of-bounds failure keeps its message.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.text.CollationElementIterator;
import java.text.Collator;
import java.text.RuleBasedCollator;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.SplittableRandom;
import java.util.TreeSet;

public class CollatorProbe {
    static final int[] DECOMPOSITIONS = {
        Collator.NO_DECOMPOSITION, Collator.CANONICAL_DECOMPOSITION, Collator.FULL_DECOMPOSITION
    };
    static final int[] STRENGTHS = {Collator.PRIMARY, Collator.SECONDARY, Collator.TERTIARY, Collator.IDENTICAL};

    /** Texts every hand and fuzz collator is asked for. */
    static final String[] TEXTS = {
        "", "a", "b", "c", "d", "e", "x", "z", "A", "B", "ab", "ba", "abc", "cab", "aa", "bb", "cd", "de",
        "é", "é", "ḗ", "Ǻ", "̈́", "́", "́a", "áb", "ǖ", "ü",
        "ü", "Å", "Å", "Ǣ", "æ", "@", "!", "'", "/", "&", "<", "=", " ", "\t", "\u0000",
        "เก", "แกข", "เกก", "ເກ", "เ", "เx",
        "𝐀", "𝐀a", "𭐀", "\ud800", "\udc00", "a\ud800b", "𑂚",
        "𑤸", "𑤸", "𝅗𝅥", "가", "가", "一",
        "Ａ", "ﬁ", "①", "q", "qx", "xq", "abcde", "acebdf", "éé", "Qᾂ",
        "\u3465", "\ud800e", "\ud800\ud800", "u", "ţ",
    };

    public static void main(String[] arguments) throws Exception {
        if (arguments.length == 0 || !arguments[0].equals("child")) {
            String java = ProcessHandle.current().info().command().orElse("java");
            List<String> command = new ArrayList<>(List.of(java, "-Xmx1g", "-XX:-OmitStackTraceInFastThrow",
                "-Dfile.encoding=UTF-8", "/probe/CollatorProbe.java", "child"));
            command.addAll(List.of(arguments));
            Process child = new ProcessBuilder(command).inheritIO().start();
            System.exit(child.waitFor());
        }
        String mode = arguments.length > 1 ? arguments[1] : "";
        try (Vectors vectors = new Vectors("CollatorProbe")) {
            switch (mode) {
                case "data" -> data(vectors);
                case "hand" -> hand(vectors);
                case "faults" -> faults(vectors);
                case "display" -> display(vectors, arguments.length > 2 && arguments[2].equals("all"));
                case "points" -> points(vectors, arguments.length > 2 && arguments[2].equals("all"));
                case "locales" -> locales(vectors);
                case "tailorings" -> tailorings(vectors);
                case "planes" -> planes(vectors, arguments.length > 2 && arguments[2].equals("all"));
                case "surrogates" -> surrogates(vectors);
                case "resets" -> resets(vectors, arguments.length > 2 ? Integer.parseInt(arguments[2]) : 1);
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[2]);
                    int count = Integer.parseInt(arguments[3]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "rule-mix/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException(
                    "usage: data | hand | faults | display [all] | points [all] | locales | tailorings"
                    + " | planes [all] | surrogates | resets [STRIDE] | fuzz SEED COUNT");
            }
        }
    }

    // ---- collators and keys ----

    static String hexKey(RuleBasedCollator collator, String text) {
        return Vectors.hex(collator.getCollationKey(text).toByteArray());
    }

    /** The twelve keys of `text`, decomposition outer, strength inner. */
    static String keys(RuleBasedCollator collator, String text) {
        StringBuilder out = new StringBuilder();
        for (int decomposition : DECOMPOSITIONS) {
            for (int strength : STRENGTHS) {
                RuleBasedCollator copy = (RuleBasedCollator) collator.clone();
                copy.setDecomposition(decomposition);
                copy.setStrength(strength);
                if (out.length() > 0) {
                    out.append(' ');
                }
                out.append(hexKey(copy, text));
            }
        }
        return out.toString();
    }

    /** Builds `rules` as case `id/build`, then one key row per text. */
    static void rulesCase(Vectors vectors, String id, String rules, String[] texts) {
        RuleBasedCollator[] built = new RuleBasedCollator[1];
        vectors.run(id + "/build", Vectors.escape(rules), () -> {
            built[0] = new RuleBasedCollator(rules);
            return "ok";
        });
        if (built[0] == null) {
            return;
        }
        for (int index = 0; index < texts.length; index++) {
            String text = texts[index];
            vectors.run(id + "/" + index, Vectors.escape(text), () -> keys(built[0], text));
        }
    }

    static String tag(Locale locale) {
        return locale.getLanguage() + "|" + locale.getScript() + "|" + locale.getCountry() + "|" + locale.getVariant();
    }

    static String root() {
        return ((RuleBasedCollator) Collator.getInstance(Locale.ROOT)).getRules();
    }

    // ---- modes ----

    /**
     * `root` holds the root rules; `tailoring/N` the text each distinct
     * tailoring appends to them; `locale/L|S|C|V` (input: toString) the
     * tailoring an available locale uses, -1 for none.
     */
    static void data(Vectors vectors) {
        String root = root();
        vectors.run("root", "", () -> root);
        Map<String, Integer> tailorings = new LinkedHashMap<>();
        List<Locale> locales = new ArrayList<>(List.of(Collator.getAvailableLocales()));
        locales.sort((left, right) -> left.toString().compareTo(right.toString()));
        for (Locale locale : locales) {
            String rules = ((RuleBasedCollator) Collator.getInstance(locale)).getRules();
            if (!rules.startsWith(root)) {
                throw new IllegalStateException("rules of " + locale + " do not extend the root rules");
            }
            String tail = rules.substring(root.length());
            if (!tail.isEmpty() && !tailorings.containsKey(tail)) {
                int number = tailorings.size();
                tailorings.put(tail, number);
                vectors.run("tailoring/" + number, "", () -> tail);
            }
            int number = tail.isEmpty() ? -1 : tailorings.get(tail);
            vectors.run("locale/" + tag(locale), Vectors.escape(locale.toString()), () -> Integer.toString(number));
        }
    }

    /** Rule strings written while exploring the collator. */
    static final String[] HAND_RULES = {
        "< a < b, B ; c",
        "< a ; b ; c , d , e < f",
        "= x ; y , z < a",
        ", x ; y = w < a , A",
        "; x < a",
        "< a < c < ch < d",
        "< a < ch < d",
        "< a < b < c & ab < x",
        "< a < b < c & a < x / b",
        "< a < b < c & b < x",
        "< a < b < c & b ; x",
        "< a < b < c < a",
        "@ < a ; b < c ; d",
        "< a < b < \u0e01 < \u0e40",
        "< a < b < \u0e01 < \u0e40 !",
        "< a < e < \u0301",
        "< a < \ud835\udc00 < b",
        "a < b",
        "<",
        "& x < y",
        "< a < a",
        "< a = a",
        "< a < 'b",
        "< a : b",
        "< a < b'",
        "< a < \ud835\udc00b",
        "< a < \ud835\udc00bc",
        "< a @ < b",
        "< a ! < b",
        "< a < b @",
        "< a < b !",
        "@",
        "!",
        "< a @ ; b",
        "< a @@ < b",
        "< a @!< b",
        "< a < b & a @ < c",
        "< a '@' < b",
        "< a\n@ < b",
        "< a @ b < c",
        "< a < b ;@ c",
        "< a < b @ & a < c",
        "; x ; y ; z < a",
        ", x , y , z < a",
        "; x , y ; z , w , v < a",
        "= x < a ; b ; c ; d ; e",
        "; x < a ; b ; c ; d ; e , f , g , h , i",
        "< a ; b ; c ; d < e ; f ; g , h ; x ; y , z",
        "; p ; q < a ; b ; c , d , e , f",
        ", p < a ; b ; c , d , e , f",
        "< a < b ; y < c & b < x",
        "< a < b ; y , Y < c & b ; x",
        "< a < b ; y , Y < c & b , x",
        "< a < b ; y , Y < c & b = x",
        "< a < b , B ; y , Y < c & B < x",
        "< a < b , B ; y , Y < c & B ; x",
        "< a < b , B ; y , Y < c & B , x",
        "< a < b , B ; y , Y < c & y < x",
        "< a < b , B ; y , Y < c & y , x",
        "< a < b < c & b < x < z",
        "< a < b < c & b < x & b < z",
        "< a < b < c & b ; x & b ; z",
        "< a < b < c & b , x & b ; z",
        "< a < b < c & b ; x & b , z",
        "< a < b < c & c < x",
        "< a < b < c & c ; x",
        "< a ; b < c & a < x",
        "< a , b < c & a ; x",
        "< a , b < c & a , x",
        "< a < b < c & a = x",
        "< a < b = B < c & b < x",
        "< a < b = B < c & B < x",
        "< t , T & TH , \u00de & TH , \u00fe",
        "< s , S & SS , \u00df",
        "< a < b < c & b < x < y & b < z",
        "< a < b < c & a < c",
        "< a < b < c & c < a",
        "< a < b < c & b < b",
        "< a < b < c & b ; b",
        "< a < b < c & b = b",
        "< a < b < c & b < a < b",
        "< a < b ; c & c < b",
        "< a < b & b < b",
        "< a = b < c",
        "< a = b = c < d",
        "= a = b < c",
        "< a , b = c , d < e",
        "< a < e",
        "< a < \u0301 < e",
        "< a < e < \u0304",
        "< a < e < \u0304 < \u0301",
        "< a < e ; \u0304 ; \u0301",
        "= \u0301 = \u0304 < a < e",
        "< e < e\u0301",
        "< e\u0301 < e",
        "< a < e < \u0301 < e\u0301",
        "< a < e < \u0301 < \u00e9",
        "< a < e < \u0301 & e\u0301 < x",
        "< u < \u0308 < \u0304 < \u00fc",
        "< u < \u0308 < \u0304 < u\u0308",
        "< A < \u030a < \u0301 < \u00c5",
        "< A < \u030a < \u0301",
        "< \u0308 < \u0301 < \u03b9",
        "< \u0915 < \u093c < \u0928",
        "< \u0f71 < \u0f72",
        "< \u05e9 < \u05c1 < \u05bc",
        "< = < \u0338",
        "< \ud804\udc99 < \ud804\udcba < \ud834\udd58 < \ud834\udd65 < \ud834\udd6e < \ud806\udd35 < \ud806\udd30 < \ud804\udf47 < \ud804\udf3e",
        "< \ud804\udc99 < \ud804\udcba",
        "< \ud806\udd35 < \ud806\udd30",
        "< x < \ud834\udd58 < \ud834\udd65",
        "< a < abc < d",
        "< a < b < c < abc",
        "< x < abc",
        "< x < ab < abc",
        "< x < ab < ab\u0301",
        "< b < c < ch",
        "< c < ch",
        "< h < ch",
        "< x < chx < y",
        "< a < aa",
        "< a < b < ba < ab",
        "< x < \u00e9a",
        "< x < a\u00e9",
        "< x < e\u0301\u0301",
        "< a < b & a < x / b",
        "< a < b & a < x / q",
        "< a < b & a < x / \ud835\udc00",
        "< a < b = z & a < x / z",
        "= z < a < b & a < x / z",
        "= z < a < b & a < x / zab",
        "< a < b < c < bc & a < x / bc",
        "< a < b < bc & a < x / bcb",
        "< a < b & a < x / \u00e9",
        "< e < \u0301 & e < x / \u00e9",
        "< a < b & a / b < x",
        "< a < b & a < x / b < y",
        "< a < b & a < x / b , y",
        "< a < b & a < x / b = y",
        "< a < ab < c & abc < x",
        "< a < b < c & ba < x",
        "< a < b < c & abc < x",
        "< a < b < c & a < x / b & x < y",
        "< a < b < c & x/b < y",
        "< a < b / c < d",
        "< a < bc / d < e",
        "/ a < b",
        "< a < b / ",
        "< a < b / < c",
        "< a < b /c/d < e",
        "< a < b & a < x / b / c",
        "< a@< b",
        "< a!< b",
        "< ax< b",
        "< a < b",
        "< a@@< b",
        "< a@!< b",
        "< a@x< b",
        "< a@ < b",
        "< a!@< b",
        "< a!!< b",
        "< a!x< b",
        "< a! < b",
        "< ax@< b",
        "< ax!< b",
        "< axx< b",
        "< ax < b",
        "< a @< b",
        "< a !< b",
        "< a x< b",
        "< a  < b",
        "< a@@@< b",
        "< a@@!< b",
        "< a@@x< b",
        "< a@@ < b",
        "< a@!@< b",
        "< a@!!< b",
        "< a@!x< b",
        "< a@! < b",
        "< a@x@< b",
        "< a@x!< b",
        "< a@xx< b",
        "< a@x < b",
        "< a@ @< b",
        "< a@ !< b",
        "< a@ x< b",
        "< a@  < b",
        "< a!@@< b",
        "< a!@!< b",
        "< a!@x< b",
        "< a!@ < b",
        "< a!!@< b",
        "< a!!!< b",
        "< a!!x< b",
        "< a!! < b",
        "< a!x@< b",
        "< a!x!< b",
        "< a!xx< b",
        "< a!x < b",
        "< a! @< b",
        "< a! !< b",
        "< a! x< b",
        "< a!  < b",
        "< ax@@< b",
        "< ax@!< b",
        "< ax@x< b",
        "< ax@ < b",
        "< ax!@< b",
        "< ax!!< b",
        "< ax!x< b",
        "< ax! < b",
        "< axx@< b",
        "< axx!< b",
        "< axxx< b",
        "< axx < b",
        "< ax @< b",
        "< ax !< b",
        "< ax x< b",
        "< ax  < b",
        "< a @@< b",
        "< a @x< b",
        "< a !@< b",
        "< a !!< b",
        "< a !x< b",
        "< a x@< b",
        "< a x!< b",
        "< a xx< b",
        "< a x < b",
        "< a  @< b",
        "< a  !< b",
        "< a  x< b",
        "< a   < b",
        "< a / x@ < b",
        "< a / @ < b",
        "& a @ < c",
        "< b & a@ < c",
        "< a <@ b",
        "< a < b ! & a < c",
        "< a / x! < b",
        "< a / ! < b",
        "& a ! < c",
        "< b & a! < c",
        "< a <! b",
        "< a < b @!",
        "< a < b @! & a < c",
        "< a / x@! < b",
        "< a / @! < b",
        "& a @! < c",
        "< b & a@! < c",
        "< a <@! b",
        "< a < b !@",
        "< a < b !@ & a < c",
        "< a / x!@ < b",
        "< a / !@ < b",
        "& a !@ < c",
        "< b & a!@ < c",
        "< a <!@ b",
        "< a < b @@",
        "< a < b @@ & a < c",
        "< a / x@@ < b",
        "< a / @@ < b",
        "& a @@ < c",
        "< b & a@@ < c",
        "< a <@@ b",
        "< a < b x@",
        "< a < b x@ & a < c",
        "< a / xx@ < b",
        "& a x@ < c",
        "< b & ax@ < c",
        "< a <x@ b",
        "< a < b @x",
        "< a < b @x & a < c",
        "< a / x@x < b",
        "< a / @x < b",
        "& a @x < c",
        "< b & a@x < c",
        "< a <@x b",
        "< a < bc",
        "< a < bcd",
        "< a < bcde",
        "< a < bc < b",
        "< a < bcd < d",
        "< a < bcd < c",
        "< a < bc < cd",
        "< a < bc / x",
        "< a ; bcd",
        "& a < bcd",
        "< x = bcd",
        "< a < bcd < bd",
        "< a < b < bcd",
        "< a < cd < bcd",
        "<!",
        "<@",
        "< a !",
        "< a @",
        "<a<!<b",
        "< a < b!",
        "< a < !!",
        "< a < @@",
        "< a < b ! @",
        "< a < b @ !",
        "< a < b/c!",
        "< a < b/c@",
        "< a < '!'",
        "< a < '@'",
        "< a < b'!'",
        "< a < b'@'",
        "&a<!",
        "&a<b!",
        "< a < b !! < c",
        "< \u0e01 < \u0e40 < a < b !",
        "< \u0e01 < \u0e40 < a < b !!",
        "< \u0e01 < \u0e40 < a < b @",
        "< a ; b , c < d @",
        "< a ; b , c < d @@",
        "< a < \u0e01 < \u0e02 < \u0e40 < \u0e41 < \u0ec0 < \u0e81 < \u0e01\u0e02 < \u0e40\u0e01 !",
        "< a < \u0e01 < \u0e02 < \u0e40 < \u0e41 < \u0e01\u0e02 < \u0e40\u0e01",
        "< a < \u0e01 < \u0e02 < \u0e81 < \u0e01\u0e02 < \u0e40\u0e01 < c / de < \u0e03 / \u0e01 < \u0e40 < \u0e41 < \u0e42 < \u0e43 < \u0e44 < \u0ec0 < \u0ec1 < \u0ec2 < \u0ec3 < \u0ec4 !",
        "< a < \u0e01 < \u0e40 / a < \u0e41\u0e01 < \u0e42 < \u0e42\u0e01 < \u0e43 = \u0e44 ; \u0e01\u0e01 !",
        "< a / b < b / c < c < de < d < x / abcde",
        "< x / abcde < a / b < b / c < c < de < d",
        "< a / q < b / q < c / q < x / abc",
        "< c / q < b / q < a / q < x / abc",
        "< a / q < b / q < c / q & a < x / abc",
        "< a / q < b / q < c / q < a / z < x / abc",
        "< ab < cd < ef < x / acebdf",
        "< ef < cd < ab < x / acebdf",
        "< a < ab < c < cd < x / acdb",
        "< a / x < b / y < c / z < y / abc < x / abc < z / abc",
        "< a / b < b / a < aa < bb < y / ab",
        "< a < b < ab / x < ba / y < x / ab < y / ba",
        "< a / bc < a / cd < x / a",
        "< a / bc < b < a < x / a",
    };

    /** Rule strings beyond the exploration list: aliasing, counters, growth. */
    static final String[] EXTRA_RULES = {
        "< a < 𝐀 < b",
        "< a < 𭐀 < b",
        "< a < 퐀 < b",
        "< a < 𝐀b < c",
        "< a < 𑂚 < b",
        "< a < 𑤸 < b",
        "< a < 𑤵 < 𑤰 < b",
        "< a < 𑂙 < 𑂺 < b",
        "< a < e < ́ < ̄",
        "< a ; b ; c ; d , e , f = g < h",
        "= a ; b , c ; d , e , f < g ; h , i",
        ", a , b ; c < d",
        "; a ; b ; c , d < e , f ; g",
        "< a < b @ < c ; d , e",
        "< a ; ́ ; ̀ < e ; f @",
        "< a / b < b / c < c < de < d < x / abcde",
        "< a < b & a , x / q & a , y < c",
        "< a < b & ab , x & ab , y < c",
        "< a < b / q , x < c",
        "< a < b & a , x / q < c",
        "< a < b & a < x / q < c",
        "< a < b < c & b ; x / y & b ; z < d",
        // Empty and blank rules.
        "",
        " ",
        // Resets and extensions: the reset is looked up by its characters
        // after an earlier entry with the new entry's characters left.
        "< a & a/b < a",
        "< a & a < a/b",
        "< a < b/x & b < b",
        "< a < b/x & b < b/x",
        "< a & a/b < a/b",
        "< a < b & a / b < x",
        "< a < b & b < b",
        "& a < a",
        "< a & ab < ab",
        "< a & ab = ab",
        // An entry after a reset to an expansion's own entry (Romanian).
        "< t , T & TH , þ & TH , Þ < u & Þ < ţ , Ţ < v",
        // Unpaired surrogates in entries and extensions.
        "< a < \ud800e < b",
        "< a < \ud800\ud800 < b",
        "< a < b\ud800 < c",
        "< a < \ud800 < b",
        "< a < b / \ud800c < c",
        "< a < b / c\ud800d < d",
        "< a < b / \udc00 < c",
        "< a < \ud800\u0e01 < e",
        // A reset anchors at the last entry in the list that begins it.
        "< ab = a & abz < q",
        "< abc < ab < a & abcz < q",
        "< a < ab < abc & abcz < q",
        "< ab < a & ab < q",
        "< ab < a & abz < q & ab < r",
        // After an entry that took a reset's rest, the list's last entry
        // stands for the entry before.
        "< a & ab ; c = c/q",
        "< a & ab ; c = c/b",
        "< a < b < z & ab ; c = c",
        "< a < b < z & ab ; c ; d",
        "< e < c & e a , d = c",
        "< e < c < a & e a , d = c",
        "; x ; y = a & xq = a < z",
        "; x ; y < w & y < v & xq = a < b",
        "; x ; y & xq = a < y/q",
        "; x ; y & xq = a < b & y < c",
        // A reset replaced by another reset is still the entry before.
        "< a < b & c & b < b",
        "< a < b & c & b = b",
        "< a < b & c & b < d",
        "< a < b & a & b < b",
        // Extension values are taken when their entry is built; a composed
        // character shares its decomposition's entry.
        "< c < a < b / c & a < c",
        ";\u2460\u00e9b'-'<a':'<\u0300=\u0e81/\u1f82<\u00c5=\u0e41< \udc00/e=\u0300!",
        "< \u1f82 ; \ud834\udd60 / \ud834\udd60\u0e02 < \u0316",
    };

    static String repeat(String unit, int count) {
        return unit.repeat(Math.max(0, count));
    }

    static void hand(Vectors vectors) {
        for (int index = 0; index < HAND_RULES.length; index++) {
            rulesCase(vectors, "h" + index, HAND_RULES[index], TEXTS);
        }
        for (int index = 0; index < EXTRA_RULES.length; index++) {
            rulesCase(vectors, "x" + index, EXTRA_RULES[index], TEXTS);
        }
        // Counters past 255 carry into the next field.
        StringBuilder secondaries = new StringBuilder("< a");
        StringBuilder tertiaries = new StringBuilder("< a");
        String[] counted = new String[300];
        for (int index = 0; index < 300; index++) {
            String unit = String.valueOf((char) (0x4e00 + index));
            secondaries.append(" ; ").append(unit);
            tertiaries.append(" , ").append(unit);
            counted[index] = unit;
        }
        secondaries.append(" < b");
        tertiaries.append(" < b");
        rulesCase(vectors, "s300", secondaries.toString(), counted);
        rulesCase(vectors, "t300", tertiaries.toString(), counted);
        rulesCase(vectors, "i300", "= x" + tertiaries.substring(3).replace(" < b", " < b"), counted);
    }

    /** Builds only: the pre-normalisation output buffer and the stale step. */
    static void faults(Vectors vectors) {
        String[] grown = {"ᾂ", "≠", "é", "𝅘𝅥𝅮", "Ð", "가", "𝐀", "́"};
        int number = 0;
        for (String unit : grown) {
            for (int many = 0; many <= 60; many += 3) {
                for (int tail = 0; tail <= 24; tail++) {
                    String rules = "< a < " + repeat("ᾂ", many) + repeat("b", tail) + unit + repeat("b", tail / 3);
                    String id = "g" + number++;
                    vectors.run(id, Vectors.escape(rules), () -> {
                        new RuleBasedCollator(rules);
                        return "ok";
                    });
                }
            }
        }
        String[] lead = {"", "< a", "&", "< a < "};
        String[] middle = {"𝐀", "𑂚", "𝅘𝅥𝅮", "é", "\ud800", "\udc00", "ᾂ"};
        String[] end = {"", "a", "ab", "a'", "'", "a<b", "<", "é", "aaé", "𝐀", "a𝐀"};
        number = 0;
        for (String first : lead) {
            for (String second : middle) {
                for (String third : end) {
                    for (String fourth : end) {
                        String rules = first + second + third + second + fourth;
                        String id = "s" + number++;
                        vectors.run(id, Vectors.escape(rules), () -> {
                            new RuleBasedCollator(rules);
                            return "ok";
                        });
                    }
                }
            }
        }
    }

    /** The quoting of every BMP unit in a parse error message. */
    static void display(Vectors vectors, boolean all) {
        for (int unit = 0; unit < 0x10000; unit++) {
            if (!all && !sampled(unit)) {
                continue;
            }
            String text = String.valueOf((char) unit);
            String rules = "< a < '" + text + "' < '" + text + "'";
            vectors.run(String.format("q%04x", unit), Vectors.escape(rules), () -> {
                new RuleBasedCollator(rules);
                return "ok";
            });
        }
        for (int unit = 0; unit < 0x3100; unit++) {
            if (!all && !sampled(unit)) {
                continue;
            }
            String rules = "< a < " + (char) unit;
            vectors.run(String.format("u%04x", unit), Vectors.escape(rules), () -> {
                new RuleBasedCollator(rules);
                return "ok";
            });
        }
    }

    /** The root collator's TERTIARY key at NO and at FULL decomposition. */
    /**
     * The committed subset of a per-unit sweep: everything below U+0800,
     * every fourth unit, and the space characters and surrogate edges.
     */
    static boolean sampled(int unit) {
        return unit < 0x800 || unit % 4 == 0 || Character.isSpaceChar(unit) || Character.isWhitespace(unit)
            || unit == 0xdbff || unit == 0xdc00 || unit == 0xdfff || unit >= 0xfff0;
    }

    static void points(Vectors vectors, boolean all) {
        RuleBasedCollator no = (RuleBasedCollator) Collator.getInstance(Locale.ROOT);
        no.setStrength(Collator.TERTIARY);
        no.setDecomposition(Collator.NO_DECOMPOSITION);
        RuleBasedCollator full = (RuleBasedCollator) no.clone();
        full.setDecomposition(Collator.FULL_DECOMPOSITION);
        List<Integer> points = new ArrayList<>();
        for (int point = 0; point < 0x10000; point++) {
            if (all || sampled(point)) {
                points.add(point);
            }
        }
        for (int point = 0x10000; point <= 0x10ffff; point += all ? 0x1f : 0x101) {
            points.add(point);
        }
        for (int point = 0x10000; point <= 0x10ffff; point++) {
            String text = new String(Character.toChars(point));
            if (!text.equals(java.text.Normalizer.normalize(text, java.text.Normalizer.Form.NFKD))) {
                points.add(point);
            }
        }
        TreeSet<Integer> sorted = new TreeSet<>(points);
        for (int point : sorted) {
            String text = new String(Character.toChars(point));
            vectors.run(Integer.toHexString(point), Vectors.escape(text),
                () -> hexKey(no, text) + " " + hexKey(full, text));
        }
    }

    /** The texts asked of every available locale. */
    static final String[] LOCALE_TEXTS = {
        "", "a", "A", "z", "ä", "Ä", "ae", "æ", "ö", "ö", "ü", "ss", "ß",
        "ch", "Ch", "CH", "ll", "ñ", "ñ", "č", "š", "ž", "ł", "å", "aa",
        "ø", "é", "ê", "côte", "coté", "ı", "İ", "i", "I", "ğ",
        "а", "ё", "ґ", "α", "ά", "א", "ا", "क", "ก", "เก",
        "ກ", "あ", "ア", "一", "丁", "가", "가", "đ", "ơ",
        "ạ", "þ", "ð", "œ", "x", "Zz", "abc ABC", "𝐀", "Å", "ﬁ",
    };

    static void locales(Vectors vectors) {
        List<Locale> locales = new ArrayList<>(List.of(Collator.getAvailableLocales()));
        locales.sort((left, right) -> left.toString().compareTo(right.toString()));
        for (Locale locale : locales) {
            String id = "l/" + tag(locale);
            RuleBasedCollator collator = (RuleBasedCollator) Collator.getInstance(locale);
            vectors.run(id + "/defaults", Vectors.escape(locale.toString()),
                () -> collator.getStrength() + " " + collator.getDecomposition());
            for (int index = 0; index < LOCALE_TEXTS.length; index++) {
                String text = LOCALE_TEXTS[index];
                vectors.run(id + "/" + index, Vectors.escape(text), () -> keys(collator, text));
            }
        }
    }

    /**
     * Per distinct tailoring (the first available locale that uses it):
     * every code point its tailoring names, alone, cased, with a following
     * mark, before and after each neighbour, and pairs of them.
     */
    static void tailorings(Vectors vectors) {
        String root = root();
        List<Locale> locales = new ArrayList<>(List.of(Collator.getAvailableLocales()));
        locales.sort((left, right) -> left.toString().compareTo(right.toString()));
        Map<String, Locale> first = new LinkedHashMap<>();
        for (Locale locale : locales) {
            String tail = ((RuleBasedCollator) Collator.getInstance(locale)).getRules().substring(root.length());
            if (!tail.isEmpty()) {
                first.putIfAbsent(tail, locale);
            }
        }
        for (Map.Entry<String, Locale> entry : first.entrySet()) {
            Locale locale = entry.getValue();
            RuleBasedCollator collator = (RuleBasedCollator) Collator.getInstance(locale);
            TreeSet<Integer> named = new TreeSet<>();
            entry.getKey().codePoints().filter(point -> point > 0x40 && !Character.isWhitespace(point))
                .forEach(named::add);
            List<Integer> points = new ArrayList<>(named);
            List<String> texts = new ArrayList<>();
            for (int index = 0; index < points.size(); index++) {
                String one = new String(Character.toChars(points.get(index)));
                texts.add(one);
                texts.add(one + "́");
                texts.add("a" + one + "z");
                if (index + 1 < points.size()) {
                    texts.add(one + new String(Character.toChars(points.get(index + 1))));
                }
            }
            int limit = Math.min(texts.size(), 600);
            String id = "t/" + tag(locale);
            for (int index = 0; index < limit; index++) {
                String text = texts.get(index * texts.size() / limit);
                vectors.run(id + "/" + index, Vectors.escape(text), () -> keys(collator, text));
            }
        }
    }

    // ---- fuzz ----

    static final String[] RULE_PIECES = {
        "<", "<", "<", ";", ",", "=", "&", "&", " ", "/", "'", "@", "!", "a", "b", "c", "d", "e", "x", "q", "A",
        "é", "é", "́", "̀", "̖", "ᾂ", "≠", "Ǻ", "̈́", "ཱི",
        "𝐀", "𝅘𝅥𝅮", "𝅗𝅥", "𑂚", "𑤸", "\ud800", "\udc00",
        "เ", "แ", "ก", "ข", "ເ", "ກ", "가", "Å", "Å", "#", "-", ":",
        "\t", " ", " ", "ab", "ss", "ß", "æ", "AE",
    };

    static final String[] TEXT_PIECES = {
        "a", "b", "c", "d", "e", "x", "q", "A", "é", "e", "́", "̀", "̖", "ᾂ", "Ǻ",
        "̈́", "𝐀", "𭐀", "𝅘𝅥𝅮", "𑂚", "𑤸", "\ud800",
        "\udc00", "เ", "แ", "ก", "ข", "ເ", "ກ", "가", "Å", "Å",
        "@", "!", "'", " ", "ß", "æ", "ﬁ", "①",
    };

    static String pick(SplittableRandom random, String[] pieces, int count) {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < count; index++) {
            out.append(pieces[random.nextInt(pieces.length)]);
        }
        return out.toString();
    }

    /**
     * A seeded rule string: mostly well-formed relations over a small
     * alphabet, sometimes raw noise, sometimes a long decomposable run.
     */
    static String randomRules(SplittableRandom random) {
        int shape = random.nextInt(10);
        if (shape == 0) {
            return pick(random, RULE_PIECES, 1 + random.nextInt(14));
        }
        if (shape == 1) {
            String unit = TEXT_PIECES[random.nextInt(TEXT_PIECES.length)];
            return "< a < " + repeat("ᾂ", random.nextInt(50)) + repeat("b", random.nextInt(20)) + unit
                + repeat("b", random.nextInt(4));
        }
        StringBuilder out = new StringBuilder();
        int relations = 1 + random.nextInt(8);
        String[] operators = {"<", "<", ";", ",", "=", "&"};
        for (int index = 0; index < relations; index++) {
            out.append(index == 0 && random.nextInt(3) == 0 ? "&" : operators[random.nextInt(operators.length)]);
            if (random.nextInt(4) == 0) {
                out.append(' ');
            }
            out.append(pick(random, TEXT_PIECES, 1 + random.nextInt(random.nextInt(4) == 0 ? 3 : 1)));
            int extra = random.nextInt(12);
            if (extra == 0) {
                out.append('/').append(pick(random, TEXT_PIECES, 1 + random.nextInt(2)));
            } else if (extra == 1) {
                out.append(random.nextBoolean() ? "@" : "!");
            } else if (extra == 2) {
                out.append('\'').append(pick(random, RULE_PIECES, 1)).append('\'');
            }
        }
        return out.toString();
    }

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        String[] texts = new String[3];
        for (int index = 0; index < count; index++) {
            String rules = randomRules(random);
            for (int text = 0; text < texts.length; text++) {
                texts[text] = pick(random, TEXT_PIECES, random.nextInt(6));
            }
            rulesCase(vectors, "f" + index, rules, texts);
        }
    }

    // ---- grids: planes, lone surrogates, expanding resets ----

    static String cp(int point) {
        return new String(Character.toChars(point));
    }

    /**
     * Supplementary characters from every plane in entries, contractions,
     * resets and extensions; texts add the same low bits in other planes.
     * Without `all`, three code points per plane; with it, nine.
     */
    static void planes(Vectors vectors, boolean all) {
        int[] lows = all
            ? new int[] {0x0000, 0x0001, 0x1234, 0x7fff, 0x8000, 0xd800, 0xdc00, 0xfffd, 0xffff}
            : new int[] {0x0000, 0x1234, 0xffff};
        String[] templates = {
            "< a < X < b", "< a < Xb < c", "< a < bX < c", "< a < XX < c", "< a < X & X < c",
            "< a < b < X & Xb < c", "< a < b / X < c", "< a < X , Y < b", "< a < Y < X < b",
            "< a < X ; Xa < b", "& a < X / Y", "< a < b & bX < c", "< a < X / Xb < c",
        };
        int index = 0;
        for (int plane = 1; plane <= 16; plane++) {
            for (int low : lows) {
                int point = (plane << 16) | low;
                int other = point + 0x40000 <= 0x10ffff ? point + 0x40000 : point - 0x40000;
                String x = cp(point);
                String y = cp(other);
                List<String> texts = new ArrayList<>();
                texts.add(x);
                for (int step = -12; step <= 12; step += 4) {
                    int alias = point + (step << 16);
                    if (step != 0 && alias >= 0x10000 && alias <= 0x10ffff) {
                        texts.add(cp(alias));
                    }
                }
                if (low < 0xd800 || low > 0xdfff) {
                    texts.add(cp(low));
                }
                for (String text : new String[] {x + "b", "b" + x, x + x, x + y, "a" + x + "b", x + "́", x + "a",
                        y + "b", "b" + y}) {
                    texts.add(text);
                }
                String[] array = texts.toArray(new String[0]);
                for (String template : templates) {
                    rulesCase(vectors, "p" + index++, template.replace("X", x).replace("Y", y), array);
                }
            }
        }
    }

    /** Lone high and low surrogates as entries, in contractions, resets, extensions and texts. */
    static void surrogates(Vectors vectors) {
        String[] highs = {"\ud800", "\udbff"};
        String[] lows = {"\udc00", "\udfff"};
        String pair = "𝐀";
        String[] templates = {
            "< a < H < b", "< a < L < b", "< a < Hb < c", "< a < bH < c", "< a < Lb < c", "< a < bL < c",
            "< a < HH < c", "< a < LL < c", "< a < LH < c", "< a < HP < c", "< a < PH < c", "< a < LP < c",
            "< a < PL < c", "< a < H < L < b", "< a < L < H < b", "< a < P < H < L", "< a < H & H < c",
            "< a < H & Hb < c", "< a < L & Lb < c", "< a < b & bH < c", "< a < b & bL < c", "< a < b / H < c",
            "< a < b / L < c", "< a < b / LH < c", "< a < b / HL < c", "< a < b / bH < c", "& a < H",
            "& a < L / H", "< a < H , L ; P", "< a < bHL < c", "< a < HL < c",
        };
        String[] units = {"H", "L", "P", "a", "b"};
        List<String> shapes = new ArrayList<>();
        for (String first : units) {
            shapes.add(first);
            for (String second : units) {
                shapes.add(first + second);
            }
        }
        for (String extra : new String[] {"HLH", "LHL", "HHL", "LLH", "PHL", "HLP", "HPL", "aHb", "bLa", "HbL"}) {
            shapes.add(extra);
        }
        int index = 0;
        for (String high : highs) {
            for (String low : lows) {
                List<String> texts = new ArrayList<>();
                for (String shape : shapes) {
                    texts.add(shape.replace("H", high).replace("L", low).replace("P", pair));
                }
                String[] array = texts.toArray(new String[0]);
                for (String template : templates) {
                    String rules = template.replace("H", high).replace("L", low).replace("P", pair);
                    rulesCase(vectors, "s" + index++, rules, array);
                }
            }
        }
    }

    /**
     * Expanding resets: base list × reset text (length 1–4) × the
     * relation of the entry after it × what follows. `stride` keeps every
     * stride-th rule set (1 for all).
     */
    static void resets(Vectors vectors, int stride) {
        String[] bases = {
            "< a < b < c", "< ab < a < b", "< a , ab ; abc < b", "< x < a = b < y", "< b < a ; q",
            "< a & a < b < c", "< c < b < a",
        };
        String[] relations = {"<", ";", ",", "="};
        String[] follows = {
            "", " < z", " = z", " ; z", " < a", " = b", " < z / q", " & a < w", " & c < w", " < z < y",
            " = z & a < w", " < q", " & c & e < w", " & q & e = e",
        };
        List<String> resets = new ArrayList<>();
        String alphabet = "abq";
        for (int length = 1; length <= 4; length++) {
            int total = (int) Math.pow(alphabet.length(), length);
            for (int code = 0; code < total; code++) {
                StringBuilder reset = new StringBuilder();
                for (int place = 0, rest = code; place < length; place++, rest /= alphabet.length()) {
                    reset.append(alphabet.charAt(rest % alphabet.length()));
                }
                resets.add(reset.toString());
            }
        }
        String[] texts = {"a", "b", "c", "q", "w", "x", "y", "z", "ab", "aq", "bq", "qa"};
        int index = 0;
        for (String base : bases) {
            for (String reset : resets) {
                for (String relation : relations) {
                    for (String follow : follows) {
                        int id = index++;
                        if (id % stride != 0) {
                            continue;
                        }
                        String rules = base + " & " + reset + " " + relation + " e" + follow;
                        String[] keyed = new String[texts.length + 2];
                        System.arraycopy(texts, 0, keyed, 0, texts.length);
                        keyed[texts.length] = "e";
                        keyed[texts.length + 1] = reset;
                        rulesCase(vectors, "r" + id, rules, keyed);
                    }
                }
            }
        }
    }

    // ---- The harness writer, copied unchanged from HarnessExampleProbe. ----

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
