import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Random;

import javax.swing.text.DefaultStyledDocument;
import javax.swing.text.SimpleAttributeSet;
import javax.swing.text.StyleConstants;
import javax.swing.text.rtf.RTFEditorKit;

/**
 * Writes the RTF corpus: documents built from random RTF fragments (header
 * variants, code pages, font tables, info metadata, escapes, styles,
 * paragraphs, lists, fields, annotations, pictures, objects, malformed
 * syntax), byte-level mutations of them, and documents the JDK's own
 * RTFEditorKit writes. Deterministic: java.util.Random with a fixed seed.
 *
 * Usage: java GenRtf <out-dir> <count>
 */
public class GenRtf {
    static final Random RANDOM = new Random(20261209L);
    static final String[] WORDS = {"alpha", "Beta", "gamma", "delta", "über", "naïve", "façade", "Ωmega",
        "Ünïcødé", "text", "word", "x", "Rich", "Format", "{", "}", "\\", "end."};
    static final int[] CODE_PAGES = {1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258, 437, 850, 852, 860,
        862, 863, 864, 865, 866, 874, 708, 709, 710, 819, 10000, 10004, 10005, 10006, 10007, 10029, 10081, 57003,
        99999};
    static final int[] FONT_CHARSETS = {0, 1, 2, 77, 83, 84, 85, 86, 87, 88, 89, 161, 162, 163, 177, 178, 186,
        204, 222, 238, 254, 255, 300};
    static final String[] SPECIALS = {"\\tab ", "\\line ", "\\page ", "\\softline ", "\\column ", "\\softcolumn ",
        "\\softpage ", "\\bullet ", "\\endash ", "\\emdash ", "\\enspace ", "\\qmspace ", "\\emspace ", "\\lquote ",
        "\\rquote ", "\\ldblquote ", "\\rdblquote ", "\\~", "\\-", "\\_", "\\{", "\\}", "\\\\", "\\*", "\\:",
        "\\\r\n", "\\\n", "\\|"};
    static final String[] STYLES = {"\\b ", "\\b0 ", "\\b1 ", "\\i ", "\\i0 ", "\\plain ", "\\pard ", "\\par ",
        "\\cell ", "\\sect ", "\\ltrch ", "\\rtlch ", "\\b\\i ", "\\i\\b ", "\\ul ", "\\fs24 ", "\\cf1 "};
    static final String PNG = "89504e470d0a1a0a0000000d4948445200000001000000010806000000";

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        int count = Integer.parseInt(args[1]);
        int index = 0;
        for (; index < count * 7 / 10; index++) {
            write(out, index, document().getBytes(StandardCharsets.ISO_8859_1));
        }
        for (; index < count * 9 / 10; index++) {
            write(out, index, mutate(document().getBytes(StandardCharsets.ISO_8859_1)));
        }
        for (; index < count; index++) {
            write(out, index, editorKit());
        }
    }

    static void write(Path out, int index, byte[] bytes) throws Exception {
        Files.write(out.resolve(String.format("%04d.rtf", index)), bytes);
        if (RANDOM.nextInt(20) == 0) {
            Files.writeString(out.resolve(String.format("%04d.encoding", index)), "UTF-8");
        }
    }

    static String document() {
        StringBuilder rtf = new StringBuilder("{\\rtf1");
        rtf.append(pick("\\ansi", "\\mac", "\\pc", "\\pca", "", "\\ansi\\ansicpg" + pickInt(CODE_PAGES)));
        if (RANDOM.nextBoolean()) {
            rtf.append("\\deff").append(RANDOM.nextInt(4));
        }
        if (RANDOM.nextInt(5) > 0) {
            fontTable(rtf);
        }
        if (RANDOM.nextInt(3) == 0) {
            rtf.append("{\\colortbl;\\red0\\green0\\blue0;}");
        }
        if (RANDOM.nextInt(4) == 0) {
            rtf.append("{\\stylesheet{\\s0 Normal;}}");
        }
        if (RANDOM.nextInt(3) == 0) {
            listTable(rtf);
        }
        if (RANDOM.nextInt(2) == 0) {
            info(rtf);
        }
        int pieces = 1 + RANDOM.nextInt(25);
        for (int i = 0; i < pieces; i++) {
            piece(rtf, 0);
        }
        if (RANDOM.nextInt(10) > 0) {
            rtf.append('}');
        }
        return rtf.toString();
    }

    static void fontTable(StringBuilder rtf) {
        rtf.append("{\\fonttbl");
        int fonts = 1 + RANDOM.nextInt(4);
        for (int f = 0; f < fonts; f++) {
            rtf.append("{\\f").append(f).append("\\fnil");
            if (RANDOM.nextInt(4) > 0) {
                rtf.append("\\fcharset").append(pickInt(FONT_CHARSETS));
            }
            rtf.append(' ').append(pick("Times", "Arial", "Symbol", "MS Mincho")).append(";}");
        }
        rtf.append('}');
    }

    static void listTable(StringBuilder rtf) {
        rtf.append("{\\*\\listtable");
        for (int l = 1; l <= 2; l++) {
            rtf.append("{\\list\\listtemplateid").append(l * 100);
            for (int level = 0; level < 1 + RANDOM.nextInt(3); level++) {
                rtf.append("{\\listlevel\\levelnfc").append(pickInt(0, 23, 4)).append("\\levelstartat1}");
            }
            rtf.append("\\listid").append(l).append('}');
        }
        rtf.append("}{\\*\\listoverridetable{\\listoverride\\listid1\\ls1}{\\listoverride\\listid2\\ls2}}");
    }

    static void info(StringBuilder rtf) {
        rtf.append("{\\info");
        String[] fields = {"title", "author", "subject", "keywords", "category", "comment", "company", "manager",
            "template", "doccomm", "operator"};
        int n = 1 + RANDOM.nextInt(5);
        for (int i = 0; i < n; i++) {
            rtf.append("{\\").append(pick(fields)).append(' ').append(text(1 + RANDOM.nextInt(4))).append('}');
        }
        if (RANDOM.nextBoolean()) {
            rtf.append("{\\creatim\\yr2001\\mo").append(1 + RANDOM.nextInt(12)).append("\\dy3\\hr4\\min5}");
        }
        if (RANDOM.nextInt(3) == 0) {
            rtf.append("{\\nofpages").append(RANDOM.nextInt(9)).append("}");
        }
        if (RANDOM.nextInt(4) == 0) {
            rtf.append("{\\nofwords3}{\\nofwords4}");
        }
        rtf.append('}');
    }

    static void piece(StringBuilder rtf, int depth) {
        int kind = RANDOM.nextInt(22);
        switch (kind) {
            case 0: case 1: case 2: case 3: rtf.append(text(1 + RANDOM.nextInt(6))); break;
            case 4: rtf.append(pick(STYLES)); break;
            case 5: rtf.append(pick(SPECIALS)); break;
            case 6: rtf.append("\\'").append(String.format("%02x", RANDOM.nextInt(256))); break;
            case 7: unicode(rtf); break;
            case 8: rtf.append("\\f").append(RANDOM.nextInt(5)).append(' '); break;
            case 9: if (depth < 4) { rtf.append('{'); for (int i = RANDOM.nextInt(4); i >= 0; i--) piece(rtf, depth + 1); rtf.append('}'); } break;
            case 10: rtf.append("{\\*\\").append(pick("generator", "foo", "bkmkstart")).append(' ').append(text(2)).append('}'); break;
            case 11: field(rtf); break;
            case 12: rtf.append("\\ls").append(pickInt(1, 2, 3, 0)).append("\\ilvl0").append(pick("", "\\lslvl" + RANDOM.nextInt(3))).append(' ').append(pick("{\\listtext\\'95\\tab}", "")).append(text(2)).append("\\par "); break;
            case 13: annotation(rtf); break;
            case 14: rtf.append("{\\upr{").append(text(1)).append("}{\\*\\ud{").append(text(1)).append("}}}"); break;
            case 15: picture(rtf); break;
            case 16: rtf.append("{\\shp{\\*\\shpinst{\\shptxt ").append(text(2)).append("}}}"); break;
            case 17: rtf.append(pick("\\uc0 ", "\\uc1 ", "\\uc2 ", "\\uc-1 ")); break;
            case 18: rtf.append("\\bin").append(RANDOM.nextInt(4)).append(' ').append(text(1)); break;
            case 19: rtf.append(pick("\\par\r\n", "\r\n", "\\\r", "\\par\\pard ", "\\trowd\\cellx100 a\\cell b\\cell\\row ")); break;
            case 20: rtf.append(pick("\\b-", "\\u", "\\'", "\\'4", "\\ ", "\\fooBar12345678901 ", "\\u-", "\\uc")); break;
            default: if (RANDOM.nextInt(6) == 0) rtf.append("{\\object\\objemb{\\*\\objdata 0105}}"); else rtf.append(text(2));
        }
    }

    static void unicode(StringBuilder rtf) {
        int[] values = {8364, 233, 0x4e2d, -10179, -8704, 65, 0, 31, 127, 150, 65534, -1, 70000, 12, -32768};
        int value = pickInt(values);
        rtf.append("\\u").append(value).append(pick("?", "\\'3f", " ?", "", "??", "\\'e9\\'e9"));
        if (value == -10179) {
            rtf.append("\\u-8704?");
        }
    }

    static void field(StringBuilder rtf) {
        rtf.append("{\\field{\\*\\fldinst{").append(pick("HYPERLINK \"http://example.com/" + RANDOM.nextInt(9)
                + "\"", "HYPERLINK \\l \"anchor\"", " PAGE ", "HYPERLINK http://x.y", "DATE")).append("}}");
        rtf.append("{\\fldrslt{").append(text(2)).append("}}}");
    }

    static void annotation(StringBuilder rtf) {
        rtf.append(pick("{\\*\\atnid AB}", "{\\*\\atnauthor Ann}", "\\chatn ", ""));
        rtf.append("{\\*\\annotation{\\*\\atnref 1}").append(text(3)).append('}');
    }

    static void picture(StringBuilder rtf) {
        rtf.append("{\\*\\shppict{\\pict{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv ").append(pick("a.png", "Picture"))
                .append("}}}\\pngblip\\picw10\\pich10 ");
        switch (RANDOM.nextInt(5)) {
            case 0: rtf.append(PNG); break;
            case 1: rtf.append("ffd8ffe000104a464946"); break;
            case 2: rtf.append("d7cdc69a0000"); break;
            case 3: rtf.append(""); break;
            default: rtf.append("2550444620"); break;
        }
        rtf.append("}}{\\nonshppict ").append(text(1)).append('}');
    }

    static String text(int words) {
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < words; i++) {
            String word = pick(WORDS);
            for (char c : word.toCharArray()) {
                if (c == '{' || c == '}' || c == '\\') {
                    text.append('\\').append(c);
                } else if (c > 0xff) {
                    text.append("\\u").append((int) c).append('?');
                } else {
                    text.append(c);
                }
            }
            text.append(' ');
        }
        return text.toString();
    }

    static byte[] mutate(byte[] bytes) {
        byte[] copy = bytes.clone();
        int edits = 1 + RANDOM.nextInt(4);
        for (int i = 0; i < edits && copy.length > 0; i++) {
            int at = RANDOM.nextInt(copy.length);
            switch (RANDOM.nextInt(3)) {
                case 0: copy[at] = (byte) RANDOM.nextInt(256); break;
                case 1: copy[at] = (byte) "{}\\'*"
                        .charAt(RANDOM.nextInt(5)); break;
                default: copy = java.util.Arrays.copyOf(copy, at + 1); break;
            }
        }
        return copy;
    }

    static byte[] editorKit() throws Exception {
        DefaultStyledDocument document = new DefaultStyledDocument();
        int runs = 1 + RANDOM.nextInt(8);
        for (int i = 0; i < runs; i++) {
            SimpleAttributeSet attributes = new SimpleAttributeSet();
            StyleConstants.setBold(attributes, RANDOM.nextBoolean());
            StyleConstants.setItalic(attributes, RANDOM.nextBoolean());
            StyleConstants.setFontFamily(attributes, pick("Serif", "Monospaced", "Dialog"));
            String text = "";
            for (int w = RANDOM.nextInt(6); w >= 0; w--) {
                text += pick(WORDS) + pick(" ", "\n", "\t", " ");
            }
            document.insertString(document.getLength(), text, attributes);
        }
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        new RTFEditorKit().write(out, document, 0, document.getLength());
        return out.toByteArray();
    }

    @SafeVarargs
    static <T> T pick(T... values) {
        return values[RANDOM.nextInt(values.length)];
    }

    static int pickInt(int... values) {
        return values[RANDOM.nextInt(values.length)];
    }
}
