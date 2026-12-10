// WP8 probe: String.toLowerCase(Locale) for the locales froe lower-cases with
// (ROOT, de-DE, fr-FR, nl-NL, pt-BR), in particular the final-sigma rule.
// Spec: docs/clean-room/spec-java-string-character.md §3.
//
// Public API only (process.md §2.1.5): String.toLowerCase(Locale).
//
//   java CasingProbe.java hand               hand-picked strings, every locale
//   java CasingProbe.java context            per code point c: c+"Σ", "ΑΣ"+c, "Α"+c+"Σ"
//                                            (runs of code points with one answer)
//   java CasingProbe.java fuzz SEED COUNT    seeded random strings rich in Σ
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.SplittableRandom;

public class CasingProbe {
    static final Locale[] LOCALES = {
        Locale.ROOT, Locale.forLanguageTag("de-DE"), Locale.forLanguageTag("fr-FR"),
        Locale.forLanguageTag("nl-NL"), Locale.forLanguageTag("pt-BR")
    };

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("CasingProbe")) {
            switch (arguments.length == 0 ? "" : arguments[0]) {
                case "hand" -> hand(vectors);
                case "context" -> context(vectors);
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "sigma-mix/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException("usage: hand | context | fuzz SEED COUNT");
            }
        }
    }

    static void hand(Vectors vectors) {
        String[] strings = {
            "", "Σ", "ΣΣ", "ΑΣ", "ΑΣ.", "ΑΣΑ", "ΑΣ'Β", "Α'Σ", "ΑΣ́", "ΑΣ1", "1Σ", "ΑΣ-Β",
            "ΑΣ_Β", "ΑΣ.Β", "ΑΣ:Β", "ΑΣ𝐀", "IΣ", "İ", "İSTANBUL", "ΟΔΟΣ",
            "ΑΑ𝟎Σ", "ΑΣ𝟎ΑΒ", "1ΑΣ𝟎Β", "ΑΑⅠΣ", "ΑΣⅠΑΒ",
            "ΑΣ ΑΣ", "ΑΣ­Β", "Α­Σ", "ΑΣ‍Β", "ΑΣ￿", "Α￿Σ", "\uD800Σ",
            "Α\uD800Σ", "ΑΣ\uDC00", "Α\uDC00Σ", "ΑΣ😀", "Σ́Α", "ΑΣ́Α",
            "HELLO WORLD", "ẞẞ", "KΩ", "𐐀𐐁", "ǅ", "ΣΑΣ ΣΣΣ Σ",
            "ΣΑΣ.ΣΣΣ,Σ", "ΑกΣ", "ΑΣก", "Α日Σ", "ΑカΣ", "ΑΣ\r\nΑ", "Α Σ",
        };
        for (int index = 0; index < strings.length; index++) {
            String text = strings[index];
            for (Locale locale : LOCALES) {
                vectors.run("lower/" + tag(locale) + "/" + index, Vectors.escape(text), () -> text.toLowerCase(locale));
            }
        }
    }

    static String tag(Locale locale) {
        return locale == Locale.ROOT ? "root" : locale.toLanguageTag();
    }

    /** For each code point (unpaired surrogates as themselves), how Σ beside it lower-cases. */
    static void context(Vectors vectors) {
        int runStart = 0;
        String runAnswer = null;
        for (int point = 0; point <= 0x110000; point++) {
            String answer = null;
            if (point <= 0x10FFFF) {
                String c = new String(Character.toChars(point));
                answer = finalSigma(c + "Σ") + finalSigma("ΑΣ" + c) + finalSigma("Α" + c + "Σ");
                String probe = "Α" + c + "Σ" + c + "ΑΣ";
                String root = probe.toLowerCase(Locale.ROOT);
                for (int index = 1; index < LOCALES.length; index++) {
                    if (!probe.toLowerCase(LOCALES[index]).equals(root)) {
                        answer += "!";
                    }
                }
            }
            if (runAnswer != null && !runAnswer.equals(answer)) {
                String range = Integer.toHexString(runStart) + "-" + Integer.toHexString(point - 1);
                String result = runAnswer;
                vectors.run("context/" + range, range, () -> result);
                runStart = point;
            }
            runAnswer = answer;
        }
    }

    /** "f" when the last Σ lower-cases to final ς, "s" for σ. */
    static String finalSigma(String text) {
        String lowered = text.toLowerCase(Locale.ROOT);
        int at = text.lastIndexOf('Σ');
        return lowered.charAt(lowered.length() - (text.length() - at)) == 'ς' ? "f" : "s";
    }

    static final String[][] POOLS = {
        {"Σ", "Σ", "Σ", "Σ", "Α", "Β", "ω", "Ω", "A", "z", "ǅ", "ß", "ẞ", "İ"},
        {"ʰ", "ª", "º", "ⁱ", "ᴬ", "Ⅰ", "ⅰ", "Ⓐ", "ⓩ", "ͅ", "𝐀", "𐐀", "𐐨"},
        {"́", "̀", "ั", "่", "ि", "⃝", "‍", "‌", "­", "​",
         "⁠", "﻿", "ः", "؀", "゙"},
        {"1", "9", "١", "۵", "๑", "०", "１", "²", "½", "𝟎", "𐄇"},
        {"'", ".", ",", "-", "_", ":", ";", "!", "?", "\"", "$", "%", "#", "@", "&", "/", "’", "‧",
         "٫", "‐", "—", "¢", "€", "。", "।", "゛"},
        {" ", "\t", "\n", "\r", "　", " ", " ", "\u000B"},
        {"א", "ا", "日", "々", "あ", "カ", "ー", "ก", "า", "เ", "가", "𠀀",
         "😀"},
        {"\uD800", "\uDC00", "\uDBFF", "￿", "￾", "\u0000", "\u007F"},
    };
    static final int[] WEIGHTS = {10, 3, 3, 2, 3, 1, 2, 1};

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        int total = 0;
        for (int weight : WEIGHTS) {
            total += weight;
        }
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(1, 12);
            StringBuilder text = new StringBuilder();
            for (int at = 0; at < length; at++) {
                int pick = random.nextInt(total + 2);
                if (pick == total) {
                    text.append((char) random.nextInt(0x20, 0xFFFF));
                    continue;
                }
                if (pick == total + 1) {
                    text.appendCodePoint(random.nextInt(0x10000, 0x110000));
                    continue;
                }
                int pool = 0;
                while (pick >= WEIGHTS[pool]) {
                    pick -= WEIGHTS[pool];
                    pool++;
                }
                text.append(POOLS[pool][random.nextInt(POOLS[pool].length)]);
            }
            String input = text.toString();
            vectors.run("fuzz/" + index, Vectors.escape(input), () -> {
                String lowered = input.toLowerCase(Locale.ROOT);
                for (Locale locale : LOCALES) {
                    if (!input.toLowerCase(locale).equals(lowered)) {
                        throw new IllegalStateException("locale " + tag(locale) + " differs");
                    }
                }
                return lowered;
            });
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
