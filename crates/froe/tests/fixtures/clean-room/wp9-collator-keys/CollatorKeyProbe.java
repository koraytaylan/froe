// WP9 R23b probe: the layout of RuleBasedCollator collation keys
// (spec-java-collator.md §6.2) over a grid of rule shapes and texts:
// ignorables before the first primary (secondary, tertiary, fully ignorable,
// none), contractions, expansions, unmapped characters, the end marker, the
// French `@` modifier on and off, at every strength x decomposition.
//
// Public API only (process.md §2.1.5): RuleBasedCollator(String), clone,
// setStrength, setDecomposition, getCollationKey(..).toByteArray.
//
//   java CollatorKeyProbe.java grid               the fixed grid
//   java CollatorKeyProbe.java fuzz SEED COUNT    COUNT seeded random rule sets,
//                                                 four texts each
//
// Case ids: `ID/build` builds the input's rules; `ID/N` is the twelve keys of
// the input under the last build, decomposition NO, CANONICAL, FULL (outer)
// x strength PRIMARY, SECONDARY, TERTIARY, IDENTICAL (inner), lower-case hex
// separated by spaces (the CollatorProbe format).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.text.Collator;
import java.text.RuleBasedCollator;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class CollatorKeyProbe {
    static final int[] DECOMPOSITIONS = {
        Collator.NO_DECOMPOSITION, Collator.CANONICAL_DECOMPOSITION, Collator.FULL_DECOMPOSITION
    };
    static final int[] STRENGTHS = {Collator.PRIMARY, Collator.SECONDARY, Collator.TERTIARY, Collator.IDENTICAL};

    /** What comes before the first primary relation: the ignorables. */
    static final String[] IGNORABLES = {
        "",
        "; i",
        ", k",
        "; i , k ; ́",
        "= z ; i",
        ", k , l ; i ; m",
    };

    /** The primary part: plain, contraction and expansion, accent with a primary, expansion first. */
    static final String[] BODIES = {
        "< a , A ; b , B < c",
        "< a , A < c < ch < e / a",
        "< a ; ́ < c , C ; b",
        "< c < a / c , A < b",
    };

    /** The French modifier is a trailing `@` on an entry of two or more characters. */
    static final String[] FRENCH = {"", " < zz@"};

    /** Grid text alphabet: mapped, ignorable, contracting, expanding, unmapped, U+FFFF. */
    static final String[] ALPHABET = {
        "a", "A", "b", "c", "h", "e", "i", "k", "l", "́", "é", "q", "￿", "z",
    };

    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("CollatorKeyProbe")) {
            switch (mode) {
                case "grid" -> grid(vectors);
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "key-shapes/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException("usage: grid | fuzz SEED COUNT");
            }
        }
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
                out.append(Vectors.hex(copy.getCollationKey(text).toByteArray()));
            }
        }
        return out.toString();
    }

    /** Builds `rules` as case `id/build`, then one key row per text. */
    static void rulesCase(Vectors vectors, String id, String rules, List<String> texts) {
        RuleBasedCollator[] built = new RuleBasedCollator[1];
        vectors.run(id + "/build", Vectors.escape(rules), () -> {
            built[0] = new RuleBasedCollator(rules);
            return "ok";
        });
        if (built[0] == null) {
            return;
        }
        for (int index = 0; index < texts.size(); index++) {
            String text = texts.get(index);
            vectors.run(id + "/" + index, Vectors.escape(text), () -> keys(built[0], text));
        }
    }

    static String pick(SplittableRandom random, String[] pieces, int count) {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < count; index++) {
            out.append(pieces[random.nextInt(pieces.length)]);
        }
        return out.toString();
    }

    static void grid(Vectors vectors) {
        List<String> texts = new ArrayList<>();
        texts.add("");
        for (String first : ALPHABET) {
            texts.add(first);
        }
        for (String first : ALPHABET) {
            for (String second : ALPHABET) {
                texts.add(first + second);
            }
        }
        SplittableRandom random = new SplittableRandom(20261211L);
        for (int index = 0; index < 40; index++) {
            texts.add(pick(random, ALPHABET, 3 + random.nextInt(6)));
        }
        for (int ignorable = 0; ignorable < IGNORABLES.length; ignorable++) {
            for (int body = 0; body < BODIES.length; body++) {
                for (int french = 0; french < FRENCH.length; french++) {
                    String rules = (IGNORABLES[ignorable] + " " + BODIES[body]).trim() + FRENCH[french];
                    rulesCase(vectors, "g" + ignorable + body + french, rules, texts);
                }
            }
        }
    }

    static final String[] IGNORABLE_CHARS = {"i", "j", "k", "l", "m", "́", "̀", "̈"};
    static final String[] IGNORABLE_RELATIONS = {";", ";", ",", ",", "="};
    static final String[] BODY_CHARS = {"a", "b", "c", "d", "e", "A", "B", "ch", "ae", "é", "x", "̂"};
    static final String[] BODY_RELATIONS = {"<", "<", ";", ";", ",", "="};
    static final String[] TEXT_PIECES = {
        "a", "b", "c", "d", "e", "A", "B", "h", "ch", "x", "q", "i", "j", "k", "l", "m",
        "́", "̀", "̈", "̂", "é", "è", "É", "Ǘ", "￿",
        "เ", "ก", "ข", "y", "\u0000", "𝐀",
    };

    /** A random key-shaped rule string: ignorables, a body, maybe `@` and `!`. */
    static String randomRules(SplittableRandom random) {
        StringBuilder out = new StringBuilder();
        int ignorables = random.nextInt(5);
        for (int index = 0; index < ignorables; index++) {
            out.append(IGNORABLE_RELATIONS[random.nextInt(IGNORABLE_RELATIONS.length)]).append(' ')
                .append(IGNORABLE_CHARS[random.nextInt(IGNORABLE_CHARS.length)]).append(' ');
        }
        int relations = 1 + random.nextInt(7);
        for (int index = 0; index < relations; index++) {
            out.append(index == 0 ? "<" : BODY_RELATIONS[random.nextInt(BODY_RELATIONS.length)]).append(' ')
                .append(BODY_CHARS[random.nextInt(BODY_CHARS.length)]);
            if (random.nextInt(6) == 0) {
                out.append(" / ").append(BODY_CHARS[random.nextInt(BODY_CHARS.length)]);
            }
            out.append(' ');
        }
        if (random.nextBoolean()) {
            out.append("< zz@ ");
        }
        if (random.nextInt(6) == 0) {
            out.append("< ก < เ < yy! ");
        }
        return out.toString().trim();
    }

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        List<String> texts = new ArrayList<>();
        for (int index = 0; index < count; index++) {
            String rules = randomRules(random);
            texts.clear();
            for (int text = 0; text < 4; text++) {
                texts.add(pick(random, TEXT_PIECES, random.nextInt(9)));
            }
            rulesCase(vectors, "k" + index, rules, texts);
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
