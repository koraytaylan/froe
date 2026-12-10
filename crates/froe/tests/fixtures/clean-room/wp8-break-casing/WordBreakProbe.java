// WP8 probe: the word BreakIterator of the base rules (Locale.ROOT) and of
// Thai (new Locale("th")), what froe's word iterators reproduce.
// Spec: docs/clean-room/spec-java-breakiterator.md.
//
// Public API only (process.md §2.1.5): BreakIterator.getWordInstance,
// setText, next, isBoundary.
//
//   java WordBreakProbe.java hand                     hand-picked strings, both locales
//   java WordBreakProbe.java fuzz LOCALE SEED COUNT   seeded random strings (root | th)
//   java WordBreakProbe.java classes LOCALE           every code point's class signature
//
// A "next" case answers the boundaries next() walks from the start, comma
// separated; an "isBoundary" case (base rules only: froe asks the Thai
// iterator one isBoundary question, which its unit tests pin) answers
// isBoundary(offset) for every offset from 0 to the length, as 0s and 1s,
// on one instance in ascending order.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.text.BreakIterator;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.SplittableRandom;

public class WordBreakProbe {
    static final Locale THAI = Locale.forLanguageTag("th");

    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("WordBreakProbe")) {
            switch (arguments.length == 0 ? "" : arguments[0]) {
                case "hand" -> hand(vectors);
                case "fuzz" -> {
                    String locale = arguments[1];
                    long seed = Long.parseLong(arguments[2]);
                    int count = Integer.parseInt(arguments[3]);
                    vectors.metadata("locale", locale);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "word-mix/SplittableRandom");
                    fuzz(vectors, locale, new SplittableRandom(seed), count);
                }
                case "classes" -> classes(vectors, arguments[1]);
                default -> throw new IllegalArgumentException(
                    "usage: hand | fuzz LOCALE SEED COUNT | classes LOCALE");
            }
        }
    }

    static Locale locale(String name) {
        return switch (name) {
            case "root" -> Locale.ROOT;
            case "th" -> THAI;
            default -> throw new IllegalArgumentException("locale " + name);
        };
    }

    static String next(BreakIterator words, String text) {
        words.setText(text);
        StringBuilder boundaries = new StringBuilder();
        for (int at = words.next(); at != BreakIterator.DONE; at = words.next()) {
            if (boundaries.length() > 0) {
                boundaries.append(',');
            }
            boundaries.append(at);
        }
        return boundaries.toString();
    }

    static String isBoundary(BreakIterator words, String text) {
        words.setText(text);
        StringBuilder answers = new StringBuilder();
        for (int offset = 0; offset <= text.length(); offset++) {
            answers.append(words.isBoundary(offset) ? '1' : '0');
        }
        return answers.toString();
    }

    static void record(Vectors vectors, String locale, String id, String text) {
        BreakIterator words = BreakIterator.getWordInstance(locale(locale));
        vectors.run("next/" + locale + "/" + id, Vectors.escape(text), () -> next(words, text));
        if (locale.equals("root")) {
            vectors.run("isBoundary/" + locale + "/" + id, Vectors.escape(text), () -> isBoundary(words, text));
        }
    }

    static final String[] HAND = {
        "", "a", "hello world", "can't stop", "e.g. 3.14 and 1,000", "a.b,c:d'e", "x_y-z",
        "ΑΣ ΑΣ.", "ΑΣ'Β", "ΑΣ́", "ΑΣ𝐀",
        "ΑΣ­Β", "ΑΣ‍Β", "\ud800Σ", "Σ\udc00",
        "日本語", "カタカナ", "ひらがな", "々々",
        "̀a", "à", "؀a", "\r\n", "a\r\nb", "￿a", "a￿", "1٠๑",
        "ภาษาไทย", "ไทยไทย",
        "กรุงเทพฯ", "ฯลฯ", "ไทยฯลฯ",
        "ไทยฯล", "ไทยฯละ", "ทึฯละ",
        "ฃฯ ฃ", "ฃฯ  ฃ", "ฃๆ ฃ", "ฃฯ­a",
        "ฃฯ­", "‍ฯละ", "̀ฯลฃ", "กกฃ",
        "ภาษาไทยฃ", "̀ฬฬ", "ไทยaไทย",
        "ไทย 1,000 บาท", "๑๒๓", "฿100", "๚๛",
    };

    static void hand(Vectors vectors) {
        for (int index = 0; index < HAND.length; index++) {
            record(vectors, "root", Integer.toString(index), HAND[index]);
            record(vectors, "th", Integer.toString(index), HAND[index]);
        }
    }

    /** Words of the Thai dictionary (every 80th of its word list). */
    static final String[] THAI_WORDS = {
        "\u0e01", "\u0e01\u0e16\u0e34\u0e01\u0e32\u0e08\u0e32\u0e23\u0e22\u0e4c",
        "\u0e01\u0e23\u0e21\u0e27\u0e31\u0e07", "\u0e01\u0e23\u0e23\u0e41\u0e17\u0e23\u0e01",
        "\u0e01\u0e23\u0e30\u0e08\u0e32\u0e22", "\u0e01\u0e23\u0e30\u0e14\u0e27\u0e19",
        "\u0e01\u0e23\u0e30\u0e15\u0e31\u0e01",
        "\u0e01\u0e23\u0e30\u0e17\u0e38\u0e48\u0e21\u0e2a\u0e32\u0e23",
        "\u0e01\u0e23\u0e30\u0e1b\u0e4b\u0e2d\u0e2b\u0e25\u0e2d",
        "\u0e01\u0e23\u0e30\u0e25\u0e32\u0e01\u0e32\u0e23",
        "\u0e01\u0e23\u0e30\u0e2b\u0e21\u0e48\u0e32",
        "\u0e01\u0e23\u0e30\u0e40\u0e0b\u0e49\u0e32\u0e01\u0e23\u0e30\u0e0b\u0e35\u0e49",
        "\u0e01\u0e23\u0e30\u0e40\u0e2b\u0e27\u0e48\u0e32",
        "\u0e01\u0e23\u0e30\u0e42\u0e14\u0e07\u0e04\u0e32\u0e07",
        "\u0e01\u0e23\u0e34\u0e22\u0e32\u0e27\u0e34\u0e40\u0e28\u0e29\u0e13\u0e32\u0e19\u0e38\u0e1b\u0e23\u0e30\u0e42\u0e22\u0e04",
        "\u0e01\u0e24\u0e14\u0e32\u0e2d\u0e31\u0e0d\u0e0a\u0e25\u0e35",
        "\u0e01\u0e25\u0e31\u0e21\u0e1e\u0e31\u0e01",
        "\u0e01\u0e25\u0e48\u0e2d\u0e21\u0e17\u0e49\u0e2d\u0e07",
        "\u0e01\u0e27\u0e35\u0e19\u0e34\u0e1e\u0e19\u0e18\u0e4c",
        "\u0e01\u0e2d\u0e25\u0e4c\u0e1f",
        "\u0e01\u0e30\u0e1b\u0e23\u0e34\u0e14\u0e01\u0e30\u0e1b\u0e23\u0e2d\u0e22",
        "\u0e01\u0e30\u0e2b\u0e25\u0e35\u0e48", "\u0e01\u0e30\u0e44\u0e14",
        "\u0e01\u0e31\u0e19\u0e20\u0e31\u0e22",
        "\u0e01\u0e31\u0e27\u0e25\u0e32\u0e25\u0e31\u0e21\u0e40\u0e1b\u0e2d\u0e23\u0e4c",
        "\u0e01\u0e32\u0e21\u0e23\u0e32\u0e04", "\u0e01\u0e32\u0e28\u0e34\u0e01",
        "\u0e01\u0e33\u0e1e\u0e14", "\u0e01\u0e33\u0e44\u0e25\u0e04\u0e39\u0e48\u0e1c\u0e35",
        "\u0e01\u0e34\u0e19\u0e40\u0e21\u0e37\u0e2d\u0e07",
        "\u0e01\u0e38\u0e01\u0e01\u0e31\u0e01",
        "\u0e01\u0e38\u0e25\u0e2a\u0e31\u0e21\u0e1e\u0e31\u0e19\u0e18\u0e4c",
        "\u0e01\u0e40\u0e23\u0e19\u0e17\u0e23\u0e4c",
        "\u0e01\u0e49\u0e32\u0e19\u0e1e\u0e23\u0e49\u0e32\u0e27",
        "\u0e02\u0e19\u0e2a\u0e31\u0e15\u0e27\u0e4c",
        "\u0e02\u0e22\u0e30\u0e41\u0e02\u0e22\u0e07",
        "\u0e02\u0e27\u0e31\u0e0d\u0e2b\u0e19\u0e35", "\u0e02\u0e2d\u0e07\u0e49\u0e32\u0e27",
        "\u0e02\u0e31\u0e14\u0e22\u0e2d\u0e01", "\u0e02\u0e32\u0e14\u0e15\u0e2d\u0e19",
        "\u0e02\u0e35\u0e49\u0e01\u0e1a", "\u0e02\u0e35\u0e49\u0e44\u0e16",
        "\u0e02\u0e48\u0e21", "\u0e02\u0e49\u0e32\u0e07\u0e25\u0e32\u0e22",
        "\u0e02\u0e49\u0e32\u0e27\u0e40\u0e1a\u0e37\u0e2d", "\u0e04\u0e14",
        "\u0e04\u0e23\u0e23\u0e20\u0e21\u0e25",
        "\u0e04\u0e23\u0e36\u0e48\u0e07\u0e0a\u0e32\u0e15\u0e34", "\u0e04\u0e25\u0e31\u0e01",
        "\u0e04\u0e27\u0e1a", "\u0e04\u0e2d\u0e19\u0e01\u0e23\u0e35\u0e15",
        "\u0e04\u0e31\u0e07\u0e44\u0e04\u0e22", "\u0e04\u0e32\u0e16\u0e32",
        "\u0e04\u0e33\u0e23\u0e19", "\u0e04\u0e38\u0e01\u0e1e\u0e32\u0e17\u0e22\u0e4c",
        "\u0e04\u0e39\u0e48\u0e02\u0e32",
        "\u0e04\u0e48\u0e32\u0e24\u0e0a\u0e32\u0e18\u0e23\u0e23\u0e21\u0e40\u0e19\u0e35\u0e22\u0e21",
        "\u0e07\u0e27\u0e07", "\u0e07\u0e39\u0e40\u0e21\u0e35\u0e22",
        "\u0e08\u0e15\u0e38\u0e23\u0e1e\u0e34\u0e18", "\u0e08\u0e23\u0e30\u0e1a\u0e35",
        "\u0e08\u0e2d\u0e21\u0e02\u0e27\u0e31\u0e0d",
        "\u0e08\u0e31\u0e07\u0e2b\u0e19\u0e49\u0e32", "\u0e08\u0e31\u0e1a\u0e15\u0e32",
        "\u0e08\u0e32\u0e23", "\u0e08\u0e33\u0e40\u0e08",
        "\u0e08\u0e34\u0e49\u0e07\u0e40\u0e2b\u0e25\u0e19",
        "\u0e08\u0e38\u0e14\u0e40\u0e2b\u0e35\u0e48\u0e22\u0e27\u0e40\u0e09\u0e32",
        "\u0e08\u0e48\u0e2d", "\u0e09\u0e1a\u0e1a",
        "\u0e09\u0e31\u0e19\u0e17\u0e32\u0e04\u0e15\u0e34", "\u0e0a\u0e01",
        "\u0e0a\u0e23\u0e2d\u0e38\u0e48\u0e21", "\u0e0a\u0e27\u0e32\u0e25",
        "\u0e0a\u0e31\u0e01\u0e04\u0e23\u0e32\u0e21",
        "\u0e0a\u0e32\u0e14\u0e2b\u0e23\u0e04\u0e38\u0e13",
        "\u0e0a\u0e33\u0e40\u0e19\u0e35\u0e22\u0e19",
        "\u0e0a\u0e35\u0e27\u0e32\u0e25\u0e31\u0e22", "\u0e0a\u0e38\u0e48\u0e22\u0e46",
        "\u0e0a\u0e49\u0e32\u0e07\u0e15\u0e48\u0e2d", "\u0e0b\u0e31\u0e07\u0e41\u0e0b\u0e27",
        "\u0e0b\u0e36\u0e21\u0e17\u0e23\u0e32\u0e1a",
        "\u0e0b\u0e49\u0e33\u0e23\u0e49\u0e32\u0e22", "\u0e14\u0e23\u0e32\u0e1f\u0e15\u0e4c",
        "\u0e14\u0e2d\u0e25\u0e25\u0e32\u0e23\u0e4c", "\u0e14\u0e32\u0e25\u0e38\u0e0a",
        "\u0e14\u0e34\u0e19\u0e41\u0e14\u0e07", "\u0e14\u0e38\u0e08",
        "\u0e14\u0e48\u0e32\u0e07\u0e1e\u0e23\u0e49\u0e2d\u0e22", "\u0e15\u0e07",
        "\u0e15\u0e23\u0e30\u0e25\u0e32\u0e01\u0e32\u0e23",
        "\u0e15\u0e23\u0e35\u0e18\u0e32\u0e23\u0e17\u0e34\u0e1e\u0e22\u0e4c",
        "\u0e15\u0e25\u0e01\u0e42\u0e1b\u0e01\u0e2e\u0e32",
        "\u0e15\u0e30\u0e01\u0e38\u0e22\u0e15\u0e30\u0e01\u0e32\u0e22",
        "\u0e15\u0e30\u0e23\u0e32\u0e07", "\u0e15\u0e30\u0e42\u0e01",
        "\u0e15\u0e31\u0e19\u0e40\u0e2b\u0e34\u0e21",
        "\u0e15\u0e31\u0e4b\u0e27\u0e2a\u0e31\u0e0d\u0e0d\u0e32\u0e43\u0e0a\u0e49\u0e40\u0e07\u0e34\u0e19",
        "\u0e15\u0e32\u0e21\u0e30\u0e41\u0e19",
        "\u0e15\u0e33\u0e23\u0e27\u0e08\u0e19\u0e04\u0e23\u0e1a\u0e32\u0e25",
        "\u0e15\u0e34\u0e25", "\u0e15\u0e35\u0e48\u0e1b\u0e49\u0e32\u0e1a",
        "\u0e15\u0e38\u0e4a\u0e01\u0e15\u0e32\u0e25\u0e49\u0e21\u0e25\u0e38\u0e01",
        "\u0e15\u0e49\u0e19\u0e04\u0e34\u0e14", "\u0e16\u0e01\u0e40\u0e02\u0e21\u0e23",
        "\u0e16\u0e2d\u0e19", "\u0e16\u0e35\u0e1a",
        "\u0e16\u0e39\u0e01\u0e2a\u0e48\u0e27\u0e19",
        "\u0e17\u0e19\u0e15\u0e01\u0e32\u0e29\u0e10\u0e4c", "\u0e17\u0e23\u0e2d\u0e36\u0e07",
        "\u0e17\u0e27\u0e34", "\u0e17\u0e2d\u0e07\u0e2b\u0e22\u0e2d\u0e14",
        "\u0e17\u0e30\u0e25\u0e2d\u0e01", "\u0e17\u0e31\u0e14\u0e17\u0e32",
        "\u0e17\u0e31\u0e49\u0e07\u0e2a\u0e34\u0e49\u0e19", "\u0e17\u0e33\u0e19\u0e32\u0e22",
        "\u0e17\u0e34\u0e21\u0e14\u0e32\u0e1a", "\u0e17\u0e36\u0e49\u0e07",
        "\u0e17\u0e38\u0e23\u0e32\u0e18\u0e27\u0e32",
        "\u0e17\u0e48\u0e32\u0e40\u0e23\u0e37\u0e2d", "\u0e18\u0e07\u0e0a\u0e32\u0e22",
        "\u0e18\u0e23\u0e23\u0e21\u0e08\u0e23\u0e13\u0e30",
        "\u0e18\u0e31\u0e0d\u0e40\u0e02\u0e15", "\u0e19\u0e01\u0e04\u0e38\u0e48\u0e21",
        "\u0e19\u0e20\u0e27\u0e34\u0e16\u0e35", "\u0e19\u0e25\u0e32\u0e0f",
        "\u0e19\u0e2d\u0e19\u0e40\u0e27\u0e23", "\u0e19\u0e31\u0e22\u0e19\u0e4c\u0e15\u0e32",
        "\u0e19\u0e32\u0e07\u0e23\u0e21", "\u0e19\u0e32\u0e22\u0e40\u0e07\u0e34\u0e19",
        "\u0e19\u0e34\u0e15\u0e34\u0e01\u0e23\u0e13\u0e4c", "\u0e19\u0e34\u0e23\u0e32\u0e28",
        "\u0e19\u0e35\u0e23\u0e08\u0e23", "\u0e19\u0e49\u0e33\u0e01\u0e30\u0e17\u0e34",
        "\u0e19\u0e49\u0e33\u0e22\u0e32\u0e40\u0e04\u0e21\u0e35",
        "\u0e1a\u0e17\u0e01\u0e33\u0e2b\u0e19\u0e14\u0e42\u0e17\u0e29",
        "\u0e1a\u0e23\u0e23\u0e1e\u0e0a\u0e32", "\u0e1a\u0e23\u0e34\u0e21\u0e32\u0e2a",
        "\u0e1a\u0e31\u0e07\u0e04\u0e19\u0e40\u0e1a\u0e32", "\u0e1a\u0e31\u0e14\u0e1a\u0e07",
        "\u0e1a\u0e32\u0e07\u0e01\u0e2d\u0e01\u0e19\u0e49\u0e2d\u0e22",
        "\u0e1a\u0e32\u0e19\u0e40\u0e01\u0e25\u0e47\u0e14",
        "\u0e1a\u0e34\u0e15\u0e38\u0e25\u0e32\u0e19\u0e35",
        "\u0e1a\u0e38\u0e19\u0e19\u0e32\u0e04",
        "\u0e1a\u0e38\u0e42\u0e23\u0e17\u0e31\u0e48\u0e07",
        "\u0e1a\u0e49\u0e2d\u0e07\u0e15\u0e37\u0e49\u0e19",
        "\u0e1b\u0e0f\u0e34\u0e1b\u0e31\u0e01\u0e29\u0e4c",
        "\u0e1b\u0e21\u0e40\u0e14\u0e48\u0e19",
        "\u0e1b\u0e23\u0e30\u0e04\u0e33\u0e44\u0e01\u0e48",
        "\u0e1b\u0e23\u0e30\u0e14\u0e27\u0e19", "\u0e1b\u0e23\u0e30\u0e17\u0e34\u0e48\u0e19",
        "\u0e1b\u0e23\u0e30\u0e25\u0e2d\u0e07", "\u0e1b\u0e23\u0e30\u0e2b\u0e32\u0e13",
        "\u0e1b\u0e23\u0e30\u0e42\u0e23\u0e2b\u0e34\u0e15",
        "\u0e1b\u0e23\u0e32\u0e28\u0e23\u0e31\u0e22", "\u0e1b\u0e23\u0e34\u0e42\u0e20\u0e04",
        "\u0e1b\u0e25\u0e2d\u0e14\u0e20\u0e31\u0e22",
        "\u0e1b\u0e25\u0e38\u0e01\u0e23\u0e30\u0e14\u0e21",
        "\u0e1b\u0e2d\u0e14\u0e1a\u0e27\u0e21", "\u0e1b\u0e31\u0e07\u0e2a\u0e38\u0e4c",
        "\u0e1b\u0e31\u0e15\u0e15\u0e32\u0e40\u0e27\u0e35\u0e22",
        "\u0e1b\u0e32\u0e01\u0e08\u0e2d\u0e1a", "\u0e1b\u0e32\u0e14\u0e2b\u0e32\u0e27",
        "\u0e1b\u0e34\u0e15\u0e38\u0e06\u0e32\u0e15", "\u0e1b\u0e38\u0e01\u0e1b\u0e38\u0e22",
        "\u0e1b\u0e39\u0e19\u0e40\u0e1e\u0e0a\u0e23",
        "\u0e1b\u0e49\u0e32\u0e07\u0e1b\u0e48\u0e32", "\u0e1c\u0e25\u0e01",
        "\u0e1c\u0e31\u0e01\u0e02\u0e35\u0e49\u0e02\u0e27\u0e07",
        "\u0e1c\u0e32\u0e22\u0e1c\u0e31\u0e07", "\u0e1c\u0e38\u0e14\u0e1c\u0e32\u0e14",
        "\u0e1c\u0e48\u0e32\u0e2b\u0e21\u0e32\u0e01", "\u0e1d\u0e31\u0e19",
        "\u0e1d\u0e48\u0e32\u0e22\u0e0b\u0e49\u0e32\u0e22", "\u0e1e\u0e19\u0e2d\u0e07",
        "\u0e1e\u0e22\u0e38\u0e2b\u0e1a\u0e32\u0e15\u0e23\u0e32",
        "\u0e1e\u0e23\u0e2b\u0e21\u0e32\u0e13\u0e11\u0e4c",
        "\u0e1e\u0e23\u0e30\u0e42\u0e02\u0e19\u0e07",
        "\u0e1e\u0e23\u0e49\u0e2d\u0e21\u0e2b\u0e19\u0e49\u0e32",
        "\u0e1e\u0e25\u0e31\u0e49\u0e07", "\u0e1e\u0e2a\u0e38\u0e18\u0e32",
        "\u0e1e\u0e30\u0e40\u0e22\u0e34\u0e1a\u0e1e\u0e30\u0e22\u0e32\u0e1a",
        "\u0e1e\u0e31\u0e19\u0e25\u0e32\u0e22",
        "\u0e1e\u0e32\u0e2a\u0e1b\u0e2d\u0e23\u0e4c\u0e15",
        "\u0e1e\u0e34\u0e18\u0e35\u0e01\u0e32\u0e23",
        "\u0e1e\u0e34\u0e25\u0e36\u0e01\u0e1e\u0e34\u0e25\u0e31\u0e48\u0e19",
        "\u0e1e\u0e37\u0e49\u0e19\u0e40\u0e14\u0e34\u0e21", "\u0e1e\u0e48\u0e2d",
        "\u0e1f\u0e31\u0e19\u0e1d\u0e48\u0e32", "\u0e1f\u0e49\u0e2d\u0e41\u0e1f\u0e49",
        "\u0e20\u0e31\u0e04", "\u0e20\u0e32\u0e22\u0e2b\u0e19\u0e49\u0e32",
        "\u0e20\u0e38\u0e02\u0e31\u0e19", "\u0e20\u0e39\u0e27\u0e44\u0e19\u0e22",
        "\u0e21\u0e18\u0e38\u0e1b", "\u0e21\u0e23\u0e27", "\u0e21\u0e2b\u0e23\u0e23\u0e06",
        "\u0e21\u0e2b\u0e34\u0e28\u0e27\u0e23", "\u0e21\u0e30\u0e15\u0e39\u0e21",
        "\u0e21\u0e30\u0e44\u0e1f\u0e40\u0e14\u0e37\u0e2d\u0e19\u0e2b\u0e49\u0e32",
        "\u0e21\u0e31\u0e15\u0e16\u0e01", "\u0e21\u0e32\u0e13\u0e1e",
        "\u0e21\u0e32\u0e23\u0e2a\u0e31\u0e07\u0e04\u0e21",
        "\u0e21\u0e34\u0e19\u0e48\u0e32\u0e40\u0e25\u0e48\u0e32",
        "\u0e21\u0e37\u0e2d\u0e2a\u0e35",
        "\u0e21\u0e38\u0e21\u0e15\u0e01\u0e01\u0e23\u0e30\u0e17\u0e1a",
        "\u0e21\u0e40\u0e2b\u0e22\u0e07\u0e04\u0e4c", "\u0e22\u0e01\u0e17\u0e23\u0e07",
        "\u0e22\u0e30\u0e22\u0e31\u0e1a", "\u0e22\u0e32\u0e07\u0e19\u0e48\u0e2d\u0e07",
        "\u0e22\u0e34\u0e19", "\u0e22\u0e37\u0e49\u0e2d", "\u0e22\u0e39",
        "\u0e23\u0e01\u0e0a\u0e31\u0e0f", "\u0e23\u0e27\u0e1a\u0e23\u0e27\u0e21",
        "\u0e23\u0e30\u0e14\u0e39", "\u0e23\u0e30\u0e27\u0e31\u0e07",
        "\u0e23\u0e30\u0e41\u0e2b\u0e07",
        "\u0e23\u0e31\u0e10\u0e1b\u0e23\u0e30\u0e28\u0e32\u0e2a\u0e19\u0e28\u0e32\u0e2a\u0e15\u0e23\u0e4c",
        "\u0e23\u0e31\u0e49\u0e27\u0e44\u0e01\u0e48",
        "\u0e23\u0e32\u0e0a\u0e31\u0e19\u0e22\u0e4c", "\u0e23\u0e32\u0e40\u0e23\u0e34\u0e14",
        "\u0e23\u0e35\u0e48", "\u0e23\u0e39\u0e1b", "\u0e23\u0e48\u0e32",
        "\u0e24\u0e17\u0e18\u0e32", "\u0e25\u0e1a",
        "\u0e25\u0e2d\u0e14\u0e0a\u0e48\u0e2d\u0e07", "\u0e25\u0e30\u0e2b\u0e25\u0e31\u0e14",
        "\u0e25\u0e31\u0e0a\u0e0a\u0e35", "\u0e25\u0e32\u0e14\u0e1e\u0e23\u0e49\u0e32\u0e27",
        "\u0e25\u0e33\u0e21\u0e32\u0e1a", "\u0e25\u0e34\u0e2a\u0e0b\u0e34\u0e48\u0e07",
        "\u0e25\u0e38\u0e22", "\u0e25\u0e39\u0e01\u0e1b\u0e23\u0e32\u0e22",
        "\u0e25\u0e39\u0e01\u0e41\u0e1d\u0e14", "\u0e25\u0e49\u0e19\u0e2b\u0e25\u0e32\u0e21",
        "\u0e27\u0e08\u0e19\u0e30", "\u0e27\u0e23\u0e23\u0e13\u0e04\u0e14\u0e35",
        "\u0e27\u0e31\u0e07\u0e2b\u0e19\u0e49\u0e32",
        "\u0e27\u0e31\u0e19\u0e17\u0e22\u0e2b\u0e31\u0e15\u0e16\u0e4c",
        "\u0e27\u0e32\u0e13\u0e34\u0e0a\u0e01\u0e30",
        "\u0e27\u0e32\u0e2a\u0e38\u0e01\u0e23\u0e35", "\u0e27\u0e34\u0e0a\u0e32\u0e42\u0e17",
        "\u0e27\u0e34\u0e1b\u0e23\u0e30\u0e25\u0e32\u0e1b",
        "\u0e27\u0e34\u0e27\u0e32\u0e2b\u0e30", "\u0e27\u0e34\u0e40\u0e20\u0e17\u0e01\u0e4c",
        "\u0e27\u0e39\u0e49", "\u0e28\u0e21",
        "\u0e28\u0e31\u0e01\u0e14\u0e34\u0e4c\u0e28\u0e23\u0e35",
        "\u0e28\u0e32\u0e25\u0e42\u0e25\u0e01", "\u0e28\u0e38\u0e01\u0e23\u0e4c",
        "\u0e2a\u0e02\u0e34", "\u0e2a\u0e16\u0e32\u0e19", "\u0e2a\u0e19\u0e40\u0e14\u0e01",
        "\u0e2a\u0e21\u0e1e\u0e31\u0e15\u0e2a\u0e23",
        "\u0e2a\u0e21\u0e38\u0e08\u0e08\u0e31\u0e22", "\u0e2a\u0e23\u0e1a\u0e31\u0e1a",
        "\u0e2a\u0e23\u0e49\u0e2d\u0e22\u0e19\u0e49\u0e33\u0e1c\u0e36\u0e49\u0e07",
        "\u0e2a\u0e27\u0e22\u0e21\u0e1e\u0e23",
        "\u0e2a\u0e2d\u0e07\u0e08\u0e34\u0e15\u0e2a\u0e2d\u0e07\u0e43\u0e08",
        "\u0e2a\u0e30\u0e1a\u0e31\u0e49\u0e19",
        "\u0e2a\u0e31\u0e01\u0e01\u0e31\u0e08\u0e08\u0e30",
        "\u0e2a\u0e31\u0e07\u0e27\u0e32\u0e2a", "\u0e2a\u0e31\u0e15\u0e16\u0e34",
        "\u0e2a\u0e31\u0e1a\u0e1b\u0e30\u0e23\u0e14",
        "\u0e2a\u0e31\u0e21\u0e24\u0e17\u0e18\u0e34\u0e28\u0e01", "\u0e2a\u0e32\u0e1a",
        "\u0e2a\u0e32\u0e22\u0e22\u0e39", "\u0e2a\u0e32\u0e25\u0e30\u0e27\u0e19",
        "\u0e2a\u0e33\u0e2a\u0e32", "\u0e2a\u0e34\u0e19\u0e04\u0e49\u0e32", "\u0e2a\u0e35",
        "\u0e2a\u0e38\u0e01\u0e23", "\u0e2a\u0e38\u0e15\u0e15\u0e30",
        "\u0e2a\u0e38\u0e23\u0e34\u0e19\u0e17\u0e23\u0e32\u0e2b\u0e39",
        "\u0e2a\u0e39\u0e1a\u0e40\u0e25\u0e37\u0e2d\u0e14\u0e2a\u0e39\u0e1a\u0e40\u0e19\u0e37\u0e49\u0e2d",
        "\u0e2a\u0e48\u0e32\u0e44\u0e02\u0e49", "\u0e2b\u0e0d\u0e34\u0e07",
        "\u0e2b\u0e19\u0e31\u0e07\u0e43\u0e2b\u0e0d\u0e48",
        "\u0e2b\u0e19\u0e49\u0e32\u0e02\u0e49\u0e32\u0e27\u0e15\u0e31\u0e07",
        "\u0e2b\u0e21\u0e14\u0e44\u0e2a\u0e49\u0e2b\u0e21\u0e14\u0e1e\u0e38\u0e07",
        "\u0e2b\u0e21\u0e32\u0e22\u0e02\u0e31\u0e07",
        "\u0e2b\u0e21\u0e49\u0e2d\u0e41\u0e01\u0e07", "\u0e2b\u0e22\u0e48\u0e07",
        "\u0e2b\u0e25\u0e1a\u0e2b\u0e25\u0e31\u0e07\u0e04\u0e32", "\u0e2b\u0e25\u0e35\u0e01",
        "\u0e2b\u0e27\u0e39\u0e14", "\u0e2b\u0e31\u0e15\u0e16\u0e32\u0e20\u0e23\u0e13\u0e4c",
        "\u0e2b\u0e31\u0e27\u0e2a\u0e39\u0e07", "\u0e2b\u0e32\u0e07\u0e01\u0e34\u0e48\u0e27",
        "\u0e2b\u0e33", "\u0e2b\u0e36\u0e48\u0e07\u0e46", "\u0e2b\u0e48\u0e32\u0e07",
        "\u0e2d\u0e07\u0e04\u0e21\u0e19\u0e15\u0e23\u0e35",
        "\u0e2d\u0e18\u0e34\u0e01\u0e2a\u0e38\u0e23\u0e17\u0e34\u0e19",
        "\u0e2d\u0e19\u0e38\u0e04\u0e32\u0e21\u0e34\u0e01",
        "\u0e2d\u0e1b\u0e23\u0e30\u0e21\u0e32\u0e17", "\u0e2d\u0e21\u0e04\u0e27\u0e32\u0e21",
        "\u0e2d\u0e23\u0e23\u0e08\u0e19\u0e4c", "\u0e2d\u0e27\u0e14\u0e14\u0e35",
        "\u0e2d\u0e2d\u0e01\u0e07\u0e32\u0e19",
        "\u0e2d\u0e30\u0e25\u0e39\u0e21\u0e34\u0e40\u0e19\u0e35\u0e22\u0e21",
        "\u0e2d\u0e31\u0e07\u0e2a\u0e20\u0e32\u0e23\u0e30",
        "\u0e2d\u0e31\u0e15\u0e15\u0e32\u0e18\u0e34\u0e1b\u0e44\u0e15\u0e22",
        "\u0e2d\u0e31\u0e1b\u0e0f\u0e34\u0e06\u0e30",
        "\u0e2d\u0e31\u0e49\u0e19\u0e15\u0e39\u0e49", "\u0e2d\u0e32\u0e14\u0e38\u0e23",
        "\u0e2d\u0e32\u0e22\u0e19", "\u0e2d\u0e32\u0e28\u0e31\u0e22\u0e17\u0e35\u0e48",
        "\u0e2d\u0e33\u0e23\u0e38\u0e07", "\u0e2d\u0e34\u0e29\u0e0f\u0e4c",
        "\u0e2d\u0e35\u0e40\u0e2b\u0e47\u0e19", "\u0e2d\u0e38\u0e13\u0e32\u0e42\u0e25\u0e21",
        "\u0e2d\u0e38\u0e1a\u0e31\u0e15\u0e34", "\u0e2d\u0e38\u0e22\u0e22\u0e32\u0e19",
        "\u0e2d\u0e39\u0e48\u0e19\u0e49\u0e33", "\u0e2d\u0e49\u0e2d\u0e21\u0e2d\u0e01",
        "\u0e2e\u0e36\u0e22\u0e46", "\u0e40\u0e01\u0e25\u0e35\u0e22\u0e07",
        "\u0e40\u0e01\u0e30\u0e01\u0e30", "\u0e40\u0e01\u0e37\u0e49\u0e2d\u0e01\u0e39\u0e25",
        "\u0e40\u0e02\u0e22", "\u0e40\u0e02\u0e47\u0e21\u0e01\u0e25\u0e31\u0e14",
        "\u0e40\u0e02\u0e49\u0e32\u0e40\u0e01\u0e35\u0e22",
        "\u0e40\u0e04\u0e23\u0e37\u0e48\u0e2d\u0e07\u0e17\u0e2d\u0e07",
        "\u0e40\u0e04\u0e2b\u0e40\u0e28\u0e23\u0e29\u0e10\u0e28\u0e32\u0e2a\u0e15\u0e23\u0e4c",
        "\u0e40\u0e07\u0e34\u0e19\u0e40\u0e22\u0e2d\u0e23\u0e21\u0e31\u0e19",
        "\u0e40\u0e08\u0e32\u0e30\u0e08\u0e21\u0e39\u0e01",
        "\u0e40\u0e08\u0e49\u0e32\u0e1a\u0e38\u0e0d\u0e19\u0e32\u0e22\u0e04\u0e38\u0e13",
        "\u0e40\u0e09\u0e25\u0e35\u0e48\u0e22\u0e07", "\u0e40\u0e0a\u0e34\u0e14\u0e0a\u0e39",
        "\u0e40\u0e0b\u0e25\u0e25\u0e4c", "\u0e40\u0e14\u0e34\u0e19\u0e2b\u0e19",
        "\u0e40\u0e15\u0e23\u0e19", "\u0e40\u0e15\u0e47\u0e21\u0e41\u0e01\u0e19",
        "\u0e40\u0e16\u0e32\u0e30", "\u0e40\u0e17\u0e27\u0e27\u0e32\u0e08\u0e34\u0e01\u0e30",
        "\u0e40\u0e17\u0e35\u0e48\u0e22\u0e07\u0e18\u0e23\u0e23\u0e21",
        "\u0e40\u0e19\u0e34\u0e19", "\u0e40\u0e1a\u0e0d\u0e08\u0e27\u0e23\u0e23\u0e13",
        "\u0e40\u0e1a\u0e35\u0e49\u0e22\u0e1a\u0e33\u0e19\u0e32\u0e0d",
        "\u0e40\u0e1b\u0e25\u0e0d\u0e27\u0e19", "\u0e40\u0e1b\u0e37\u0e2d\u0e01\u0e15\u0e21",
        "\u0e40\u0e1b\u0e4b\u0e32", "\u0e40\u0e1e\u0e0a\u0e23\u0e14\u0e32",
        "\u0e40\u0e1e\u0e2d\u0e34\u0e0d", "\u0e40\u0e1f\u0e47\u0e14",
        "\u0e40\u0e21\u0e32\u0e23\u0e35", "\u0e40\u0e22\u0e34\u0e1a\u0e22\u0e32\u0e1a",
        "\u0e40\u0e23\u0e32\u0e30", "\u0e40\u0e23\u0e37\u0e49\u0e2d\u0e07",
        "\u0e40\u0e25\u0e30\u0e40\u0e17\u0e30", "\u0e40\u0e25\u0e47\u0e1a",
        "\u0e40\u0e27\u0e23", "\u0e40\u0e28\u0e29\u0e40\u0e01\u0e34\u0e19",
        "\u0e40\u0e2a\u0e23\u0e35\u0e20\u0e32\u0e1e",
        "\u0e40\u0e2a\u0e35\u0e22\u0e15\u0e31\u0e27",
        "\u0e40\u0e2a\u0e37\u0e2d\u0e2b\u0e21\u0e2d\u0e1a",
        "\u0e40\u0e2b\u0e19\u0e35\u0e22\u0e27\u0e41\u0e19\u0e48\u0e19",
        "\u0e40\u0e2b\u0e25\u0e2d", "\u0e40\u0e2b\u0e32\u0e30",
        "\u0e40\u0e2d\u0e01\u0e31\u0e07\u0e2a\u0e27\u0e32\u0e17\u0e35",
        "\u0e40\u0e2d\u0e32\u0e40\u0e1b\u0e47\u0e19\u0e18\u0e38\u0e23\u0e30",
        "\u0e40\u0e2d\u0e4b\u0e22", "\u0e41\u0e01\u0e48\u0e19", "\u0e41\u0e02\u0e27\u0e30",
        "\u0e41\u0e07\u0e48\u0e19\u0e46",
        "\u0e41\u0e0b\u0e47\u0e01\u0e04\u0e32\u0e23\u0e34\u0e19\u0e42\u0e0b\u0e40\u0e14\u0e35\u0e22\u0e21",
        "\u0e41\u0e15\u0e49\u0e27\u0e41\u0e23\u0e49\u0e27", "\u0e41\u0e19\u0e48\u0e19",
        "\u0e41\u0e1b\u0e23\u0e2d\u0e31\u0e01\u0e29\u0e23", "\u0e41\u0e1c\u0e48\u0e19",
        "\u0e41\u0e1f\u0e49\u0e21", "\u0e41\u0e21\u0e48\u0e40\u0e08\u0e49\u0e32",
        "\u0e41\u0e25\u0e30", "\u0e41\u0e2a\u0e25\u0e07\u0e40\u0e1a\u0e37\u0e48\u0e2d",
        "\u0e41\u0e2d\u0e01\u0e17\u0e34\u0e40\u0e19\u0e35\u0e22\u0e21",
        "\u0e42\u0e01\u0e10\u0e40\u0e02\u0e21\u0e32", "\u0e42\u0e02\u0e19\u0e07",
        "\u0e42\u0e04\u0e41\u0e17\u0e19\u0e40\u0e08\u0e19\u0e15\u0e4c",
        "\u0e42\u0e0a\u0e01\u0e42\u0e0a\u0e19", "\u0e42\u0e15\u0e21\u0e23",
        "\u0e42\u0e19\u0e19", "\u0e42\u0e1b\u0e49\u0e07\u0e40\u0e1b\u0e49\u0e07",
        "\u0e42\u0e20\u0e0a\u0e01", "\u0e42\u0e22\u0e19",
        "\u0e42\u0e25\u0e01\u0e18\u0e32\u0e15\u0e38",
        "\u0e42\u0e28\u0e01\u0e32\u0e25\u0e31\u0e22",
        "\u0e42\u0e2b\u0e19\u0e01\u0e41\u0e01\u0e49\u0e21",
        "\u0e42\u0e2d\u0e27\u0e22\u0e31\u0e07",
        "\u0e43\u0e08\u0e40\u0e14\u0e35\u0e22\u0e27\u0e01\u0e31\u0e19",
        "\u0e43\u0e1a\u0e2b\u0e38\u0e49\u0e19", "\u0e44\u0e01\u0e48\u0e41\u0e01\u0e49\u0e27",
        "\u0e44\u0e02\u0e49\u0e2a\u0e31\u0e19\u0e19\u0e34\u0e1a\u0e32\u0e15",
        "\u0e44\u0e15\u0e23\u0e17\u0e34\u0e1e",
        "\u0e44\u0e1b\u0e23\u0e29\u0e13\u0e35\u0e22\u0e1a\u0e31\u0e15\u0e23",
        "\u0e44\u0e1f\u0e1f\u0e49\u0e32", "\u0e44\u0e21\u0e49\u0e2d\u0e31\u0e14",
        "\u0e44\u0e2a\u0e49\u0e25\u0e30\u0e21\u0e32\u0e19",
    };

    static final String[][] POOLS = {
        THAI_WORDS,
        {"ฯ", "ๆ", "ๅ", "ล", "ฯลฯ", "ฃ", "ฅ", "ํ", "๎",
         "ะ", "ั", "ี", "เ", "่", "์", "๑", "฿", "๏", "๚"},
        {"̀", "‍", "‌", "؀", "­", "゙", "゛", "￿", "𐇽",
         "𑂽", "𓐰", "𐍶", "́", "฀", "๿"},
        {"a", "Z", "1", "9", ".", ",", "'", ":", ";", "-", "_", "!", "?", "\"", "$", "%", "#", "&",
         " ", "٠", "०", "²", "½", "’", "‧", "٫", "‐",
         "。", "।"},
        {" ", "\t", "\n", "\r", "　", " ", "\u000b", "\u0000", "\u007f"},
        {"日", "々", "あ", "カ", "ー", "・", "ゝ", "ヽ", "가",
         "א", "ا", "Α", "Σ", "𠀀", "😀", "𝟎"},
        {"\ud800", "\udc00", "\udbff", "￾"},
    };
    static final int[] WEIGHTS = {8, 6, 4, 4, 2, 2, 1};

    static void fuzz(Vectors vectors, String locale, SplittableRandom random, int count) {
        int total = 0;
        for (int weight : WEIGHTS) {
            total += weight;
        }
        for (int index = 0; index < count; index++) {
            int pieces = random.nextInt(1, 10);
            StringBuilder text = new StringBuilder();
            for (int at = 0; at < pieces; at++) {
                int pick = random.nextInt(total + 3);
                if (pick == total) {
                    text.append((char) random.nextInt(0x0e00, 0x0e80));
                } else if (pick == total + 1) {
                    text.append((char) random.nextInt(0x20, 0x10000));
                } else if (pick == total + 2) {
                    text.appendCodePoint(random.nextInt(0x10000, 0x110000));
                } else {
                    int pool = 0;
                    while (pick >= WEIGHTS[pool]) {
                        pick -= WEIGHTS[pool];
                        pool++;
                    }
                    text.append(POOLS[pool][random.nextInt(POOLS[pool].length)]);
                }
            }
            record(vectors, locale, Integer.toString(index), text.toString());
        }
    }

    /**
     * For every code point (an unpaired surrogate as itself), the signature
     * of how it segments alone, doubled, and before, after and between each
     * representative; code points with one signature form a class. The
     * output has a row per run of one class and a row per class naming its
     * first member and signature.
     */
    static void classes(Vectors vectors, String locale) {
        BreakIterator words = BreakIterator.getWordInstance(locale(locale));
        String[] representatives = {
            "\u0000", "\t", "\n", "!", "\"", "#", "%", ",", "-", ".", "0", "A", "­", "̀",
            "؀", "।", "々", "ぁ", "゙", "゛", "ァ", "𐀀",
            "𐀌", "𐄇", "𐇽", "𐺭", "𑂽",
            "𑿝", "𓐰", "a", "1", ".", ",", "'", "日", "カ", "ひ",
            "́", "$", "%", "­", "\r", "\n", "-", "_", ":", "😀", "ภ",
            "𝟎", "A",
        };
        Map<String, Integer> ids = new LinkedHashMap<>();
        List<Integer> firsts = new ArrayList<>();
        int runStart = 0;
        int runId = -1;
        for (int point = 0; point <= 0x110000; point++) {
            int id = -2;
            if (point <= 0x10FFFF) {
                String c = new String(Character.toChars(point));
                StringBuilder signature = new StringBuilder();
                signature.append(next(words, c)).append('|').append(next(words, c + c)).append('|');
                for (String r : representatives) {
                    signature.append(next(words, r + c)).append('|');
                    signature.append(next(words, c + r)).append('|');
                    signature.append(next(words, r + c + r)).append('|');
                }
                String key = signature.toString();
                Integer known = ids.get(key);
                if (known == null) {
                    known = ids.size();
                    ids.put(key, known);
                    firsts.add(point);
                }
                id = known;
            }
            if (id != runId) {
                if (runId >= 0) {
                    String range = Integer.toHexString(runStart) + ".." + Integer.toHexString(point - 1);
                    int result = runId;
                    vectors.run("run/" + range, range, () -> Integer.toString(result));
                }
                runStart = point;
                runId = id;
            }
        }
        int index = 0;
        for (String signature : ids.keySet()) {
            String first = Integer.toHexString(firsts.get(index));
            String result = signature;
            vectors.run("class/" + index, first, () -> result);
            index++;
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
