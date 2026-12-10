// WP5 probe: java.io.StreamTokenizer configured as Jackrabbit's CND Lexer
// configures it (docs/clean-room/spec-java-io-text.md §2.3, §4.3).
//
// Public API only (process.md §2.1.5): StreamTokenizer over a StringReader,
// its public fields ttype, sval and nval, and Double.doubleToRawLongBits.
//
//   java StreamTokenizerProbe.java                    hand-picked edge cases
//   java StreamTokenizerProbe.java sweep              systematic sweeps
//   java StreamTokenizerProbe.java fuzz SEED COUNT    seeded random text
//
// Input column: the text, escaped (harness.md §3). Result column: the token
// stream, tokens separated by ';', ending with EOF:
//   W[u u ...]          word, sval as hex UTF-16 units
//   Q22[u ...]/Q27[...] quoted string ('"' or '\''), sval as hex units
//   N[bits,text]        number, raw double bits in hex ("nan" for any NaN: its
//                       payload and sign depend on the host CPU) and String.valueOf
//   O[u]                ordinary character, its unit in hex
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.StreamTokenizer;
import java.io.StringReader;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class StreamTokenizerProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("StreamTokenizerProbe")) {
            if (arguments.length == 0) {
                handPicked(vectors);
            } else if (arguments.length == 1 && arguments[0].equals("sweep")) {
                sweep(vectors, 4);
            } else if (arguments.length == 2 && arguments[0].equals("sweep")) {
                sweep(vectors, Integer.parseInt(arguments[1]));
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "cnd-text/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                for (int index = 0; index < count; index++) {
                    String text = randomText(random);
                    tokenize(vectors, "fuzz/" + seed + "/" + index, text);
                }
            } else {
                throw new IllegalArgumentException("usage: [sweep [LENGTH] | fuzz SEED COUNT]");
            }
        }
    }

    /** The CND Lexer's configuration. */
    static StreamTokenizer configured(String text) {
        StreamTokenizer tokenizer = new StreamTokenizer(new StringReader(text));
        tokenizer.wordChars(':', ':');
        tokenizer.wordChars('_', '_');
        tokenizer.slashSlashComments(true);
        tokenizer.slashStarComments(true);
        for (char ordinary : new char[] {'[', ']', '>', ',', '-', '+', '(', ')', '=', '<'}) {
            tokenizer.ordinaryChar(ordinary);
        }
        return tokenizer;
    }

    static String tokens(String text) throws IOException {
        StreamTokenizer tokenizer = configured(text);
        StringBuilder out = new StringBuilder();
        for (int guard = 0; guard < 100000; guard++) {
            int type = tokenizer.nextToken();
            switch (type) {
                case StreamTokenizer.TT_EOF -> {
                    return out.append("EOF").toString();
                }
                case StreamTokenizer.TT_WORD -> out.append("W").append(units(tokenizer.sval));
                case StreamTokenizer.TT_NUMBER -> out.append("N[")
                    .append(Double.isNaN(tokenizer.nval)
                        ? "nan"
                        : Long.toHexString(Double.doubleToRawLongBits(tokenizer.nval)))
                    .append(',').append(String.valueOf(tokenizer.nval)).append(']');
                case '"', '\'' -> out.append("Q").append(Integer.toHexString(type)).append(units(tokenizer.sval));
                default -> out.append("O[").append(Integer.toHexString(type)).append(']');
            }
            out.append(';');
        }
        throw new IllegalStateException("too many tokens");
    }

    static String units(String text) {
        StringBuilder out = new StringBuilder("[");
        for (int index = 0; index < text.length(); index++) {
            if (index > 0) {
                out.append(' ');
            }
            out.append(Integer.toHexString(text.charAt(index)));
        }
        return out.append(']').toString();
    }

    static void tokenize(Vectors vectors, String caseId, String text) {
        vectors.run(caseId, Vectors.escape(text), () -> tokens(text));
    }

    static void handPicked(Vectors vectors) {
        String[] texts = {
            "", " ", "\u0000", "a", "my:type1.v2", "a-b", "_x:y_", "[nt:base] > nt:unstructured",
            "0.1", "123456789012345678901234567890", "1.0000000000000000000001", ".5.", ".", "007",
            "1.2.3", "..", "1a", "a1", "a.b", "-1", "+1", "1e5", "1E5", "0x10",
            "\"abc\"", "'abc'", "\"a'b\"", "'a\"b'", "\"\\101\"", "\"\\7777\"", "\"\\0\"", "\"\\00\"",
            "\"\\000\"", "\"\\0000\"", "\"\\377\"", "\"\\400\"", "\"\\8\"", "\"\\q\"", "\"\\\"\"",
            "\"\\a\\b\\f\\n\\r\\t\\v\"", "\"\\s\"", "\"\\", "\"a\\", "\"abc", "\"ab\nc\"", "\"ab\rc\"",
            "\"ab\r\nc\"", "\"\\\n\"", "\"\\\r\"", "'", "\"",
            "// c\na", "//", "a//b\nc", "a /* x */ b", "a /* x", "a /* x *", "a /* x */",
            "a /* x *\r/ y */ b", "a /* x \n*/ b */ c", "a /* x \r*/ b */ c", "a /* x \r\n*/ b */ c",
            "a /* x *\n/ y */ b", "a /* x *\r\n/ y */ b", "a /**/ b", "a /*/ b */ c", "a /***/ b",
            "a/b\nc", "a /\nb\nc", "a /\rb\rc", "a /\r\nb\nc", "a/", "a /", "/*", "/**", "/*\n*/x",
            "/*\n\n*/x", "/*\r\r*/x", "/*\n\r*/x", "/*\r\n\r\n*/x", "/**\n/x*/y",
            "!", "*", "?", "\u007f", "\u0080", "\u009f", "\u00a0", "\u00ff", "\u0100", "\u4e2d\u6587",
            "\ud83d\ude00", "a\ud83d\ude00b", "\"\ud83d\ude00\"", "\uffff", "\ufeffa",
            "<ns = 'http://example.com/ns'>", "- prop (string) = 'x' mandatory multiple",
            "+ * (nt:base) = nt:unstructured sns", "a\tb\fc\u000bd", "1-2", "1.-2", "3.14159",
            "0.30000000000000004", "9007199254740993", "1.7976931348623157e308",
            "179769313486231570000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
            "1797693134862315700000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
            "0." + "0".repeat(400) + "1", "1." + "0".repeat(330), "." + "1".repeat(340),
        };
        for (int index = 0; index < texts.length; index++) {
            tokenize(vectors, "hand/" + index, texts[index]);
        }
    }

    static void sweep(Vectors vectors, int length) {
        // Every unit U+0000..U+0120 in a few contexts.
        String[] contexts = {"%", "a%b", "1%2", "%1", "\"%\"", "'a%'", "/%\nz", "/*%*/z", "\"\\%\"", "/*x*%z*/y", "a /* %/ b */ c"};
        for (int unit = 0; unit <= 0x120; unit++) {
            for (int context = 0; context < contexts.length; context++) {
                String text = contexts[context].replace("%", String.valueOf((char) unit));
                tokenize(vectors, "unit/" + Integer.toHexString(unit) + "/" + context, text);
            }
        }
        // Number shapes: 1..40 digits with every dot position (or none).
        SplittableRandom random = new SplittableRandom(5);
        for (int digits = 1; digits <= 40; digits++) {
            for (int dot = -1; dot <= digits; dot++) {
                for (int variant = 0; variant < 3; variant++) {
                    StringBuilder text = new StringBuilder();
                    for (int index = 0; index < digits; index++) {
                        if (index == dot) {
                            text.append('.');
                        }
                        char digit = switch (variant) {
                            case 0 -> (char) ('0' + random.nextInt(10));
                            case 1 -> '9';
                            default -> index == 0 ? '1' : '0';
                        };
                        text.append(digit);
                    }
                    if (dot == digits) {
                        text.append('.');
                    }
                    tokenize(vectors, "number/" + digits + "/" + dot + "/" + variant, text.toString());
                }
            }
        }
        // Exhaustive strings over small alphabets.
        exhaustive(vectors, "comment", "/*\r\na ", length + 1);
        exhaustive(vectors, "numeric", "09.a-", length);
        exhaustive(vectors, "quote", "\"'\\03a\n", length);
        exhaustive(vectors, "escape", "\"\\0347", length);
        exhaustive(vectors, "mixed", "a1.\"/ *", length);
    }

    static void exhaustive(Vectors vectors, String name, String alphabet, int maximum) {
        List<String> layer = new ArrayList<>();
        layer.add("");
        for (int length = 1; length <= maximum; length++) {
            List<String> next = new ArrayList<>();
            for (String prefix : layer) {
                for (int index = 0; index < alphabet.length(); index++) {
                    String text = prefix + alphabet.charAt(index);
                    next.add(text);
                    tokenize(vectors, name + "/" + length + "/" + next.size(), text);
                }
            }
            layer = next;
        }
    }

    /** CND-like text: structure, words, numbers, quotes, escapes, comments, line ends, wide units. */
    static String randomText(SplittableRandom random) {
        int length = random.nextInt(0, 40);
        StringBuilder text = new StringBuilder();
        String structure = "[]>,-+()=<*!?/\"'\\.:_ \t\r\n";
        for (int index = 0; index < length; index++) {
            switch (random.nextInt(12)) {
                case 0, 1 -> text.append(structure.charAt(random.nextInt(structure.length())));
                case 2 -> text.append((char) random.nextInt('a', 'z' + 1));
                case 3 -> text.append((char) random.nextInt('0', '9' + 1));
                case 4 -> text.append(random.nextBoolean() ? "/*" : random.nextBoolean() ? "*/" : "//");
                case 5 -> text.append(random.nextBoolean() ? "\r\n" : random.nextBoolean() ? "\\" : ".");
                case 6 -> text.append((char) random.nextInt(0, 0x100));
                case 7 -> text.append((char) random.nextInt(0x100, 0xd800));
                case 8 -> text.appendCodePoint(random.nextInt(0x10000, 0x110000));
                case 9 -> text.append(random.nextBoolean() ? '"' : '\'');
                case 10 -> text.append("0123456789".charAt(random.nextInt(10))).append('.');
                default -> text.append((char) random.nextInt(0x20, 0x7f));
            }
        }
        return text.toString();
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
