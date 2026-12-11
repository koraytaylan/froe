// WP10 probe: java.text.Bidi as PDFBox's PDFTextStripper.handleDirection
// calls it (new Bidi(text, flags), getBaseLevel, isMixed, getRunCount,
// getRunStart/Limit/Level, the static reorderVisually), plus getLevelAt,
// isLeftToRight and isRightToLeft to see every unit's resolved level.
// Spec: docs/clean-room/spec-java-bidi.md.
//
// Public API only (process.md section 2.1.5): java.text.Bidi and String.
//
//   java BidiProbe.java hand                   hand-picked strings, four paragraph flags
//   java BidiProbe.java pairs                  every pair of the class alphabet, four flags
//   java BidiProbe.java triples                every triple of the class alphabet, two flags
//   java BidiProbe.java fuzz SEED COUNT        seeded random strings (class mix)
//   java BidiProbe.java pdfbox SEED COUNT      seeded PDF-word-shaped mixed text
//   java BidiProbe.java deep SEED COUNT        seeded deep embeddings, brackets, paragraphs
//   java BidiProbe.java reorder SEED COUNT     seeded Bidi.reorderVisually calls
//   java BidiProbe.java classes                every code point's level signature (runs)
//   java BidiProbe.java brackets               every opening/closing pair within 3 code points
//   java BidiProbe.java ucd FILE               BidiCharacterTest.txt-format lines
//   java BidiProbe.java texts TEXT...          ad-hoc strings (backslash-u escapes), four flags
//   java BidiProbe.java fsigrid [STEP]         isolates left open by a paragraph separator (grid)
//
// A text case's id ends with its flag: dltr (DIRECTION_DEFAULT_LEFT_TO_RIGHT),
// drtl (DIRECTION_DEFAULT_RIGHT_TO_LEFT), ltr or rtl. Its result is
//   b=BASE m=MIXED t=LTR,RTL l=LEVELS r=RUNS v=VISUAL
// with LEVELS getLevelAt(i) for every unit as two hex digits, RUNS
// "start-limit:level" for every run, comma separated, and VISUAL the run
// indices after Bidi.reorderVisually(runLevels, 0, indices, 0, runCount).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.text.Bidi;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class BidiProbe {
    static final int[] FLAGS = {
        Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT, Bidi.DIRECTION_DEFAULT_RIGHT_TO_LEFT,
        Bidi.DIRECTION_LEFT_TO_RIGHT, Bidi.DIRECTION_RIGHT_TO_LEFT
    };
    static final String[] FLAG_NAMES = {"dltr", "drtl", "ltr", "rtl"};

    /** One code point per bidi class, a few brackets, CR LF and lone surrogates. */
    static final int[] ALPHABET = {
        0x61, 0x5D0, 0x627, 0x31, 0x2B, 0x25, 0x661, 0x2C, 0x300, 0xAD, 0x2029, 0x9,
        0x20, 0x21, 0x202A, 0x202D, 0x202B, 0x202E, 0x202C, 0x2066, 0x2067, 0x2068, 0x2069,
        0x28, 0x29, 0x5B, 0xD, 0xA, 0xD800, 0xDC00
    };

    /** Code point pools by class, the random generators' material. */
    static final int[][] POOLS = {
        {0x61, 0x5A, 0xE9, 0x4E2D, 0x1D400, 0x200E, 0x0E01},            // L
        {0x5D0, 0x5D1, 0x7C0, 0xFB1D, 0x10800, 0x200F, 0x5EA},          // R
        {0x627, 0x644, 0xFE8D, 0x710, 0x61C, 0xFB50, 0x1EE00},          // AL
        {0x31, 0x32, 0xB2, 0x6F1, 0x1D7CE, 0x30},                       // EN
        {0x2B, 0x2D, 0x207A, 0x2212},                                   // ES
        {0x23, 0x24, 0x25, 0xB0, 0x20AC, 0x20CF},                       // ET
        {0x661, 0x662, 0x66B, 0x600, 0x10E60, 0x66C},                   // AN
        {0x2C, 0x2E, 0x3A, 0x2F, 0xA0},                                 // CS
        {0x300, 0x5B0, 0x64B, 0x20D0, 0x1D167},                         // NSM
        {0xAD, 0x200B, 0xFEFF, 0x0, 0x7F, 0x1BCA0, 0xFFFF, 0xE0001},    // BN
        {0xA, 0xD, 0x1C, 0x2029, 0x85},                                 // B
        {0x9, 0xB, 0x1F},                                               // S
        {0x20, 0xC, 0x2000, 0x2028},                                    // WS
        {0x21, 0x22, 0x26, 0x2A, 0x3C, 0x3E, 0xAB, 0xBB, 0x2211},       // ON
        {0x28, 0x29, 0x5B, 0x5D, 0x7B, 0x7D, 0x2329, 0x232A, 0x3008, 0x3009, 0xFF08, 0xFF09,
            0xF3A, 0xF3B, 0xFE59, 0xFE5A},                              // brackets
        {0x202A, 0x202B, 0x202C, 0x202D, 0x202E},                       // embeddings
        {0x2066, 0x2067, 0x2068, 0x2069},                               // isolates
        {0xD800, 0xDBFF, 0xDC00, 0xDFFF},                               // lone surrogates
        {0x378, 0x5FF, 0x7BF, 0x8FF, 0xFDD0, 0x10FFFF, 0x1E800, 0x20C1} // unassigned
    };

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("BidiProbe")) {
            switch (arguments.length == 0 ? "" : arguments[0]) {
                case "hand" -> hand(vectors);
                case "pairs" -> pairs(vectors);
                case "triples" -> triples(vectors);
                case "fuzz", "pdfbox", "deep", "reorder" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", arguments[0] + "/SplittableRandom");
                    SplittableRandom random = new SplittableRandom(seed);
                    switch (arguments[0]) {
                        case "fuzz" -> fuzz(vectors, random, count);
                        case "pdfbox" -> pdfbox(vectors, random, count);
                        case "deep" -> deep(vectors, random, count);
                        default -> reorder(vectors, random, count);
                    }
                }
                case "texts" -> {
                    for (int index = 1; index < arguments.length; index++) {
                        allFlags(vectors, "texts/" + index, unescape(arguments[index]));
                    }
                }
                case "fsigrid" -> fsiGrid(vectors, arguments.length > 1 ? Integer.parseInt(arguments[1]) : 1);
                case "classes" -> classes(vectors);
                case "defaults" -> defaults(vectors);
                case "brackets" -> brackets(vectors);
                case "ucd" -> ucd(vectors, Path.of(arguments[1]));
                default -> throw new IllegalArgumentException(
                    "usage: hand | pairs | triples | fuzz|pdfbox|deep|reorder SEED COUNT"
                        + " | classes | defaults | brackets | ucd FILE | texts TEXT... | fsigrid [STEP]");
            }
        }
    }

    /** The result string for one text and flag. */
    static String describe(String text, int flags) {
        Bidi bidi = new Bidi(text, flags);
        StringBuilder out = new StringBuilder();
        out.append("b=").append(bidi.getBaseLevel());
        out.append(" m=").append(bidi.isMixed() ? 1 : 0);
        out.append(" t=").append(bidi.isLeftToRight() ? 1 : 0).append(',')
            .append(bidi.isRightToLeft() ? 1 : 0);
        out.append(" l=").append(levels(bidi, text.length()));
        int count = bidi.getRunCount();
        byte[] runLevels = new byte[count];
        Integer[] order = new Integer[count];
        out.append(" r=");
        for (int run = 0; run < count; run++) {
            if (run > 0) {
                out.append(',');
            }
            out.append(bidi.getRunStart(run)).append('-').append(bidi.getRunLimit(run))
                .append(':').append(bidi.getRunLevel(run));
            runLevels[run] = (byte) bidi.getRunLevel(run);
            order[run] = run;
        }
        Bidi.reorderVisually(runLevels, 0, order, 0, count);
        out.append(" v=");
        for (int run = 0; run < count; run++) {
            if (run > 0) {
                out.append(',');
            }
            out.append(order[run]);
        }
        return out.toString();
    }

    static String levels(Bidi bidi, int length) {
        StringBuilder out = new StringBuilder(length * 2);
        for (int index = 0; index < length; index++) {
            int level = bidi.getLevelAt(index);
            out.append(Character.forDigit((level >> 4) & 0xF, 16)).append(Character.forDigit(level & 0xF, 16));
        }
        return out.toString();
    }

    static void text(Vectors vectors, String id, String text, int flagIndex) {
        int flags = FLAGS[flagIndex];
        vectors.run(id + "/" + FLAG_NAMES[flagIndex], Vectors.escape(text), () -> describe(text, flags));
    }

    static void allFlags(Vectors vectors, String id, String text) {
        for (int flag = 0; flag < FLAGS.length; flag++) {
            text(vectors, id, text, flag);
        }
    }

    /**
     * An isolate initiator left open by a paragraph separator: prefix x
     * initiator x what follows it in its paragraph x the next paragraph x
     * an optional third paragraph, under all four flags; only every
     * {@code step}-th text (ids keep the full grid index).
     */
    static void fsiGrid(Vectors vectors, int step) {
        String[] prefixes = {"", "a", "א", "1", "١", "!", "‮א", "‭a", "aא"};
        String[] initiators = {"⁨", "⁦", "⁧", "⁨⁨", "⁨⁦", "⁧⁨",
            "⁨⁩⁨", "‫⁨"};
        String[] inners = {"", "!", "a", "א", "1", "١", "̀", "­", "‫", "‪",
            "ࣿ", " ", "‫!", "⁩"};
        String[] nexts = {"", "!", " ", "1", "١", "̀", "­", "a", "א", "1!", "+1", ",",
            "€", "‫", "‪", "⁨", "\u007F̀"};
        String[] thirds = {null, "", "!", "a", "א"};
        int index = 0;
        for (String prefix : prefixes) {
            for (String initiator : initiators) {
                for (String inner : inners) {
                    for (String next : nexts) {
                        for (String third : thirds) {
                            String text = prefix + initiator + inner + " " + next
                                + (third == null ? "" : " " + third);
                            if (index % step == 0) {
                                allFlags(vectors, "fsigrid/" + index, text);
                            }
                            index++;
                        }
                    }
                }
            }
        }
    }

    static String repeat(String unit, int count) {
        return unit.repeat(Math.max(0, count));
    }

    static void hand(Vectors vectors) {
        List<String> texts = new ArrayList<>(List.of(
            "", "a", "א", "ا", "1", "١", " ", "\n", "\r\n", " ",
            "abc", "אבג", "abc אב (12) ג",
            "אa bב", "א\na", "a\nא", "א\r\na", "א\r\r\na",
            "\nא", "\n\na\nא\n", "1\nא", "א \n a", "א a  ב",
            "א\u001Ca\u001Dב\u001E1\u0085x",
            "a‫א‬b", "a‮abc‬d", "א‭abc‬ב",
            "‪a‬", "‫", "‬", "‬‬א", "a­א­b",
            "­", "­א", "א­", "a‫‬א",
            "⁦א⁩a", "⁧a⁩א", "⁨אa⁩b", "⁨aא⁩",
            "⁩א", "⁦⁦א", "a⁧א\nב⁩b",
            "א (a) b", "a (א) 1", "א(a[b)c]", "a(א[ב)c]",
            "א〈a〉", "א〈a〉", "א(à)̀",
            "ا 1.2 ١,٢ %3 $4 -5 +6",
            "12:30 א 1/2", "ا123", "ا١٢٫٣",
            "a \tא \t b  ", "א\tב", "א ⁦ ⁩ ",
            "\uD800", "\uDC00\uD800", "𐠀a", "a𐠀א", "א􏿿",
            "א\uD800", "😀א",
            "‏", "‎א", "؜1", "‏1 2",
            "יִﭐ ﻿̀", "א͸׿a", "⃀⃏1",
            "א\u0000\u001F\u007F", "a\u0001א",
            repeat("‫", 130) + "a" + repeat("‬", 130) + "b",
            repeat("‪", 61) + "א" + repeat("‫", 4) + "x",
            repeat("⁧", 126) + "a⁩b", repeat("⁦‫", 70) + "z",
            "א" + repeat("(", 70) + "a" + repeat(")", 70),
            "א" + repeat("(a", 63) + repeat(")", 63) + "(b)",
            "א" + repeat("(a", 64) + repeat(")", 64) + "(b)",
            "a" + repeat("(א", 62) + repeat(")", 62) + "(ב)",
            // No bracket-stack limit: deep nests and many open brackets.
            "ב" + repeat("(", 128) + "א" + repeat(")", 128) + "b",
            "ב" + repeat("(", 300) + "א" + repeat(")", 300) + "b",
            "ב" + repeat("(", 130) + "ב[א]b",
            "ב" + repeat("(", 64) + "[א]ב[א]b",
            "א" + repeat("\n", 3) + "a" + repeat(" ", 2) + "١",
            "١\nا\n", "⁧\nא", "‮\nאa", "‫a\nb‬c",
            // Context across a paragraph separator.
            "א a\n1", "a א\n1", "a ا\n1", "א a\n!b", "a א\n!b",
            "a א\n!ב", "א a\n1 ב", "a א !\nב", "א\n\n1",
            "ا\n\n1", "a⁧א\n1", "א⁦a\n1", "א a\r\n1", "א a\n1\n2",
            "א a\ǹ", "a א\ǹa", "ا a\n1", "a 1\n١", "1\n2",
            "א‪a\n1", "א‪a‬\n1", "a‫א\n1", "א\n1ב",
            "ا\n1א", "אa\n%1", "aא\n%1", "אa\n1%", "aא\n,1",
            "א (a\n) b", "a (א\n) ב", "א̀\ǹ", "a­\n1", "א­\n1",
            "א\ǹ", "א\ǹ1", "א\n!1", "א\n!١", "aא\n!1",
            "א ­̀", "א 𝅧", "א 𝅧1",
            "א ­1", "א\n­!١a‬", "א\n‫‬!١a",
            "א\n!١a‬", "א\n1‪", "⁨‪ !",
            // Paired brackets after a paragraph separator.
            "א 〈a〉", "a א〈a〉", "א a〈ב〉",
            "a א 〈a〉", "א a ב〈a〉",
            // The direction of texts with paragraphs and explicit codes.
            "א ‪", "א ⁧", "א ⁩", "⁨ א",
            "⁨ !", "⁨! א", "⁨! a", "⁨ ‪",
            "⁨ ‫", "⁨ !‪", "⁨ !‫", "א⁨ ב",
            "א⁨⁩ ב", "א ‮a‬!", "א ‮a‬",
            "‬", "‫", "‪a‬",
            // Isolate controls stay neutral under an override.
            "‭‫א‬⁩‫ב‬‬",
            "‭‫א‬⁦⁩‫ב‬‬",
            "‭‫א‬⁦!⁩‫ב‬‬",
            // Canonically equivalent angle brackets.
            "ב〈〉א〉b", "ב〈!〉א〉b",
            "ב〈!〉א〉b", "ב〈!〉א〉b",
            "ב〈!〉א〉b", "ב〈!〉א〉b",
            "ב〈!〉א〉א〉b", "ב〈(〉א〉b",
            "ב〈〈!〉א〉א〉b", "ב〈א〉א〉b",
            "ב[(]א)b",
            // A nonspacing mark after a resolved bracket.
            "a(b)̱", "a(b)̱א", "a(b)̱!", "א(ב)̱",
            "א(ב)̱a", "א(ב)̱ג", "א(ב)­̱",
            "a(̲b)̳",
            // Brackets across override boundaries.
            "‪א(ב‬‭)", "‫a(b‬‮)‬",
            "‪‮a‬([א‬‭])‬", "‭(‬‪א)ב",
            "‮(‬‫a)b", "‭‮a‬([‬‪א])ב",
            "‮(a)‬", "‭(א)‬ב",
            // Found in the 10^6 local run: separator parity, number rules
            // across paragraphs, leading marks after W7, pending FSIs.
            ">﹙\u0085‭\u000B㇗א \u000B铕㢥\u0000",
            "é ²‭]0׿紡‪𛲠\u001C",
            "ב٬«٬\u00852,𝟎  1ת\u001F",
            "a٬骴 ב\t\r\u000C\u001F﹙1«0߀⃁",
            "⁨࣌\n𝅧𝅧1\uDC00􌄆蔴",
            "ܐꥤ𐹠/٫ 〉\uD800\"\uDBFF\u0000\r🔦\t١",
            "⁨◔⓮‫༺.\u000C °䪿-!򨛾#᎗⁺",
            "𓚔⁨‫€%\u001C뒘", "א⁨⁨ ב",
            "א⁨  ב", "⁨! ‫", "苷Z⁨\r] \t"
        ));
        for (int index = 0; index < texts.size(); index++) {
            allFlags(vectors, "hand/" + index, texts.get(index));
        }
        // Bidi.reorderVisually with offsets and edge levels.
        reorderCase(vectors, "hand-reorder/0", new byte[] {0, 1, 1, 2, 0}, 0, 5);
        reorderCase(vectors, "hand-reorder/1", new byte[] {9, 1, 2, 3, 2, 1}, 1, 5);
        reorderCase(vectors, "hand-reorder/2", new byte[] {125, 126, 125, 0}, 0, 4);
        reorderCase(vectors, "hand-reorder/3", new byte[] {127, (byte) 128, 3}, 0, 3);
        reorderCase(vectors, "hand-reorder/4", new byte[] {}, 0, 0);
        reorderCase(vectors, "hand-reorder/5", new byte[] {2, 2, 4, 4, 2}, 0, 5);
        reorderCase(vectors, "hand-reorder/6", new byte[] {-1, 1, 0}, 0, 3);
    }

    static void pairs(Vectors vectors) {
        for (int first : ALPHABET) {
            for (int second : ALPHABET) {
                String text = new StringBuilder().appendCodePoint(first).appendCodePoint(second).toString();
                allFlags(vectors, "pairs/" + hex(first) + "-" + hex(second), text);
            }
        }
    }

    static void triples(Vectors vectors) {
        for (int first : ALPHABET) {
            for (int second : ALPHABET) {
                for (int third : ALPHABET) {
                    String text = new StringBuilder().appendCodePoint(first).appendCodePoint(second)
                        .appendCodePoint(third).toString();
                    String id = "triples/" + hex(first) + "-" + hex(second) + "-" + hex(third);
                    text(vectors, id, text, 0);
                    text(vectors, id, text, 3);
                }
            }
        }
    }

    static int pick(SplittableRandom random, int[] values) {
        return values[random.nextInt(values.length)];
    }

    static int randomPoint(SplittableRandom random) {
        int kind = random.nextInt(10);
        if (kind < 7) {
            return pick(random, POOLS[random.nextInt(POOLS.length)]);
        } else if (kind < 9) {
            return random.nextInt(0, 0x10000);
        }
        return random.nextInt(0, 0x110000);
    }

    static int randomFlag(SplittableRandom random) {
        return random.nextInt(10) < 6 ? 0 : random.nextInt(1, 4);
    }

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(0, 33);
            StringBuilder text = new StringBuilder();
            for (int at = 0; at < length; at++) {
                text.appendCodePoint(randomPoint(random));
            }
            text(vectors, "fuzz/" + index, text.toString(), randomFlag(random));
        }
    }

    static final String[] HEBREW_WORDS = {
        "שלום", "עברית", "בְּרֵאשִׁית",
        "א", "דף"
    };
    static final String[] ARABIC_WORDS = {
        "مرحبا", "العربية", "ﻟﻠﺎ",
        "ﷲ", "كَتَبَ", "یک"
    };
    static final String[] LATIN_WORDS = {"PDF", "text", "Oak", "été", "x", "Straße", "中文"};
    static final String[] NUMBERS = {
        "1", "2024", "1,234.56", "12:30", "-5", "+7", "50%", "$20", "€9", "١٢٣",
        "۱۲", "1/2", "3.14", "#4", "١٫٢", "10°"
    };
    static final String[] PUNCTUATION = {
        ".", ",", ":", ";", "!", "?", "\"", "'", "(", ")", "[", "]", "{", "}", "-", "–", "—",
        "«", "»", "،", "؟", "־", "/", "*", "…"
    };
    static final String[] SPACES = {" ", " ", " ", "  ", " ", "\t", "‏", "‎", "­"};

    static void pdfbox(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int words = random.nextInt(1, 9);
            StringBuilder text = new StringBuilder();
            for (int word = 0; word < words; word++) {
                if (word > 0) {
                    text.append(SPACES[random.nextInt(SPACES.length)]);
                }
                if (random.nextInt(5) == 0) {
                    text.append(PUNCTUATION[random.nextInt(PUNCTUATION.length)]);
                }
                String[] source = switch (random.nextInt(4)) {
                    case 0 -> HEBREW_WORDS;
                    case 1 -> ARABIC_WORDS;
                    case 2 -> LATIN_WORDS;
                    default -> NUMBERS;
                };
                text.append(source[random.nextInt(source.length)]);
                if (random.nextInt(3) == 0) {
                    text.append(PUNCTUATION[random.nextInt(PUNCTUATION.length)]);
                }
            }
            if (random.nextInt(4) == 0) {
                text.append(' ');
            }
            text(vectors, "pdfbox/" + index, text.toString(), random.nextInt(10) < 8 ? 0 : 3);
        }
    }

    static void deep(Vectors vectors, SplittableRandom random, int count) {
        int[] controls = {0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0x2066, 0x2067, 0x2068, 0x2069};
        int[] brackets = {0x28, 0x29, 0x5B, 0x5D, 0x2329, 0x3009, 0x3008, 0x232A};
        for (int index = 0; index < count; index++) {
            StringBuilder text = new StringBuilder();
            int segments = random.nextInt(1, 6);
            for (int segment = 0; segment < segments; segment++) {
                switch (random.nextInt(5)) {
                    case 0 -> {
                        int depth = random.nextInt(50, 140);
                        int control = pick(random, controls);
                        for (int at = 0; at < depth; at++) {
                            text.appendCodePoint(random.nextInt(4) == 0 ? pick(random, controls) : control);
                            if (random.nextInt(8) == 0) {
                                text.appendCodePoint(randomPoint(random));
                            }
                        }
                    }
                    case 1 -> {
                        int pairs = random.nextInt(55, 75);
                        for (int at = 0; at < pairs; at++) {
                            text.appendCodePoint(random.nextInt(6) == 0 ? pick(random, brackets) : '(');
                            if (random.nextInt(3) == 0) {
                                text.appendCodePoint(randomPoint(random));
                            }
                        }
                        for (int at = 0; at < pairs; at++) {
                            text.appendCodePoint(random.nextInt(6) == 0 ? pick(random, brackets) : ')');
                        }
                    }
                    case 2 -> text.appendCodePoint(pick(random, POOLS[10]));
                    default -> {
                        int length = random.nextInt(1, 12);
                        for (int at = 0; at < length; at++) {
                            text.appendCodePoint(randomPoint(random));
                        }
                    }
                }
            }
            text(vectors, "deep/" + index, text.toString(), randomFlag(random));
        }
    }

    static void reorderCase(Vectors vectors, String id, byte[] levels, int start, int count) {
        StringBuilder input = new StringBuilder();
        for (byte level : levels) {
            input.append(input.length() == 0 ? "" : ",").append(level);
        }
        input.append(';').append(start).append(';').append(count);
        vectors.run(id, input.toString(), () -> {
            Integer[] objects = new Integer[levels.length];
            for (int index = 0; index < objects.length; index++) {
                objects[index] = index;
            }
            Bidi.reorderVisually(levels, start, objects, start, count);
            StringBuilder out = new StringBuilder();
            for (Integer object : objects) {
                out.append(out.length() == 0 ? "" : ",").append(object);
            }
            return out.toString();
        });
    }

    static void reorder(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(0, 16);
            int top = random.nextInt(4) == 0 ? 127 : random.nextInt(1, 8);
            byte[] levels = new byte[length];
            for (int at = 0; at < length; at++) {
                levels[at] = (byte) random.nextInt(0, top);
            }
            reorderCase(vectors, "reorder/" + index, levels, 0, length);
        }
    }

    /** The contexts whose levels make up a code point's signature; X stands for it. */
    static final String[] CONTEXTS = {
        "X", "X", "X1", "1X1", "١X١", "X1%", "אX", "1,X1", "אXa", "אXא",
        "Xaא", "‫aXa", "Xא", "Xa", "⁧aXa", "אX\tא"
    };
    static final int[] CONTEXT_FLAGS = {0, 1, 3, 3, 3, 2, 2, 3, 0, 2, 2, 2, 0, 3, 2, 2};

    static String signature(int point) {
        String self = new StringBuilder().appendCodePoint(point).toString();
        StringBuilder out = new StringBuilder();
        for (int context = 0; context < CONTEXTS.length; context++) {
            String text = CONTEXTS[context].replace("X", self);
            Bidi bidi = new Bidi(text, FLAGS[CONTEXT_FLAGS[context]]);
            if (context > 0) {
                out.append('/');
            }
            out.append(bidi.getBaseLevel()).append(':').append(levels(bidi, text.length()));
        }
        return out.toString();
    }

    static void classes(Vectors vectors) {
        int start = 0;
        String current = signature(0);
        for (int point = 1; point <= 0x110000; point++) {
            String next = point <= 0x10FFFF ? signature(point) : null;
            if (next == null || !next.equals(current)) {
                String value = current;
                vectors.run("classes/" + hex(start), hex(start) + ".." + hex(point - 1), () -> value);
                start = point;
                current = next;
            }
        }
    }

    /** The blocks where UCD defaults give unassigned code points a class other than L. */
    static final int[][] DEFAULT_BLOCKS = {
        {0x0590, 0x08FF}, {0x2060, 0x206F}, {0xFB1D, 0xFDFF}, {0xFDD0, 0xFDEF}, {0xFE70, 0xFEFF},
        {0xFFF0, 0xFFF8}, {0x10800, 0x10FFF}, {0x1E800, 0x1EFFF}, {0xE0000, 0xE0FFF}
    };

    /**
     * Every code point of DEFAULT_BLOCKS and the one on each side of it, and
     * every plane's xxFFFD..xxFFFF plus the next plane's first code point,
     * with its own signature (one case per code point).
     */
    static void defaults(Vectors vectors) {
        java.util.TreeSet<Integer> points = new java.util.TreeSet<>();
        for (int[] block : DEFAULT_BLOCKS) {
            for (int point = block[0] - 1; point <= block[1] + 1; point++) {
                points.add(point);
            }
        }
        for (int plane = 0; plane <= 0x10; plane++) {
            for (int low = 0xFFFD; low <= 0x10000; low++) {
                int point = (plane << 16) + low;
                if (point <= 0x10FFFF) {
                    points.add(point);
                }
            }
        }
        for (int point : points) {
            vectors.run("defaults/" + hex(point), hex(point), () -> signature(point));
        }
    }

    /**
     * An opening code point X pairs with Y when, in "אXאYa" under an LTR
     * paragraph, Y's level differs from what '!' gets in Y's place; Ys that are
     * not neutral there ("א!אYa" differs from "א!א!a") are skipped.
     */
    static void brackets(Vectors vectors) {
        long pairs = 0;
        int ltr = Bidi.DIRECTION_LEFT_TO_RIGHT;
        int baseline = new Bidi("א!א!a", ltr).getLevelAt(3);
        for (int open = 0; open <= 0x10FFFF; open++) {
            String self = new StringBuilder().appendCodePoint(open).toString();
            String control = "א" + self + "א!a";
            int reference = new Bidi(control, ltr).getLevelAt(control.length() - 2);
            for (int distance = 1; distance <= 3; distance++) {
                int close = open + distance;
                if (close > 0x10FFFF) {
                    break;
                }
                String other = new StringBuilder().appendCodePoint(close).toString();
                String neutral = "א!א" + other + "a";
                if (new Bidi(neutral, ltr).getLevelAt(3) != baseline) {
                    continue;
                }
                String text = "א" + self + "א" + other + "a";
                int level = new Bidi(text, ltr).getLevelAt(text.length() - 1 - other.length());
                if (level != reference) {
                    String id = "brackets/" + hex(open) + "-" + hex(close);
                    vectors.run(id, hex(open) + "," + hex(close), () -> "paired");
                    pairs++;
                }
            }
        }
        long total = pairs;
        vectors.run("brackets/count", "", () -> total);
    }

    /** BidiCharacterTest.txt lines: code points; paragraph direction (0, 1, 2 = auto LTR); ... */
    static void ucd(Vectors vectors, Path file) throws IOException {
        int[] flagIndex = {2, 3, 0};
        try (BufferedReader reader = Files.newBufferedReader(file, StandardCharsets.UTF_8)) {
            String line;
            int number = 0;
            while ((line = reader.readLine()) != null) {
                number++;
                if (line.isEmpty() || line.startsWith("#")) {
                    continue;
                }
                String[] fields = line.split(";");
                StringBuilder text = new StringBuilder();
                for (String point : fields[0].trim().split(" ")) {
                    text.appendCodePoint(Integer.parseInt(point, 16));
                }
                text(vectors, "ucd/" + number, text.toString(), flagIndex[Integer.parseInt(fields[1].trim())]);
            }
        }
    }

    /** Undoes `uXXXX` escapes written with a leading backslash; other text stays. */
    static String unescape(String text) {
        StringBuilder out = new StringBuilder();
        for (int at = 0; at < text.length(); at++) {
            char next = at + 1 < text.length() ? text.charAt(at + 1) : 0;
            if (text.charAt(at) == '\\' && at + 5 < text.length() && next == 'u') {
                out.append((char) Integer.parseInt(text.substring(at + 2, at + 6), 16));
                at += 5;
            } else if (text.charAt(at) == '\\' && next != 0 && "rnt\\\"".indexOf(next) >= 0) {
                out.append(switch (next) {
                    case 'r' -> '\r';
                    case 'n' -> '\n';
                    case 't' -> '\t';
                    default -> next;
                });
                at += 1;
            } else {
                out.append(text.charAt(at));
            }
        }
        return out.toString();
    }

    static String hex(int value) {
        return String.format("%04X", value);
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
