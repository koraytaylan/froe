// WP7 data probe: the java.lang.Character and java.util.regex facts the
// clean-room regex engine needs as data (docs/clean-room/spec-java-regex.md
// §7.2, §7.4, §7.5).
//
// Public API only (process.md §2.1.5): Character.UnicodeScript.forName,
// Character.UnicodeBlock.of/forName, Character.getName/codePointOf,
// String.toUpperCase/toLowerCase with a Locale, and Pattern/Matcher (\X).
//
//   java RegexDataProbe.java scripts   every key UnicodeScript.forName accepts
//   java RegexDataProbe.java blocks    UnicodeBlock.forName over name candidates
//   java RegexDataProbe.java names     Character.getName for every code point
//   java RegexDataProbe.java lookups   Character.codePointOf over name candidates
//   java RegexDataProbe.java casing    full String case mappings that differ from the int ones
//   java RegexDataProbe.java graph     how \X splits each code point from class partners
//
// The block-name and name-alias candidate lists are Blocks.txt and
// NameAliases.txt of Unicode 15.0 (the field values only).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.TreeSet;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

public class RegexDataProbe {
    public static void main(String[] arguments) throws IOException {
        if (arguments.length != 1 && !(arguments.length == 3 && arguments[0].equals("graph-fuzz"))) {
            throw new IllegalArgumentException("usage: scripts|blocks|names|lookups|casing|graph|graph-fuzz SEED COUNT");
        }
        try (Vectors vectors = new Vectors("RegexDataProbe")) {
            switch (arguments[0]) {
                case "scripts" -> scripts(vectors);
                case "blocks" -> blocks(vectors);
                case "names" -> names(vectors);
                case "lookups" -> lookups(vectors);
                case "casing" -> casing(vectors);
                case "graph" -> graph(vectors);
                case "graph-fuzz" -> graphFuzz(vectors, Long.parseLong(arguments[1]), Integer.parseInt(arguments[2]));
                default -> throw new IllegalArgumentException(arguments[0]);
            }
        }
    }

    static String hex(int point) {
        return Integer.toHexString(point).toUpperCase(Locale.ROOT);
    }

    // ---- scripts ----

    static void scripts(Vectors vectors) {
        Set<String> candidates = new TreeSet<>();
        for (Character.UnicodeScript script : Character.UnicodeScript.values()) {
            String name = script.name();
            candidates.add(name);
            candidates.add(name.replace('_', ' '));
            candidates.add(name.replace("_", ""));
            candidates.add(name.replace('_', '-'));
            candidates.add(name.toLowerCase(Locale.ROOT));
        }
        for (String candidate : candidates) {
            vectors.run("script/" + candidate, Vectors.escape(candidate),
                () -> Character.UnicodeScript.forName(candidate).name());
        }
        // Every four-letter key: only the accepted ones are written.
        char[] key = new char[4];
        for (int index = 0; index < 26 * 26 * 26 * 26; index++) {
            int rest = index;
            for (int at = 3; at >= 0; at--) {
                key[at] = (char) ('A' + rest % 26);
                rest /= 26;
            }
            String text = new String(key);
            if (candidates.contains(text)) {
                continue;
            }
            try {
                String found = Character.UnicodeScript.forName(text).name();
                vectors.run("script4/" + text, text, () -> found);
            } catch (IllegalArgumentException refused) {
                // not a key
            }
        }
    }

    // ---- blocks ----

