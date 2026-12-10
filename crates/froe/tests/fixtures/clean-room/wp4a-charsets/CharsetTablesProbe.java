// WP4a (docs/clean-room/spec-java-charsets.md, part A): the image's charset
// names and the single-byte and Unicode decoders, observed through public
// API only (process.md §2.1.5): Charset.availableCharsets, Charset.forName,
// Charset.aliases, CharsetDecoder.decode(ByteBuffer), new String(byte[],
// Charset) and new InputStreamReader(InputStream, String).
//
//   java CharsetTablesProbe.java names               names, aliases, lookups
//   java CharsetTablesProbe.java single-byte         per-byte tables (froe's data)
//   java CharsetTablesProbe.java unicode             hand-picked Unicode-family cases
//   java CharsetTablesProbe.java fuzz SEED COUNT     seeded Unicode-family fuzz
//
// Result encodings:
//   * a decode is written "R:<REPLACE output> P:<REPORT outcome>", where the
//     REPLACE output is new String(bytes, charset) and the REPORT outcome is
//     newDecoder().decode(ByteBuffer.wrap(bytes)), or "malformed:N" /
//     "unmappable:N" (getInputLength) when it throws; both escaped;
//   * a single-byte table is 256 space-separated tokens: four hex digits for
//     the unit, "M" for malformed input of length 1, "U" for unmappable
//     input of length 1.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.Charset;
import java.nio.charset.CharsetDecoder;
import java.nio.charset.MalformedInputException;
import java.nio.charset.StandardCharsets;
import java.nio.charset.UnmappableCharacterException;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.TreeSet;

