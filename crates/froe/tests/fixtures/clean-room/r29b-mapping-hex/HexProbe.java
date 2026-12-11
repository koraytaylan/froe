// Inventory R29b: Integer.parseInt(text, 16) over the four units a mapping
// rule's backslash-u escape hands it, as the pinned image answers. Public API
// only (process.md §2.1.5).
//
//   java HexProbe.java hand               hand-picked four-unit texts
//   java HexProbe.java sweep selected     each UTF-16 unit U in "U00a" and "00aU",
//                                         for U below U+0180, every decimal digit,
//                                         every unit with a base-36 digit value,
//                                         and every 97th unit
//   java HexProbe.java sweep full         the same for all 65,536 units
//   java HexProbe.java fuzz SEED COUNT    seeded four-unit texts over hex
//                                         digits, signs, Unicode digits and
//                                         letters
//
// Input column: the escaped text. Result: the int, then `/` and the
// (char) cast the mapping rule keeps, as lower-case hex.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.SplittableRandom;

public class HexProbe {
    static final String FUZZ_ALPHABET =
        "0123456789abcdefABCDEFgG+- x٠٩۵०０９ＡＦａｆｇé";

    static void parse(Vectors vectors, String caseId, String text) {
        vectors.run(caseId, Vectors.escape(text), () -> {
            int value = Integer.parseInt(text, 16);
            return value + "/" + Integer.toHexString((char) value);
        });
    }

    static boolean selected(int unit) {
        return unit < 0x180
            || Character.getType((char) unit) == Character.DECIMAL_DIGIT_NUMBER
            || Character.digit((char) unit, 36) >= 0
            || unit % 97 == 0;
    }

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("HexProbe")) {
            if (arguments.length == 1 && arguments[0].equals("hand")) {
                String[] texts = {
                    "0000", "0041", "00e9", "00E9", "FFFF", "ffff", "D83D", "dE00", "+FFF",
                    "-FFF", "-000", "+000", "-001", "+-12", "--12", "++12", "-+12", "+", "-",
                    "12g4", "zzzz", "    ", " 123", "123 ", "００４Ａ",
                    "٠٠٤١", "ａｂｃｄ", "०१२३",
                    "00😀", "😀😀", "éééé"
                };
                for (int index = 0; index < texts.length; index++) {
                    parse(vectors, "hand/" + index, texts[index]);
                }
            } else if (arguments.length == 2 && arguments[0].equals("sweep")) {
                boolean full = arguments[1].equals("full");
                vectors.metadata("units", full ? "all" : "selected");
                for (int unit = 0; unit <= 0xffff; unit++) {
                    if (full || selected(unit)) {
                        parse(vectors, "first/" + Integer.toHexString(unit), (char) unit + "00a");
                        parse(vectors, "last/" + Integer.toHexString(unit), "00a" + (char) unit);
                    }
                }
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "four-units/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                for (int index = 0; index < count; index++) {
                    StringBuilder text = new StringBuilder();
                    for (int unit = 0; unit < 4; unit++) {
                        text.append(FUZZ_ALPHABET.charAt(random.nextInt(FUZZ_ALPHABET.length())));
                    }
                    parse(vectors, "fuzz/" + index, text.toString());
                }
            } else {
                throw new IllegalArgumentException("usage: hand | sweep selected|full | fuzz SEED COUNT");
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
