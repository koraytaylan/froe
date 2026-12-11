// Inventory R57: java.util.Properties.load(Reader) — logical lines, the
// key/value split and escape decoding — as the pinned image answers.
// Public API only (process.md §2.1.5): Properties.load(Reader) over a
// StringReader, observed through an overriding public put(Object, Object),
// which records every entry in order, duplicates included.
//
//   java PropertiesProbe.java hand               hand-picked texts
//   java PropertiesProbe.java sweep LENGTH       every text up to LENGTH units
//                                                over a 13-unit alphabet
//   java PropertiesProbe.java fuzz SEED COUNT    seeded random texts
//
// Input column: the escaped text. Result: the entries in put order, joined
// by `;`, each `KEY/VALUE` with KEY and VALUE as comma-separated lower-case
// hex UTF-16 units (empty for an empty string).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.StringReader;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Properties;
import java.util.SplittableRandom;

public class PropertiesProbe {
    static final String SWEEP_ALPHABET = "a =:\\\n\r#!u1\t\f";

    static final String[] FUZZ_PIECES = {
        "a", "b", "key", "x.y", " ", "  ", "\t", "\f", "=", ":", "\\", "\\\\", "\\ ", "\\=",
        "\\:", "\n", "\r", "\r\n", "\\\n", "\\\r\n", "#", "!", "\\u", "\\u0041", "\\u00e9",
        "\\uD83D\\uDE00", "\\uFFFF", "\\u12", "\\uzz12", "\\uABCg", "\\t", "\\n", "\\r", "\\f",
        "\\b", "\\x", "\u00e9", "\u4e2d", "\ud83d\ude00", "\u0085", "\u2028", "\u000b", "0",
        "F", "f"
    };

    static final class Recording extends Properties {
        final List<String> entries = new ArrayList<>();

        @Override
        public synchronized Object put(Object key, Object value) {
            entries.add(units((String) key) + "/" + units((String) value));
            return super.put(key, value);
        }
    }

    static String units(String text) {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < text.length(); index++) {
            if (index > 0) {
                out.append(',');
            }
            out.append(Integer.toHexString(text.charAt(index)));
        }
        return out.toString();
    }

    static void load(Vectors vectors, String caseId, String text) {
        vectors.run(caseId, Vectors.escape(text), () -> {
            Recording properties = new Recording();
            properties.load(new StringReader(text));
            return String.join(";", properties.entries);
        });
    }

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("PropertiesProbe")) {
            if (arguments.length == 1 && arguments[0].equals("hand")) {
                hand(vectors);
            } else if (arguments.length == 2 && arguments[0].equals("sweep")) {
                int length = Integer.parseInt(arguments[1]);
                vectors.metadata("alphabet", SWEEP_ALPHABET);
                sweep(vectors, new StringBuilder(), length);
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "pieces/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                for (int index = 0; index < count; index++) {
                    StringBuilder text = new StringBuilder();
                    int pieces = random.nextInt(0, 16);
                    for (int piece = 0; piece < pieces; piece++) {
                        text.append(FUZZ_PIECES[random.nextInt(FUZZ_PIECES.length)]);
                    }
                    load(vectors, "fuzz/" + index, text.toString());
                }
            } else {
                throw new IllegalArgumentException("usage: hand | sweep LENGTH | fuzz SEED COUNT");
            }
        }
    }

    static void sweep(Vectors vectors, StringBuilder prefix, int remaining) {
        String text = prefix.toString();
        load(vectors, "sweep/" + Vectors.escape(text), text);
        if (remaining == 0) {
            return;
        }
        for (int index = 0; index < SWEEP_ALPHABET.length(); index++) {
            prefix.append(SWEEP_ALPHABET.charAt(index));
            sweep(vectors, prefix, remaining - 1);
            prefix.setLength(prefix.length() - 1);
        }
    }

    static void hand(Vectors vectors) {
        String[] texts = {
            "", "key=value", "key = value", "key:value", "key : value", "key value",
            "key\tvalue", "key\fvalue", "key  \t\f value", "key", "key=", "key =", "=value",
            ":value", " value", "  key=value", "key==value", "key=:value", "key:=value",
            "key = = value", "key : : value", "key  =  value  ", "key=value=more",
            "key=value:more", "key value=more", "a\\=b=c", "a\\:b:c", "a\\ b c", "a\\\\=b",
            "a\\\\\\=b=c", "a\\tb=c", "\\=", "\\:", "\\ ", "\\ =x", "\\", "key=\\", "key\\",
            "key=a\\\nb", "key=a\\\n   b", "key=a\\\\\nb=c", "key=a\\\\\\\nb", "ke\\\ny=v",
            "key\\\n=value", "key\\\n  =value", "key \\\n value", "key=\\\n", "key=\\\n\n",
            "\\\n", "\\\nkey=v", "# comment\nkey=v", "! comment\nkey=v", "  # comment",
            "key=v # not a comment", "#key=v\\\nnext=w", "a=1\nb=2\na=3", "a=1\r\nb=2\rc=3",
            "a=1\n\n\nb=2", "a=\\u0041", "\\u0041=b", "a=\\u00e9\\u4E2D", "a=\\uD83D\\uDE00",
            "a=\\uD83D", "a=\\u12", "a=\\u", "a=\\u12g4", "a=\\uzzzz", "\\u004", "a=\\t\\n\\r\\f",
            "a=\\b\\x\\y", "a=\\\\", "a=\\\\\\\\", "\u00e9=\u4e2d", "a=\ud83d\ude00",
            "\u000bkey=v", "key\u000bvalue", "key\u0085value", "key\u2028value",
            "key\u00a0value", "a=b\\\r\n  c", "a=b\\\r  c", "a\\\r\nb", "\t\f key \t\f=\t\f v",
            "key = value\\\n  continued \\\n  more", "\\#a=b", "\\!a=b", " #a", "\n#a\n",
            "a=\\u0041\\\n\\u0042", "a:\\=b", "a=\\:b", "a b=c d"
        };
        for (int index = 0; index < texts.length; index++) {
            load(vectors, "hand/" + index, texts[index]);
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
