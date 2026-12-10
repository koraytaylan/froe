// The clean-room harness's worked example, and the template every probe
// copies its `Vectors` class from (docs/clean-room/harness.md).
//
// Public API only (process.md §2.1.5). Behaviours probed are trivially
// public: String.hashCode (Javadoc formula), Integer.toString(int, int)
// and Objects.checkIndex(int, int), plus an identity case that exercises
// the field escaping itself.
//
//   java HarnessExampleProbe.java                    hand-picked cases
//   java HarnessExampleProbe.java fuzz SEED COUNT    seeded String.hashCode fuzz
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.Objects;
import java.util.SplittableRandom;

public class HarnessExampleProbe {
    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 0) {
            try (Vectors vectors = new Vectors("HarnessExampleProbe")) {
                handPicked(vectors);
            }
        } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("HarnessExampleProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "string-hash-code/SplittableRandom");
                fuzzStringHashCode(vectors, new SplittableRandom(seed), count);
            }
        } else {
            throw new IllegalArgumentException("usage: [fuzz SEED COUNT]");
        }
    }

    static void handPicked(Vectors vectors) {
        String[] strings = {
            "", "a", "Aa", "BB", "root", "content", "jcr:primaryType",
            "été", "中文", "😀", "￿\u0000",
            "the quick brown fox jumps over the lazy dog, repeatedly, to overflow"
        };
        for (int index = 0; index < strings.length; index++) {
            String text = strings[index];
            vectors.run("string-hash-code/" + index, Vectors.escape(text), () -> text.hashCode());
        }

        int[] integers = {0, 1, -1, 35, 36, Integer.MAX_VALUE, Integer.MIN_VALUE};
        int[] radixes = {10, 2, 16, 36, 1, 37, 0, Integer.MIN_VALUE};
        for (int integer : integers) {
            for (int radix : radixes) {
                vectors.run(
                    "integer-to-string/" + integer + "/" + radix,
                    integer + "," + radix,
                    () -> Integer.toString(integer, radix));
            }
        }

        int[][] indexChecks = {{0, 1}, {2, 3}, {3, 3}, {-1, 3}, {0, 0}, {0, -1}, {-5, -5}};
        for (int[] check : indexChecks) {
            vectors.run(
                "objects-check-index/" + check[0] + "/" + check[1],
                check[0] + "," + check[1],
                () -> Objects.checkIndex(check[0], check[1]));
        }

        String[] escapes = {
            "", "\\", "\\N", "\t\n\r", "\u0000\u001f\u007f", "~ ", " ",
            "\ud800", "\udfff", "\udfff\ud800", "𝄞"
        };
        for (int index = 0; index < escapes.length; index++) {
            String text = escapes[index];
            vectors.run("escape-identity/" + index, Vectors.escape(text), () -> text);
        }
        vectors.run("escape-identity/null", "\\N", () -> null);
    }

    static void fuzzStringHashCode(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            String text = randomString(random);
            vectors.run("string-hash-code/fuzz/" + index, Vectors.escape(text), () -> text.hashCode());
        }
    }

    /** Well-formed text mixing ASCII, BMP and supplementary code points. */
    static String randomString(SplittableRandom random) {
        int length = random.nextInt(0, 24);
        StringBuilder text = new StringBuilder();
        for (int index = 0; index < length; index++) {
            int codePoint;
            switch (random.nextInt(4)) {
                case 0 -> codePoint = random.nextInt(0x20, 0x7f);
                case 1 -> codePoint = random.nextInt(0, 0x80);
                case 2 -> codePoint = random.nextInt(0x80, 0xd800);
                default -> codePoint = random.nextInt(0x10000, 0x110000);
            }
            text.appendCodePoint(codePoint);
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
