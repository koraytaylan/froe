// String.equalsIgnoreCase as the image's JVM answers it (Temurin 21.0.10).
// froe's shared port is crate::java::equals_ignore_case; its callers are
// CND keywords (writer/content_edit/system/cnd.rs), custom-analyzer
// arguments, XPath-to-SQL-2 rendering and excerpt column names. The
// clean-room spec is docs/clean-room/spec-java-string-character.md §3.
// Public API only. Written clean-room; no JDK source consulted.
//
//   java EqualsIgnoreCaseProbe.java hand
//       hand-picked pairs: surrogates (paired, unpaired, misaligned),
//       mixed lengths, dotted and dotless i, long s, Kelvin sign, sharp s,
//       final sigma, micro sign, Georgian, Cherokee, Deseret, Adlam.
//   java EqualsIgnoreCaseProbe.java classes
//       every ordered pair of distinct code points in one class of the
//       relation c ~ Character.toUpperCase(c) ~ Character.toLowerCase(c)
//       ~ Character.toTitleCase(c), over all of 0..10FFFF: every BMP unit
//       and every supplementary code point with a case mapping meets its
//       upper and lower case forms and everything they fold with.
//   java EqualsIgnoreCaseProbe.java fuzz SEED COUNT
//       random pairs over an alphabet rich in case variants and surrogate
//       halves, the right side a mutation of the left (sometimes another
//       length).
//
// The input column is ESCAPED_LEFT|ESCAPED_RIGHT (no input contains '|');
// the result is true or false.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.TreeMap;

public class EqualsIgnoreCaseProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("EqualsIgnoreCaseProbe")) {
            switch (arguments[0]) {
                case "hand" -> hand(vectors);
                case "classes" -> classes(vectors);
                case "fuzz" -> fuzz(vectors, Long.parseLong(arguments[1]), Integer.parseInt(arguments[2]));
                default -> throw new IllegalArgumentException(arguments[0]);
            }
        }
    }

    static void pair(Vectors vectors, String id, String left, String right) {
        if (left.indexOf('|') >= 0 || right.indexOf('|') >= 0) {
            throw new IllegalArgumentException("'|' in an input");
        }
        vectors.run(id, Vectors.escape(left) + "|" + Vectors.escape(right),
            () -> Boolean.toString(left.equalsIgnoreCase(right)));
    }

    static void hand(Vectors vectors) {
        String[][] pairs = {
            {"", ""}, {"a", ""}, {"", "a"}, {"abc", "ABC"}, {"abc", "ABD"}, {"abc", "ABCD"},
            {"ſ", "s"}, {"ſ", "S"}, {"ſ", "ſ"},
            {"K", "k"}, {"K", "K"}, {"Å", "å"}, {"Å", "Å"},
            {"İ", "i"}, {"İ", "I"}, {"İ", "ı"}, {"ı", "i"}, {"ı", "I"},
            {"İ", "i̇"}, {"ß", "ss"}, {"ß", "SS"}, {"ß", "ẞ"},
            {"Σ", "ς"}, {"Σ", "σ"}, {"ς", "σ"}, {"µ", "μ"},
            {"µ", "Μ"}, {"ͅ", "ι"}, {"ͅ", "ι"}, {"ι", "Ι"},
            {"Ǆ", "ǅ"}, {"ǅ", "ǆ"}, {"Ǆ", "ǆ"},
            {"ẛ", "ṡ"}, {"ẛ", "s"},
            {"ა", "Ა"}, {"Ⴀ", "ⴀ"}, {"ა", "Ⴀ"},
            {"Ꭰ", "ꭰ"}, {"Ᏸ", "ᏸ"}, {"Ꭰ", "Ꭰ"},
            {"𐐀", "𐐨"}, {"𐐨", "𐐀"},
            {"𐐀", "𐐀"}, {"𐐀", "𐐁"},
            {"a𐐀", "A𐐨"}, {"𐐀a", "𐐨A"},
            {"𞤀", "𞤢"}, {"𐲀", "𐳀"},
            {"\uD801", "\uD801"}, {"\uD801", "\uD802"}, {"\uDC00", "\uDC00"}, {"\uDC00", "\uDC28"},
            {"\uD801a", "\uD801A"}, {"a\uDC00", "A\uDC00"}, {"a\uDC00", "a\uDC28"},
            {"𐐀", "\uD801a"}, {"\uD801a", "𐐀"},
            {"𐐀", "𐠨"}, {"𐐀", "\uDC00\uD801"},
            {"𐐀\uDC00", "𐐨\uDC28"}, {"𐐀\uDC00", "𐐨\uDC00"},
            {"\uD801𐐀", "\uD801𐐨"}, {"𐐀\uD801", "𐐨\uD801"},
            {"x𐐀", "𐐨x"}, {"𐐀x", "x𐐨"},
            {"𐐀", "\uDC28"}, {"\uDC00", "𐐨"},
            {"𐐀", "\uD801"}, {"\uD801", "𐐨"},
            {"𐐀", "A"}, {"AB", "𐐨"},
        };
        for (int index = 0; index < pairs.length; index++) {
            pair(vectors, "hand/" + index, pairs[index][0], pairs[index][1]);
        }
    }

    static int[] parent = new int[0x110000];

    static int find(int point) {
        while (parent[point] != point) {
            parent[point] = parent[parent[point]];
            point = parent[point];
        }
        return point;
    }

    static void union(int left, int right) {
        int a = find(left);
        int b = find(right);
        if (a != b) {
            parent[Math.max(a, b)] = Math.min(a, b);
        }
    }

    static void classes(Vectors vectors) {
        for (int point = 0; point < parent.length; point++) {
            parent[point] = point;
        }
        for (int point = 0; point < parent.length; point++) {
            union(point, Character.toUpperCase(point));
            union(point, Character.toLowerCase(point));
            union(point, Character.toTitleCase(point));
        }
        TreeMap<Integer, List<Integer>> groups = new TreeMap<>();
        for (int point = 0; point < parent.length; point++) {
            groups.computeIfAbsent(find(point), key -> new ArrayList<>()).add(point);
        }
        groups.values().removeIf(group -> group.size() < 2);
        vectors.metadata("classes", Integer.toString(groups.size()));
        for (List<Integer> group : groups.values()) {
            for (int left : group) {
                for (int right : group) {
                    if (left != right) {
                        pair(vectors, String.format("class/%04X/%04X", left, right),
                            new String(Character.toChars(left)), new String(Character.toChars(right)));
                    }
                }
            }
        }
    }

    static final char[] ALPHABET = (
        "aAsSkKiIxXſKİıßẞΣςσµΜμ"
            + "ͅιΙιǄǅǆაᲐႠⴀᎠꭰ"
            + "𐐀\uDC28\uDC01𞤀\uDD22𐲀\uDCC0\uD802").toCharArray();

    static void fuzz(Vectors vectors, long seed, int count) {
        vectors.metadata("seed", Long.toString(seed));
        SplittableRandom random = new SplittableRandom(seed);
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(7);
            StringBuilder left = new StringBuilder();
            for (int at = 0; at < length; at++) {
                left.append(ALPHABET[random.nextInt(ALPHABET.length)]);
            }
            StringBuilder right = new StringBuilder();
            for (int at = 0; at < length; at++) {
                int choice = random.nextInt(10);
                if (choice < 5) {
                    right.append(left.charAt(at));
                } else if (choice < 8) {
                    char unit = left.charAt(at);
                    right.append(random.nextBoolean() ? Character.toUpperCase(unit) : Character.toLowerCase(unit));
                } else {
                    right.append(ALPHABET[random.nextInt(ALPHABET.length)]);
                }
            }
            if (random.nextInt(20) == 0) {
                right.append(ALPHABET[random.nextInt(ALPHABET.length)]);
            }
            pair(vectors, "fuzz/" + index, left.toString(), right.toString());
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
