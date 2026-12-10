// WP1 (docs/clean-room/spec-java-normalizer.md §6 N1, N3): what
// java.text.Normalizer answers in the pinned image.
//
// Public API only (process.md §2.1.5): java.text.Normalizer.normalize.
//
//   java NormalizerProbe.java points           N1: every code point, every form
//   java NormalizerProbe.java order            combining-class order sweep
//   java NormalizerProbe.java checks           hand-picked strings
//   java NormalizerProbe.java fuzz SEED COUNT  N3: seeded random strings
//
// `points` rows: FORM/POINT, input POINT (upper-case hex; a surrogate code
// point is the lone unit), result the escaped normal form. Only rows whose
// result differs from the input are written; every other code point is
// unchanged by that form.
//
// `order` rows: order/POINT for each code point P that is a non-starter by
// the screen below; input `POINT`; result `B,A`, where B counts the
// reference marks R (one per combining class Unicode 15.0 uses, listed in
// REFERENCES and recorded as metadata) with NFD(P R) != NFD(P) NFD(R),
// and A those with NFD(R P) != NFD(R) NFD(P). The screen keeps P when
// NFD(P U+0334) or NFD(U+0345 P) is not the concatenation of the parts.
//
// `checks` and `fuzz` rows: FORM-specific ids, input the escaped string,
// result the escaped normal form.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.text.Normalizer;
import java.util.SplittableRandom;

public class NormalizerProbe {
    static final Normalizer.Form[] FORMS = {
        Normalizer.Form.NFC, Normalizer.Form.NFD, Normalizer.Form.NFKC, Normalizer.Form.NFKD
    };