    static void blocks(Vectors vectors) {
        Set<String> candidates = new LinkedHashSet<>();
        Set<String> constants = new TreeSet<>();
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            Character.UnicodeBlock block = Character.UnicodeBlock.of(point);
            if (block != null) {
                constants.add(block.toString());
            }
        }
        for (String constant : constants) {
            candidates.add(constant);
            candidates.add(constant.replace('_', ' '));
            candidates.add(constant.replace("_", ""));
            candidates.add(constant.toLowerCase(Locale.ROOT));
        }
        for (String name : UNICODE_BLOCK_NAMES) {
            candidates.add(name);
            candidates.add(name.replace(" ", ""));
            candidates.add(name.replace(' ', '_'));
            candidates.add(name.replace(' ', '_').replace('-', '_'));
            candidates.add(name.toUpperCase(Locale.ROOT));
            candidates.add(name.toLowerCase(Locale.ROOT));
            candidates.add(name.replace("-", ""));
            candidates.add(name.replace(" ", "").replace("-", ""));
        }
        String[] historical = {
            "Greek", "Cyrillic Supplementary", "CyrillicSupplementary", "CYRILLIC_SUPPLEMENTARY",
            "Combining Marks for Symbols", "CombiningMarksforSymbols", "COMBINING_MARKS_FOR_SYMBOLS",
            "Surrogates Area", "SurrogatesArea", "SURROGATES_AREA", "Latin1Supplement", "LATIN_1_SUPPLEMENT",
            "Private Use", "PrivateUse", "PRIVATE_USE", "Basic_Latin", "basiclatin", " Basic Latin",
            "Basic Latin ", "Basic  Latin", "", "Latin", "Arabic Presentation Forms-A",
            "Arabic Presentation Forms A", "Supplementary Private Use Area-A",
        };
        for (String name : historical) {
            candidates.add(name);
        }
        for (String candidate : candidates) {
            vectors.run("block/" + candidate, Vectors.escape(candidate),
                () -> Character.UnicodeBlock.forName(candidate).toString());
        }
    }

    // ---- names ----

    /** The name getName gives a code point without a name of its own. */
    static String defaultName(int point) {
        Character.UnicodeBlock block = Character.UnicodeBlock.of(point);
        if (block == null) {
            return null;
        }
        return block.toString().replace('_', ' ') + " " + hex(point);
    }

    static void names(Vectors vectors) {
        int runStart = -1;
        int runEnd = -1;
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            String name = Character.getName(point);
            boolean isDefault = name != null && name.equals(defaultName(point));
            if (isDefault) {
                if (runStart >= 0 && runEnd == point - 1) {
                    runEnd = point;
                } else {
                    flushDefault(vectors, runStart, runEnd);
                    runStart = point;
                    runEnd = point;
                }
                continue;
            }
            if (name != null) {
                vectors.run("name/" + hex(point), hex(point), () -> name);
            }
        }
        flushDefault(vectors, runStart, runEnd);
    }

    static void flushDefault(Vectors vectors, int start, int end) {
        if (start >= 0) {
            vectors.run("default/" + hex(start), hex(start) + "-" + hex(end), () -> "default");
        }
    }

    static void lookups(Vectors vectors) {
        Set<String> candidates = new LinkedHashSet<>();
        for (String alias : NAME_ALIASES) {
            candidates.add(alias);
        }
        int[] samples = {
            0x0, 0x9, 0x41, 0x61, 0xA0, 0xDF, 0x130, 0x3A3, 0x4E00, 0x9FFF, 0xAC00, 0xD7A3, 0xD800,
            0xDFFF, 0xE000, 0xF900, 0xFDD0, 0xFFFE, 0xFFFF, 0x1F600, 0x20000, 0x17000, 0x18800,
            0x1B170, 0xE0001, 0xF0000, 0x10FFFF, 0x378, 0x2FFFF, 0x30000, 0x31350,
        };
        for (int point : samples) {
            String name = Character.getName(point);
            String own = String.valueOf(name);
            candidates.add(own);
            candidates.add(own.toLowerCase(Locale.ROOT));
            candidates.add("  " + own + "\t");
            candidates.add(own.replace(' ', '_'));
            candidates.add(own.replace(" ", "  "));
            candidates.add("CJK UNIFIED IDEOGRAPH-" + hex(point));
            candidates.add("U+" + hex(point));
            if (name != null && name.lastIndexOf(' ') > 0) {
                String prefix = name.substring(0, name.lastIndexOf(' ') + 1);
                candidates.add(prefix + "0" + hex(point));
                candidates.add(prefix + hex(point).toLowerCase(Locale.ROOT));
                candidates.add(prefix + hex(point + 1));
            }
        }
        String[] extra = {
            "HANGUL SYLLABLE GA", "HANGUL SYLLABLE GAG", "HANGUL SYLLABLES AC00", "LATIN SMALL LETTER A",
            "latin small letter a", " LATIN SMALL LETTER A ", "LATIN SMALL LETTER  A", "LATIN_SMALL_LETTER_A",
            "SPACE", "NO-BREAK SPACE", "NULL", "LINE FEED (LF)", "LINE FEED", "LF", "BEL", "BELL",
            "ALERT", "BYTE ORDER MARK", "BOM", "ZWSP", "TANGUT IDEOGRAPH-17000",
            "TANGUT COMPONENT-001", "KHITAN SMALL SCRIPT CHARACTER-18B00", "NUSHU CHARACTER-1B170",
            "CJK COMPATIBILITY IDEOGRAPH-F900", "CJK UNIFIED IDEOGRAPHS 4E00", "CJK UNIFIED IDEOGRAPHS 4e00",
            "CJK UNIFIED IDEOGRAPHS  4E00", "CJK UNIFIED IDEOGRAPHS 04E00", "CJK UNIFIED IDEOGRAPHS 3400",
            "HIGH SURROGATES D800", "PRIVATE USE AREA E000", "", " ", "A", "LATIN CAPITAL LETTER I WITH DOT ABOVE",
            "latin capital letter ı with dot above", "LATIN SMALL LETTER SHARP S", "latin small letter sharp ß",
            "GREEK CAPITAL LETTER SIGMA", "ſPACE", "LATIN SMALL LETTER LONG S", "EMOJI MODIFIER FITZPATRICK TYPE-1-2",
            "GRINNING FACE", "grinning face", "BASIC LATIN 41", "BASIC LATIN 0041", "LATIN 1 SUPPLEMENT A0",
            "LATIN-1 SUPPLEMENT A0", "SUPPLEMENTARY PRIVATE USE AREA A F0000",
            "SUPPLEMENTARY PRIVATE USE AREA-A F0000", "SUPPLEMENTARY PRIVATE USE AREA A F0001",
        };
        for (String name : extra) {
            candidates.add(name);
        }
        for (String candidate : candidates) {
            vectors.run("lookup/" + candidate, Vectors.escape(candidate),
                () -> hex(Character.codePointOf(candidate)));
        }
    }

    // ---- casing ----

    static void casing(Vectors vectors) {
        Locale[] locales = {Locale.ENGLISH, Locale.ROOT, Locale.US};
        for (int point = 0; point <= Character.MAX_CODE_POINT; point++) {
            String text = new String(Character.toChars(point));
            for (Locale locale : locales) {
                String upper = text.toUpperCase(locale);
                if (!upper.equals(new String(Character.toChars(Character.toUpperCase(point))))) {
                    vectors.run("upper/" + locale + "/" + hex(point), hex(point), () -> upper);
                }
                String lower = text.toLowerCase(locale);
                if (!lower.equals(new String(Character.toChars(Character.toLowerCase(point))))) {
                    vectors.run("lower/" + locale + "/" + hex(point), hex(point), () -> lower);
                }
            }
        }
    }

    // ---- graph ----

    /** One representative per grapheme-break class, in signature order. */
    static final int[] PARTNERS = {
        0x000D, 0x000A, 0x0001, 0x0300, 0x200D, 0x1F1E6, 0x0600, 0x0903,
        0x1100, 0x1160, 0x11A8, 0xAC00, 0xAC01, 0x00A9, 0x0061,
    };

    static final Matcher CLUSTER = Pattern.compile("\\X").matcher("");

    /** The length in code points of the first \X of the code points given. */
    static int firstCluster(int... points) {
        StringBuilder text = new StringBuilder();
        for (int point : points) {
            text.appendCodePoint(point);
        }
        CLUSTER.reset(text);
        if (!CLUSTER.lookingAt()) {
            return 0;
        }
        return text.codePointCount(0, CLUSTER.end());
    }

    /**
     * For each partner P: whether \X breaks P|c, then whether it breaks c|P;
     * then the probes ExtPict c ExtPict, c ZWJ ExtPict, RI RI c, c c, c,
     * ExtPict c ZWJ ExtPict and c c c (each the first cluster's length in
     * code points).
     */
    static String signature(int point) {
        StringBuilder signature = new StringBuilder();
        for (int partner : PARTNERS) {
            signature.append(firstCluster(partner, point) == 1 ? 'b' : 'j');
        }
        signature.append('/');
        for (int partner : PARTNERS) {
            signature.append(firstCluster(point, partner) == 1 ? 'b' : 'j');
        }
        signature.append('/');
        signature.append(firstCluster(0x00A9, point, 0x00A9));
        signature.append(firstCluster(point, 0x200D, 0x00A9));
        signature.append(firstCluster(0x1F1E6, 0x1F1E6, point));
        signature.append(firstCluster(point, point));
        signature.append(firstCluster(point));
        signature.append(firstCluster(0x00A9, point, 0x200D, 0x00A9));
        signature.append(firstCluster(point, point, point));
        return signature.toString();
    }

    /** Code points the cluster fuzz draws from besides uniform ones. */
    static final int[] GRAPH_POOL = {
        0x000D, 0x000A, 0x0001, 0x0085, 0x0300, 0x0301, 0x200D, 0x200C, 0x1F1E6, 0x1F1FA, 0x0600, 0x0903,
        0x093F, 0x0E33, 0x1100, 0x1160, 0x11A8, 0xAC00, 0xAC01, 0x00A9, 0x1F600, 0x1F3FB, 0x0061, 0x0378,
        0xFE0F, 0x0915, 0x094D, 0x0924, 0x1031, 0x1A55, 0x0E40, 0x0D4E, 0x111C2, 0xD83D, 0xDE00, 0x2028,
        0x00AD, 0x1F468, 0x2764, 0xE0020, 0x0020, 0x11A7, 0xD7B0, 0xD7FB, 0x1160, 0x115F, 0x3099,
    };

    /** \X over seeded random code-point sequences: the clusters' lengths in UTF-16 units. */
    static void graphFuzz(Vectors vectors, long seed, int count) {
        vectors.metadata("seed", Long.toString(seed));
        vectors.metadata("generator", "graph-fuzz/SplittableRandom");
        java.util.SplittableRandom random = new java.util.SplittableRandom(seed);
        Matcher clusters = Pattern.compile("\\X").matcher("");
        for (int index = 0; index < count; index++) {
            StringBuilder text = new StringBuilder();
            int length = random.nextInt(1, 9);
            for (int at = 0; at < length; at++) {
                int pick = random.nextInt(10);
                int point;
                if (pick < 7) {
                    point = GRAPH_POOL[random.nextInt(GRAPH_POOL.length)];
                } else if (pick < 9) {
                    point = random.nextInt(0, 0x10000);
                } else {
                    point = random.nextInt(0x10000, 0x110000);
                }
                text.appendCodePoint(point);
            }
            String subject = text.toString();
            vectors.run("graph-fuzz/" + index, Vectors.escape(subject), () -> {
                clusters.reset(subject);
                StringBuilder lengths = new StringBuilder();
                while (clusters.find()) {
                    if (lengths.length() > 0) {
                        lengths.append(',');
                    }
                    lengths.append(clusters.end() - clusters.start());
                }
                return lengths.toString();
            });
        }
    }

    static void graph(Vectors vectors) {
        int start = 0;
        String current = signature(0);
        for (int point = 1; point <= Character.MAX_CODE_POINT + 1; point++) {
            String next = point <= Character.MAX_CODE_POINT ? signature(point) : null;
            if (!current.equals(next)) {
                String value = current;
                vectors.run("graph/" + hex(start), hex(start) + "-" + hex(point - 1), () -> value);
                start = point;
                current = next;
            }
        }
    }

    static final String[] UNICODE_BLOCK_NAMES = {
        "Basic Latin",
        "Latin-1 Supplement",
        "Latin Extended-A",
        "Latin Extended-B",
        "IPA Extensions",
        "Spacing Modifier Letters",
        "Combining Diacritical Marks",
        "Greek and Coptic",
        "Cyrillic",
        "Cyrillic Supplement",
        "Armenian",
        "Hebrew",
        "Arabic",
        "Syriac",
        "Arabic Supplement",
        "Thaana",
        "NKo",
        "Samaritan",
        "Mandaic",
        "Syriac Supplement",
        "Arabic Extended-B",
        "Arabic Extended-A",
        "Devanagari",
        "Bengali",
        "Gurmukhi",
        "Gujarati",
        "Oriya",
        "Tamil",
        "Telugu",
        "Kannada",
        "Malayalam",
        "Sinhala",
        "Thai",
        "Lao",
        "Tibetan",
        "Myanmar",
        "Georgian",
        "Hangul Jamo",
        "Ethiopic",
        "Ethiopic Supplement",
        "Cherokee",
        "Unified Canadian Aboriginal Syllabics",
        "Ogham",
        "Runic",
        "Tagalog",
        "Hanunoo",
        "Buhid",
        "Tagbanwa",
        "Khmer",
        "Mongolian",
        "Unified Canadian Aboriginal Syllabics Extended",
        "Limbu",
        "Tai Le",
        "New Tai Lue",
        "Khmer Symbols",
        "Buginese",
        "Tai Tham",
        "Combining Diacritical Marks Extended",
        "Balinese",
        "Sundanese",
        "Batak",
        "Lepcha",
        "Ol Chiki",
        "Cyrillic Extended-C",
        "Georgian Extended",
        "Sundanese Supplement",
        "Vedic Extensions",
        "Phonetic Extensions",
        "Phonetic Extensions Supplement",
        "Combining Diacritical Marks Supplement",
        "Latin Extended Additional",
        "Greek Extended",
        "General Punctuation",
        "Superscripts and Subscripts",
        "Currency Symbols",
        "Combining Diacritical Marks for Symbols",
        "Letterlike Symbols",
        "Number Forms",
        "Arrows",
        "Mathematical Operators",
        "Miscellaneous Technical",
        "Control Pictures",
        "Optical Character Recognition",
        "Enclosed Alphanumerics",
        "Box Drawing",
        "Block Elements",
        "Geometric Shapes",
        "Miscellaneous Symbols",
        "Dingbats",
        "Miscellaneous Mathematical Symbols-A",
        "Supplemental Arrows-A",
        "Braille Patterns",
        "Supplemental Arrows-B",
        "Miscellaneous Mathematical Symbols-B",
        "Supplemental Mathematical Operators",
        "Miscellaneous Symbols and Arrows",
        "Glagolitic",
        "Latin Extended-C",
        "Coptic",
        "Georgian Supplement",
        "Tifinagh",
        "Ethiopic Extended",
        "Cyrillic Extended-A",
        "Supplemental Punctuation",
        "CJK Radicals Supplement",
        "Kangxi Radicals",
        "Ideographic Description Characters",
        "CJK Symbols and Punctuation",
        "Hiragana",
        "Katakana",
        "Bopomofo",
        "Hangul Compatibility Jamo",
        "Kanbun",
        "Bopomofo Extended",
        "CJK Strokes",
        "Katakana Phonetic Extensions",
        "Enclosed CJK Letters and Months",
        "CJK Compatibility",
        "CJK Unified Ideographs Extension A",
        "Yijing Hexagram Symbols",
        "CJK Unified Ideographs",
        "Yi Syllables",
        "Yi Radicals",
        "Lisu",
        "Vai",
        "Cyrillic Extended-B",
        "Bamum",
        "Modifier Tone Letters",
        "Latin Extended-D",
        "Syloti Nagri",
        "Common Indic Number Forms",
        "Phags-pa",
        "Saurashtra",
        "Devanagari Extended",
        "Kayah Li",
        "Rejang",
        "Hangul Jamo Extended-A",
        "Javanese",
        "Myanmar Extended-B",
        "Cham",
        "Myanmar Extended-A",
        "Tai Viet",
        "Meetei Mayek Extensions",
        "Ethiopic Extended-A",
        "Latin Extended-E",
        "Cherokee Supplement",
        "Meetei Mayek",
        "Hangul Syllables",
        "Hangul Jamo Extended-B",
        "High Surrogates",
        "High Private Use Surrogates",
        "Low Surrogates",
        "Private Use Area",
        "CJK Compatibility Ideographs",
        "Alphabetic Presentation Forms",
        "Arabic Presentation Forms-A",
        "Variation Selectors",
        "Vertical Forms",
        "Combining Half Marks",
        "CJK Compatibility Forms",
        "Small Form Variants",
        "Arabic Presentation Forms-B",
        "Halfwidth and Fullwidth Forms",
        "Specials",
        "Linear B Syllabary",
        "Linear B Ideograms",
        "Aegean Numbers",
        "Ancient Greek Numbers",
        "Ancient Symbols",
        "Phaistos Disc",
        "Lycian",
        "Carian",
        "Coptic Epact Numbers",
        "Old Italic",
        "Gothic",
        "Old Permic",
        "Ugaritic",
        "Old Persian",
        "Deseret",
        "Shavian",
        "Osmanya",
        "Osage",
        "Elbasan",
        "Caucasian Albanian",
        "Vithkuqi",
        "Linear A",
        "Latin Extended-F",
        "Cypriot Syllabary",
        "Imperial Aramaic",
        "Palmyrene",
        "Nabataean",
        "Hatran",
        "Phoenician",
        "Lydian",
        "Meroitic Hieroglyphs",
        "Meroitic Cursive",
        "Kharoshthi",
        "Old South Arabian",
        "Old North Arabian",
        "Manichaean",
        "Avestan",
        "Inscriptional Parthian",
        "Inscriptional Pahlavi",
        "Psalter Pahlavi",
        "Old Turkic",
        "Old Hungarian",
        "Hanifi Rohingya",
        "Rumi Numeral Symbols",
        "Yezidi",
        "Arabic Extended-C",
        "Old Sogdian",
        "Sogdian",
        "Old Uyghur",
        "Chorasmian",
        "Elymaic",
        "Brahmi",
        "Kaithi",
        "Sora Sompeng",
        "Chakma",
        "Mahajani",
        "Sharada",
        "Sinhala Archaic Numbers",
        "Khojki",
        "Multani",
        "Khudawadi",
        "Grantha",
        "Newa",
        "Tirhuta",
        "Siddham",
        "Modi",
        "Mongolian Supplement",
        "Takri",
        "Ahom",
        "Dogra",
        "Warang Citi",
        "Dives Akuru",
        "Nandinagari",
        "Zanabazar Square",
        "Soyombo",
        "Unified Canadian Aboriginal Syllabics Extended-A",
        "Pau Cin Hau",
        "Devanagari Extended-A",
        "Bhaiksuki",
        "Marchen",
        "Masaram Gondi",
        "Gunjala Gondi",
        "Makasar",
        "Kawi",
        "Lisu Supplement",
        "Tamil Supplement",
        "Cuneiform",
        "Cuneiform Numbers and Punctuation",
        "Early Dynastic Cuneiform",
        "Cypro-Minoan",
        "Egyptian Hieroglyphs",
        "Egyptian Hieroglyph Format Controls",
        "Anatolian Hieroglyphs",
        "Bamum Supplement",
        "Mro",
        "Tangsa",
        "Bassa Vah",
        "Pahawh Hmong",
        "Medefaidrin",
        "Miao",
        "Ideographic Symbols and Punctuation",
        "Tangut",
        "Tangut Components",
        "Khitan Small Script",
        "Tangut Supplement",
        "Kana Extended-B",
        "Kana Supplement",
        "Kana Extended-A",
        "Small Kana Extension",
        "Nushu",
        "Duployan",
        "Shorthand Format Controls",
        "Znamenny Musical Notation",
        "Byzantine Musical Symbols",
        "Musical Symbols",
        "Ancient Greek Musical Notation",
        "Kaktovik Numerals",
        "Mayan Numerals",
        "Tai Xuan Jing Symbols",
        "Counting Rod Numerals",
        "Mathematical Alphanumeric Symbols",
        "Sutton SignWriting",
        "Latin Extended-G",
        "Glagolitic Supplement",
        "Cyrillic Extended-D",
        "Nyiakeng Puachue Hmong",
        "Toto",
        "Wancho",
        "Nag Mundari",
        "Ethiopic Extended-B",
        "Mende Kikakui",
        "Adlam",
        "Indic Siyaq Numbers",
        "Ottoman Siyaq Numbers",
        "Arabic Mathematical Alphabetic Symbols",
        "Mahjong Tiles",
        "Domino Tiles",
        "Playing Cards",
        "Enclosed Alphanumeric Supplement",
        "Enclosed Ideographic Supplement",
        "Miscellaneous Symbols and Pictographs",
        "Emoticons",
        "Ornamental Dingbats",
        "Transport and Map Symbols",
        "Alchemical Symbols",
        "Geometric Shapes Extended",
        "Supplemental Arrows-C",
        "Supplemental Symbols and Pictographs",
        "Chess Symbols",
        "Symbols and Pictographs Extended-A",
        "Symbols for Legacy Computing",
        "CJK Unified Ideographs Extension B",
        "CJK Unified Ideographs Extension C",
        "CJK Unified Ideographs Extension D",
        "CJK Unified Ideographs Extension E",
        "CJK Unified Ideographs Extension F",
        "CJK Compatibility Ideographs Supplement",
        "CJK Unified Ideographs Extension G",
        "CJK Unified Ideographs Extension H",
        "Tags",
        "Variation Selectors Supplement",
        "Supplementary Private Use Area-A",
        "Supplementary Private Use Area-B",
    };

    static final String[] NAME_ALIASES = {
        "NULL",
        "NUL",
        "START OF HEADING",
        "SOH",
        "START OF TEXT",
        "STX",
        "END OF TEXT",
        "ETX",
        "END OF TRANSMISSION",
        "EOT",
        "ENQUIRY",
        "ENQ",
        "ACKNOWLEDGE",
        "ACK",
        "ALERT",
        "BEL",
        "BACKSPACE",
        "BS",
        "CHARACTER TABULATION",
        "HORIZONTAL TABULATION",
        "HT",
        "TAB",
        "LINE FEED",
        "NEW LINE",
        "END OF LINE",
        "LF",
        "NL",
        "EOL",
        "LINE TABULATION",
        "VERTICAL TABULATION",
        "VT",
        "FORM FEED",
        "FF",
        "CARRIAGE RETURN",
        "CR",
        "SHIFT OUT",
        "LOCKING-SHIFT ONE",
        "SO",
        "SHIFT IN",
        "LOCKING-SHIFT ZERO",
        "SI",
        "DATA LINK ESCAPE",
        "DLE",
        "DEVICE CONTROL ONE",
        "DC1",
        "DEVICE CONTROL TWO",
        "DC2",
        "DEVICE CONTROL THREE",
        "DC3",
        "DEVICE CONTROL FOUR",
        "DC4",
        "NEGATIVE ACKNOWLEDGE",
        "NAK",
        "SYNCHRONOUS IDLE",
        "SYN",
        "END OF TRANSMISSION BLOCK",
        "ETB",
        "CANCEL",
        "CAN",
        "END OF MEDIUM",
        "EOM",
        "EM",
        "SUBSTITUTE",
        "SUB",
        "ESCAPE",
        "ESC",
        "INFORMATION SEPARATOR FOUR",
        "FILE SEPARATOR",
        "FS",
        "INFORMATION SEPARATOR THREE",
        "GROUP SEPARATOR",
        "GS",
        "INFORMATION SEPARATOR TWO",
        "RECORD SEPARATOR",
        "RS",
        "INFORMATION SEPARATOR ONE",
        "UNIT SEPARATOR",
        "US",
        "SP",
        "DELETE",
        "DEL",
        "PADDING CHARACTER",
        "PAD",
        "HIGH OCTET PRESET",
        "HOP",
        "BREAK PERMITTED HERE",
        "BPH",
        "NO BREAK HERE",
        "NBH",
        "INDEX",
        "IND",
        "NEXT LINE",
        "NEL",
        "START OF SELECTED AREA",
        "SSA",
        "END OF SELECTED AREA",
        "ESA",
        "CHARACTER TABULATION SET",
        "HORIZONTAL TABULATION SET",
        "HTS",
        "CHARACTER TABULATION WITH JUSTIFICATION",
        "HORIZONTAL TABULATION WITH JUSTIFICATION",
        "HTJ",
        "LINE TABULATION SET",
        "VERTICAL TABULATION SET",
        "VTS",
        "PARTIAL LINE FORWARD",
        "PARTIAL LINE DOWN",
        "PLD",
        "PARTIAL LINE BACKWARD",
        "PARTIAL LINE UP",
        "PLU",
        "REVERSE LINE FEED",
        "REVERSE INDEX",
        "RI",
        "SINGLE SHIFT TWO",
        "SINGLE-SHIFT-2",
        "SS2",
        "SINGLE SHIFT THREE",
        "SINGLE-SHIFT-3",
        "SS3",
        "DEVICE CONTROL STRING",
        "DCS",
        "PRIVATE USE ONE",
        "PRIVATE USE-1",
        "PU1",
        "PRIVATE USE TWO",
        "PRIVATE USE-2",
        "PU2",
        "SET TRANSMIT STATE",
        "STS",
        "CANCEL CHARACTER",
        "CCH",
        "MESSAGE WAITING",
        "MW",
        "START OF GUARDED AREA",
        "START OF PROTECTED AREA",
        "SPA",
        "END OF GUARDED AREA",
        "END OF PROTECTED AREA",
        "EPA",
        "START OF STRING",
        "SOS",
        "SINGLE GRAPHIC CHARACTER INTRODUCER",
        "SGC",
        "SINGLE CHARACTER INTRODUCER",
        "SCI",
        "CONTROL SEQUENCE INTRODUCER",
        "CSI",
        "STRING TERMINATOR",
        "ST",
        "OPERATING SYSTEM COMMAND",
        "OSC",
        "PRIVACY MESSAGE",
        "PM",
        "APPLICATION PROGRAM COMMAND",
        "APC",
        "NBSP",
        "SHY",
        "LATIN CAPITAL LETTER GHA",
        "LATIN SMALL LETTER GHA",
        "CGJ",
        "ARABIC SMALL HIGH LIGATURE ALEF WITH YEH BARREE",
        "ALM",
        "SYRIAC SUBLINEAR COLON SKEWED LEFT",
        "KANNADA LETTER LLLA",
        "LAO LETTER FO FON",
        "LAO LETTER FO FAY",
        "LAO LETTER RO",
        "LAO LETTER LO",
        "TIBETAN MARK BKA- SHOG GI MGO RGYAN",
        "HANGUL JONGSEONG YESIEUNG-KIYEOK",
        "HANGUL JONGSEONG YESIEUNG-SSANGKIYEOK",
        "HANGUL JONGSEONG SSANGYESIEUNG",
        "HANGUL JONGSEONG YESIEUNG-KHIEUKH",
        "FVS1",
        "FVS2",
        "FVS3",
        "MVS",
        "FVS4",
        "SUNDANESE LETTER ARCHAIC I",
        "ZWSP",
        "ZWNJ",
        "ZWJ",
        "LRM",
        "RLM",
        "LRE",
        "RLE",
        "PDF",
        "LRO",
        "RLO",
        "NNBSP",
        "MMSP",
        "WJ",
        "LRI",
        "RLI",
        "FSI",
        "PDI",
        "WEIERSTRASS ELLIPTIC FUNCTION",
        "MICR ON US SYMBOL",
        "MICR DASH SYMBOL",
        "LEFTWARDS TRIANGLE-HEADED ARROW WITH DOUBLE VERTICAL STROKE",
        "RIGHTWARDS TRIANGLE-HEADED ARROW WITH DOUBLE VERTICAL STROKE",
        "YI SYLLABLE ITERATION MARK",
        "MYANMAR LETTER KHAMTI LLA",
        "VS1",
        "VS2",
        "VS3",
        "VS4",
        "VS5",
        "VS6",
        "VS7",
        "VS8",
        "VS9",
        "VS10",
        "VS11",
        "VS12",
        "VS13",
        "VS14",
        "VS15",
        "VS16",
        "PRESENTATION FORM FOR VERTICAL RIGHT WHITE LENTICULAR BRACKET",
        "BYTE ORDER MARK",
        "BOM",
        "ZWNBSP",
        "CUNEIFORM SIGN NU11 TENU",
        "CUNEIFORM SIGN NU11 OVER NU11 BUR OVER BUR",
        "MEDEFAIDRIN CAPITAL LETTER H",
        "MEDEFAIDRIN CAPITAL LETTER NG",
        "MEDEFAIDRIN SMALL LETTER H",
        "MEDEFAIDRIN SMALL LETTER NG",
        "HENTAIGANA LETTER E-1",
        "BYZANTINE MUSICAL SYMBOL FTHORA SKLIRON CHROMA VASIS",
        "VS17",
        "VS18",
        "VS19",
        "VS20",
        "VS21",
        "VS22",
        "VS23",
        "VS24",
        "VS25",
        "VS26",
        "VS27",
        "VS28",
        "VS29",
        "VS30",
        "VS31",
        "VS32",
        "VS33",
        "VS34",
        "VS35",
        "VS36",
        "VS37",
        "VS38",
        "VS39",
        "VS40",
        "VS41",
        "VS42",
        "VS43",
        "VS44",
        "VS45",
        "VS46",
        "VS47",
        "VS48",
        "VS49",
        "VS50",
        "VS51",
        "VS52",
        "VS53",
        "VS54",
        "VS55",
        "VS56",
        "VS57",
        "VS58",
        "VS59",
        "VS60",
        "VS61",
        "VS62",
        "VS63",
        "VS64",
        "VS65",
        "VS66",
        "VS67",
        "VS68",
        "VS69",
        "VS70",
        "VS71",
        "VS72",
        "VS73",
        "VS74",
        "VS75",
        "VS76",
        "VS77",
        "VS78",
        "VS79",
        "VS80",
        "VS81",
        "VS82",
        "VS83",
        "VS84",
        "VS85",
        "VS86",
        "VS87",
        "VS88",
        "VS89",
        "VS90",
        "VS91",
        "VS92",
        "VS93",
        "VS94",
        "VS95",
        "VS96",
        "VS97",
        "VS98",
        "VS99",
        "VS100",
        "VS101",
        "VS102",
        "VS103",
        "VS104",
        "VS105",
        "VS106",
        "VS107",
        "VS108",
        "VS109",
        "VS110",
        "VS111",
        "VS112",
        "VS113",
        "VS114",
        "VS115",
        "VS116",
        "VS117",
        "VS118",
        "VS119",
        "VS120",
        "VS121",
        "VS122",
        "VS123",
        "VS124",
        "VS125",
        "VS126",
        "VS127",
        "VS128",
        "VS129",
        "VS130",
        "VS131",
        "VS132",
        "VS133",
        "VS134",
        "VS135",
        "VS136",
        "VS137",
        "VS138",
        "VS139",
        "VS140",
        "VS141",
        "VS142",
        "VS143",
        "VS144",
        "VS145",
        "VS146",
        "VS147",
        "VS148",
        "VS149",
        "VS150",
        "VS151",
        "VS152",
        "VS153",
        "VS154",
        "VS155",
        "VS156",
        "VS157",
        "VS158",
        "VS159",
        "VS160",
        "VS161",
        "VS162",
        "VS163",
        "VS164",
        "VS165",
        "VS166",
        "VS167",
        "VS168",
        "VS169",
        "VS170",
        "VS171",
        "VS172",
        "VS173",
        "VS174",
        "VS175",
        "VS176",
        "VS177",
        "VS178",
        "VS179",
        "VS180",
        "VS181",
        "VS182",
        "VS183",
        "VS184",
        "VS185",
        "VS186",
        "VS187",
        "VS188",
        "VS189",
        "VS190",
        "VS191",
        "VS192",
        "VS193",
        "VS194",
        "VS195",
        "VS196",
        "VS197",
        "VS198",
        "VS199",
        "VS200",
        "VS201",
        "VS202",
        "VS203",
        "VS204",
        "VS205",
        "VS206",
        "VS207",
        "VS208",
        "VS209",
        "VS210",
        "VS211",
        "VS212",
        "VS213",
        "VS214",
        "VS215",
        "VS216",
        "VS217",
        "VS218",
        "VS219",
        "VS220",
        "VS221",
        "VS222",
        "VS223",
        "VS224",
        "VS225",
        "VS226",
        "VS227",
        "VS228",
        "VS229",
        "VS230",
        "VS231",
        "VS232",
        "VS233",
        "VS234",
        "VS235",
        "VS236",
        "VS237",
        "VS238",
        "VS239",
        "VS240",
        "VS241",
        "VS242",
        "VS243",
        "VS244",
        "VS245",
        "VS246",
        "VS247",
        "VS248",
        "VS249",
        "VS250",
        "VS251",
        "VS252",
        "VS253",
        "VS254",
        "VS255",
        "VS256",
    };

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