public class CharsetTablesProbe {
    static final String[] UNICODE = {
        "UTF-8", "CESU-8", "UTF-16", "UTF-16BE", "UTF-16LE", "x-UTF-16LE-BOM",
        "UTF-32", "UTF-32BE", "UTF-32LE", "X-UTF-32BE-BOM", "X-UTF-32LE-BOM"
    };

    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("CharsetTablesProbe")) {
            switch (mode) {
                case "names" -> names(vectors);
                case "single-byte" -> singleByte(vectors);
                case "unicode" -> unicode(vectors);
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "unicode-family/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException("usage: names | single-byte | unicode | fuzz SEED COUNT");
            }
        }
    }

    // ---- names ----

    static void names(Vectors vectors) {
        SplittableRandom random = new SplittableRandom(4);
        List<String> lookups = new ArrayList<>();
        for (Charset charset : Charset.availableCharsets().values()) {
            String name = charset.name();
            vectors.run("charset/" + name, Vectors.escape(name),
                () -> String.join(" ", new TreeSet<>(charset.aliases())));
            CharsetDecoder decoder = charset.newDecoder();
            vectors.run("replacement/" + name, Vectors.escape(name), decoder::replacement);
            vectors.run("max-chars-per-byte/" + name, Vectors.escape(name), decoder::maxCharsPerByte);
            lookups.add(name);
            lookups.add(randomCase(name, random));
            for (String alias : charset.aliases()) {
                lookups.add(alias);
                lookups.add(randomCase(alias, random));
            }
        }
        String[] odd = {
            "", "1bad name", "nosuch", "utf 8", "UTF-8 ", " UTF-8", "utf_8", "UTF8", "utf8",
            "-utf8", "+x", "a+b", "a:b", "a.b", "a_b", "_ab", ".ab", ":ab", "xİ",
            "ＵＴＦ-8", "utf-8\u0000", "ü", "İSO-8859-1", "latın1",
            "LATİN1", "Koi8-r", "koi8-K", "UTF-8\t", "utf-8/", "utf-8;", "a b",
            "x-", "9", "-", "UTF–8", "cp1252", "CP-1252", "windows-1252\r", "ISO-8859-1!",
            "8859_1", "ibm-1047", "IBM1047", "x-ibm1047", "unicode", "UnicodeLittle",
            "utf-16le-bom", "x-utf-16le-bom", "UTF-32LE-BOM", "utf32", "é", "aé",
            "jis_x0201", "JIS0201", "x-JISAutoDetect", "x-JIS0208", "CP924", "default"
        };
        for (String name : odd) {
            lookups.add(name);
        }
        for (int index = 0; index < lookups.size(); index++) {
            String name = lookups.get(index);
            vectors.run("for-name/" + index, Vectors.escape(name), () -> Charset.forName(name).name());
        }
        for (int index = 0; index < odd.length; index++) {
            String name = odd[index];
            vectors.run("reader-name/" + index, Vectors.escape(name), () -> {
                new InputStreamReader(new ByteArrayInputStream(new byte[0]), name);
                return "ok";
            });
        }
    }

    static String randomCase(String name, SplittableRandom random) {
        StringBuilder out = new StringBuilder(name.length());
        for (char c : name.toCharArray()) {
            if (c < 0x80 && Character.isLetter(c) && random.nextBoolean()) {
                out.append(Character.isUpperCase(c) ? Character.toLowerCase(c) : Character.toUpperCase(c));
            } else {
                out.append(c);
            }
        }
        return out.toString();
    }

    // ---- single-byte tables ----

    static void singleByte(Vectors vectors) {
        for (Charset charset : Charset.availableCharsets().values()) {
            String name = charset.name();
            CharsetDecoder report = charset.newDecoder();
            String[] tokens = new String[256];
            String[] replaced = new String[256];
            String reason = null;
            for (int b = 0; b < 256 && reason == null; b++) {
                byte[] input = {(byte) b};
                Object outcome = report(report, input);
                if (outcome instanceof String text && text.length() == 1) {
                    tokens[b] = String.format("%04x", (int) text.charAt(0));
                } else if (outcome.equals("malformed:1")) {
                    tokens[b] = "M";
                } else if (outcome.equals("unmappable:1")) {
                    tokens[b] = "U";
                } else {
                    reason = "byte " + hex(input) + " gives " + outcome;
                }
                replaced[b] = new String(input, charset);
            }
            if (reason == null && !report.replacement().equals("�")) {
                reason = "replacement " + Vectors.escape(report.replacement());
            }
            for (int first = 0; first < 256 && reason == null; first++) {
                for (int second = 0; second < 256 && reason == null; second++) {
                    byte[] input = {(byte) first, (byte) second};
                    String expected = replaced[first] + replaced[second];
                    String got = new String(input, charset);
                    if (!got.equals(expected)) {
                        reason = "pair " + hex(input) + " gives " + Vectors.escape(got);
                        break;
                    }
                    Object outcome = report(report, input);
                    Object want = !tokens[first].equals("M") && !tokens[first].equals("U")
                        ? (!tokens[second].equals("M") && !tokens[second].equals("U") ? expected
                            : (tokens[second].equals("M") ? "malformed:1" : "unmappable:1"))
                        : (tokens[first].equals("M") ? "malformed:1" : "unmappable:1");
                    if (!outcome.equals(want)) {
                        reason = "pair " + hex(input) + " reports " + outcome;
                    }
                }
            }
            SplittableRandom random = new SplittableRandom(name.hashCode());
            for (int round = 0; round < 400 && reason == null; round++) {
                byte[] input = new byte[2 + random.nextInt(15)];
                random.nextBytes(input);
                StringBuilder expected = new StringBuilder();
                for (byte b : input) {
                    expected.append(replaced[b & 0xff]);
                }
                String got = new String(input, charset);
                if (!got.contentEquals(expected)) {
                    reason = "sequence " + hex(input) + " gives " + Vectors.escape(got);
                }
            }
            if (reason == null) {
                vectors.run("table/" + name, Vectors.escape(name), () -> String.join(" ", tokens));
            } else {
                String why = reason;
                vectors.run("multi-byte/" + name, Vectors.escape(name), () -> why);
            }
        }
    }

    // ---- Unicode family ----

    static final String[] HAND_PICKED = {
        "", "41", "7f", "80", "bf", "c0", "c1", "c2", "c280", "c2bf", "c2c0", "c241", "c0af", "c080",
        "df", "dfbf", "e0", "e080", "e09f", "e0a0", "e0a080", "e0a0bf", "e09f80", "e080 80", "e1", "e180",
        "e18041", "e141", "e1c0", "ec", "ed", "ed9f", "ed9fbf", "eda0", "eda080", "eda080 41", "eda041",
        "edbfbf", "edb080", "eda080edb080", "edafbfedbfbf", "ee8080", "ef", "efbb", "efbbbf", "efbbbf41",
        "efbfbf", "efbfbe", "f0", "f080", "f08041", "f09f", "f090", "f09080", "f0908080", "f0908041",
        "f09041", "f08f8080", "f0bfbfbf", "f1808080", "f3bfbfbf", "f4", "f48f", "f48fbfbf", "f4908080",
        "f5", "f5808080", "f7bfbfbf", "f8", "f888808080", "fc", "fe", "feff", "fffe", "ff", "fffe0000",
        "0000feff", "0000fffe", "feff0041", "fffe4100", "feff0041feff", "fffe4100fffe", "feff", "fe",
        "00", "0041", "4100", "d800", "00d8", "d800dc00", "00d800dc", "d8000041", "4100d800", "dc00",
        "00dc", "dc0041", "d800d800", "dbffdfff", "ffdbffdf", "d83ddca9", "3dd8a9dc", "0000d800",
        "00d80000", "00000041", "41000000", "0010ffff", "ffff1000", "00110000", "00001100", "80000041",
        "41000080", "ffffffff", "0000dc00", "000041", "0000", "000000", "00000041 00", "0000feff00000041",
        "fffe000041000000", "0000feff fffe0000", "fffe0000 0000feff", "0011000041", "00000041000000",
        "c3a9", "e282ac", "f09f9880", "41e282ac42", "61f09f988062", "c3", "e282", "f09f98",
        "e0a080e0a0", "ed a0 80 ed b0 80", "f0 90 80 80", "fe ff 00 41", "ff fe 41 00", "ef bb bf 41",
        "0e", "1b2442", "8e", "a1"
    };

    static void unicode(Vectors vectors) {
        for (String charsetName : UNICODE) {
            Charset charset = Charset.forName(charsetName);
            CharsetDecoder report = charset.newDecoder();
            java.util.LinkedHashSet<String> inputs = new java.util.LinkedHashSet<>();
            for (String hexInput : HAND_PICKED) {
                inputs.add(hexInput.replace(" ", ""));
            }
            for (int b = 0; b < 256; b++) {
                inputs.add(hex(new byte[] {(byte) b}));
            }
            for (String hexInput : inputs) {
                byte[] input = parseHex(hexInput);
                vectors.run("unicode/" + charsetName + "/" + hexInput, hexInput,
                    () -> outcome(charset, report, input));
            }
        }
        // UTF-8 and CESU-8: every two-byte input whose first byte starts a
        // sequence, and every three-byte input from E0, ED and EF with an
        // interesting second byte.
        for (String charsetName : new String[] {"UTF-8", "CESU-8"}) {
            Charset charset = Charset.forName(charsetName);
            CharsetDecoder report = charset.newDecoder();
            for (int first = 0xc0; first < 0x100; first++) {
                for (int second = 0; second < 256; second += (second >= 0x70 && second < 0xc8) ? 1 : 7) {
                    byte[] input = {(byte) first, (byte) second};
                    vectors.run("sweep/" + charsetName + "/" + hex(input), hex(input),
                        () -> outcome(charset, report, input));
                }
            }
        }
    }

    // ---- fuzz ----

    static final int[] SHAPES = {
        0x00, 0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1,
        0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf4, 0xf5, 0xfe, 0xff, 0xbb, 0xd8, 0xdb, 0xdc, 0xdf, 0x10,
        0x11, 0x00, 0x00, 0x41
    };

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(0, 13);
            byte[] input = new byte[length];
            for (int at = 0; at < length; at++) {
                input[at] = (byte) (random.nextInt(3) == 0 ? random.nextInt(256)
                    : SHAPES[random.nextInt(SHAPES.length)]);
            }
            String charsetName = UNICODE[random.nextInt(UNICODE.length)];
            Charset charset = Charset.forName(charsetName);
            byte[] bytes = input;
            vectors.run("fuzz/" + index + "/" + charsetName, hex(bytes),
                () -> outcome(charset, charset.newDecoder(), bytes));
        }
    }

    // ---- helpers ----

    static String outcome(Charset charset, CharsetDecoder report, byte[] input) {
        String replaced = new String(input, charset);
        Object reported = report(report, input);
        return "R:" + Vectors.escape(replaced) + " P:"
            + (reported instanceof String text ? Vectors.escape(text) : reported);
    }

    /** The decoder's REPORT outcome: the text, or "malformed:N" / "unmappable:N". */
    static Object report(CharsetDecoder decoder, byte[] input) {
        try {
            return decoder.decode(ByteBuffer.wrap(input)).toString();
        } catch (MalformedInputException failure) {
            return "malformed:" + failure.getInputLength();
        } catch (UnmappableCharacterException failure) {
            return "unmappable:" + failure.getInputLength();
        } catch (CharacterCodingException failure) {
            return "other:" + failure.getClass().getName();
        }
    }

    static String hex(byte[] bytes) {
        return Vectors.hex(bytes);
    }

    static byte[] parseHex(String text) {
        byte[] out = new byte[text.length() / 2];
        for (int index = 0; index < out.length; index++) {
            out[index] = (byte) Integer.parseInt(text.substring(2 * index, 2 * index + 2), 16);
        }
        return out;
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