    /** One mark per non-zero canonical combining class of Unicode 15.0 (UnicodeData.txt). */
    static final int[] REFERENCES = {
        0x0334, 0x16FF0, 0x093C, 0x3099, 0x094D, 0x05B0, 0x05B1, 0x05B2, 0x05B3, 0x05B4,
        0x05B5, 0x05B6, 0x05B7, 0x05B8, 0x05B9, 0x05BB, 0x05BC, 0x05BD, 0x05BF, 0x05C1,
        0x05C2, 0xFB1E, 0x064B, 0x064C, 0x064D, 0x0618, 0x0619, 0x061A, 0x0651, 0x0652,
        0x0670, 0x0711, 0x0C55, 0x0C56, 0x0E38, 0x0E48, 0x0EB8, 0x0EC8, 0x0F71, 0x0F72,
        0x0F74, 0x0321, 0x1DCE, 0x031B, 0x1DFA, 0x0316, 0x059A, 0x302E, 0x1D16D, 0x05AE,
        0x0300, 0x0315, 0x035C, 0x035D, 0x0345
    };

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("NormalizerProbe")) {
            if (arguments.length == 1 && arguments[0].equals("points")) {
                points(vectors);
            } else if (arguments.length == 1 && arguments[0].equals("order")) {
                StringBuilder references = new StringBuilder();
                for (int reference : REFERENCES) {
                    references.append(references.length() == 0 ? "" : ",").append(hex(reference));
                }
                vectors.metadata("references", references.toString());
                order(vectors);
            } else if (arguments.length == 1 && arguments[0].equals("checks")) {
                checks(vectors);
            } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "normalizer-strings/SplittableRandom");
                fuzz(vectors, new SplittableRandom(seed), count);
            } else {
                throw new IllegalArgumentException("usage: points | order | checks | fuzz SEED COUNT");
            }
        }
    }

    static String hex(int point) {
        return String.format("%04X", point);
    }

    static String text(int point) {
        return new String(Character.toChars(point));
    }

    static void points(Vectors vectors) {
        for (Normalizer.Form form : FORMS) {
            for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
                String input = text(point);
                String normal = Normalizer.normalize(input, form);
                if (!normal.equals(input)) {
                    vectors.run(form + "/" + hex(point), hex(point), () -> normal);
                }
            }
        }
    }

    static boolean splits(String first, String second) {
        String whole = Normalizer.normalize(first + second, Normalizer.Form.NFD);
        return !whole.equals(Normalizer.normalize(first, Normalizer.Form.NFD)
            + Normalizer.normalize(second, Normalizer.Form.NFD));
    }

    static void order(Vectors vectors) {
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            if (point >= 0xD800 && point <= 0xDFFF) {
                continue;
            }
            String mark = text(point);
            if (!splits(mark, "̴") && !splits("ͅ", mark)) {
                continue;
            }
            int before = 0;
            int after = 0;
            for (int reference : REFERENCES) {
                if (splits(mark, text(reference))) {
                    before++;
                }
                if (splits(text(reference), mark)) {
                    after++;
                }
            }
            String counts = before + "," + after;
            vectors.run("order/" + hex(point), hex(point), () -> counts);
        }
    }

    static void normalizeAll(Vectors vectors, String id, String input) {
        for (Normalizer.Form form : FORMS) {
            vectors.run(id + "/" + form, Vectors.escape(input), () -> Normalizer.normalize(input, form));
        }
    }

    static void checks(Vectors vectors) {
        String[] inputs = {
            "", "a", "Á", "Å", "Å", "Ω", "ḍ̇", "q̣̇",
            "ẛ̣", "가", "각", "가", "각", "각",
            "각ᆨ", "ᄀ가", "ᅡ", "ᆨ", "ᄀ̀ᅡ",
            "\uD800", "\uDC00", "\uDC00\uD800", "a\uD800́", "é\uDBFF", "\uD800́",
            "á\uD800̀", "𝅗𝅥", "𝅘𝅥𝅮", "̈́", "ཱི", "ཱུ",
            "ཱྀ", "क़", "⫝̸", "יִ", "שׁ", "ཷ", "ཹ", "̀́",
            "à֮̕", "à֮̕", "á́", "á̧",
            "à̧", "ẹ̃́", "Ǆ", "ﬁ", "ﷺ", "㌀",
            "①", "½", "ẞ", "İ", "ϓ", "ϓ", "ೋ", "ୋ",
            "ෝ", "ෝ", "ᬻ", "ᄓ1ᄒ7", "𑄮",
            "𑄮", "𑒻", "𑖺", "𑤸", "𖿰",
            "Ǻ", "Ǻ", "Ǻ", "آ", "آ",
            "각ᆨ", "한글", "한글",
            "ㄱ", "ﾡ", "ｶﾞ", "ガ", "か゚", "̀a",
            "̀́", "̧́̀", "a‌́", "ﹰ", "ﹿ", "˘",
            "¨", "΅", "΅", "῁", "ΐ", "ΐ", "丽",
            "塚", "豈", "🄀", " ", " ", " ", "ཱི",
            "ཱི", "ཱུ", "ཱུ", "𐀀", "􏿿",
            "𠀀́", "̴ͅ", "̴ͅ", "𛀀́",
        };
        for (int index = 0; index < inputs.length; index++) {
            normalizeAll(vectors, "check/" + index, inputs[index]);
        }
    }

    /** Code points that make normalization interesting, drawn with a bias. */
    static final int[] INTERESTING = {
        0x0300, 0x0301, 0x0302, 0x0303, 0x0308, 0x030A, 0x030C, 0x0315, 0x031B, 0x0323, 0x0327,
        0x0328, 0x0334, 0x0338, 0x0344, 0x0345, 0x035C, 0x035D, 0x05AE, 0x05B0, 0x05BC, 0x05C1,
        0x0653, 0x0654, 0x0655, 0x093C, 0x094D, 0x0F71, 0x0F72, 0x0F74, 0x0F80, 0x3099, 0x309A,
        0x1100, 0x1112, 0x1161, 0x1175, 0x11A8, 0x11C2, 0x11A7, 0x1160, 0xAC00, 0xAC01, 0xD7A3,
        0xD7A4, 0x00C5, 0x212B, 0x2126, 0x00E0, 0x1E9B, 0x1E0B, 0x0041, 0x0061, 0x0065, 0x006F,
        0x0055, 0x03B9, 0x03C9, 0x0627, 0x0648, 0x064A, 0x0B47, 0x0B3E, 0x0B57, 0x0BC6, 0x0BBE,
        0x0CC6, 0x0CD5, 0x0D46, 0x0D3E, 0x0DD9, 0x0DCF, 0x0DCA, 0x1025, 0x102E, 0x1B05, 0x1B35,
        0x0915, 0x0958, 0xFB1D, 0x2ADC, 0x0F73, 0x0F75, 0x0F81, 0xFB01, 0xFDFA, 0x3300, 0x2460,
        0x00BD, 0x01C4, 0x00A8, 0x02D8, 0x1FEE, 0xFE70, 0xFF76, 0xFF9E, 0x30AB, 0x304B,
        0x11131, 0x11127, 0x1D15E, 0x1D165, 0x1D16D, 0x16FF0, 0x2F800, 0x1F100, 0x0340, 0x0341,
        0x0343, 0x0374, 0x037E, 0x0387, 0x1FC1, 0x1FED, 0x2000, 0x00A0, 0x200C, 0x200D,
    };

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(0, 12);
            StringBuilder text = new StringBuilder();
            for (int at = 0; at < length; at++) {
                switch (random.nextInt(10)) {
                    case 0, 1, 2, 3 -> text.appendCodePoint(INTERESTING[random.nextInt(INTERESTING.length)]);
                    case 4 -> text.appendCodePoint(REFERENCES[random.nextInt(REFERENCES.length)]);
                    case 5 -> text.append((char) random.nextInt(0xD800, 0xE000));
                    case 6 -> text.appendCodePoint(random.nextInt(0x1100, 0x1200));
                    case 7 -> text.appendCodePoint(random.nextInt(0xAC00, 0xD7B0));
                    case 8 -> text.appendCodePoint(random.nextInt(0x20, 0x3400));
                    default -> {
                        int point = random.nextInt(0, 0x110000);
                        text.appendCodePoint(point);
                    }
                }
            }
            normalizeAll(vectors, "fuzz/" + index, text.toString());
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
