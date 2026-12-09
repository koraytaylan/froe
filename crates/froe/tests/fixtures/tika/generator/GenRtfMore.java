import java.io.ByteArrayOutputStream;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Random;

/**
 * Writes the RTF corpora beside GenRtf's:
 *
 * <ul>
 * <li>{@code multibyte <out> <count>}: documents in the double-byte code
 * pages (\ansicpg932/936/949/950, \fcharset128/129/130/134/136) with
 * multi-byte text as \'hh escapes and as raw bytes, split and malformed
 * sequences, font switches, \\u with \\uc fallbacks and multi-byte \info
 * metadata. java.util.Random(20261211).</li>
 * <li>{@code reuse <out> <groups>}: directories gNN, each an ordered group of
 * binaries Oak would parse with one Metadata (the values of one multi-valued
 * binary property): {@code group.type} is the jcr:mimeType, an optional
 * {@code group.encoding} the jcr:encoding; RTF groups carry \info metadata,
 * page counts and titles, the others EmptyParser types.
 * java.util.Random(20261212).</li>
 * <li>{@code pictures <out>}: \pict groups holding non-image data (RTF, PDF,
 * text, HTML, XML, ZIP, OLE, random, empty) with a wzDescription, an empty
 * one or none, inside and outside \object; and {@code <out>-data/*.bin},
 * the same data alone, for detect.jsp.</li>
 * </ul>
 */
public class GenRtfMore {
    static Random random;
    static final String[] JAPANESE = {"日本語", "テキスト", "ｶﾀｶﾅ", "漢字かな", "①②", "〜", "表示", "ソフト"};
    static final String[] CHINESE = {"中文", "测试", "简体字", "〇", "汉字", "表"};
    static final String[] KOREAN = {"한국어", "텍스트", "입니다", "가나다", "똠방각하"};
    static final String[] BIG5 = {"繁體", "中文", "測試", "臺灣", "許功蓋"};
    static final String[] ASCII = {"abc", "Word", "x", "123", " ", "end."};

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[1]);
        Files.createDirectories(out);
        switch (args[0]) {
            case "multibyte":
                random = new Random(20261211L);
                for (int i = 0; i < Integer.parseInt(args[2]); i++) {
                    Files.write(out.resolve(String.format("%04d.rtf", i)), multibyte());
                }
                break;
            case "reuse":
                random = new Random(20261212L);
                for (int g = 0; g < Integer.parseInt(args[2]); g++) {
                    reuseGroup(out.resolve(String.format("g%02d", g)), g);
                }
                break;
            default:
                pictures(out);
        }
    }

    // ------------------------------------------------------------ multi-byte

    /** A double-byte charset: the RTF numbers and the JDK name the text is encoded with. */
    static final class Code {
        final int codePage;
        final int fontCharset;
        final String java;
        final String[] words;

        Code(int codePage, int fontCharset, String java, String[] words) {
            this.codePage = codePage;
            this.fontCharset = fontCharset;
            this.java = java;
            this.words = words;
        }
    }

    static final Code[] CODES = {
        new Code(932, 128, "windows-31j", JAPANESE),
        new Code(936, 134, "GBK", CHINESE),
        new Code(949, 129, "x-windows-949", KOREAN),
        new Code(950, 136, "x-windows-950", BIG5),
        new Code(1361, 130, "x-Johab", KOREAN),
    };

    static byte[] multibyte() throws Exception {
        ByteArrayOutputStream rtf = new ByteArrayOutputStream();
        Code page = CODES[random.nextInt(4)];
        write(rtf, "{\\rtf1" + pick("\\ansi\\ansicpg" + page.codePage, "\\ansi\\ansicpg" + page.codePage, "\\ansi",
            "\\ansicpg" + page.codePage, "\\mac"));
        Code[] fonts = new Code[1 + random.nextInt(3)];
        if (random.nextInt(4) > 0) {
            write(rtf, "\\deff" + random.nextInt(fonts.length) + "{\\fonttbl");
            for (int f = 0; f < fonts.length; f++) {
                fonts[f] = CODES[random.nextInt(CODES.length)];
                write(rtf, "{\\f" + f + "\\fnil" + (random.nextInt(5) > 0 ? "\\fcharset" + fonts[f].fontCharset : "")
                    + " " + pick("MS Mincho", "SimSun", "Batang", "MingLiU", "Arial") + ";}");
            }
            write(rtf, "}");
        }
        Code current = random.nextBoolean() || fonts[0] == null ? page : fonts[0];
        if (random.nextInt(3) == 0) {
            write(rtf, "{\\info{\\title ");
            text(rtf, current, true);
            write(rtf, "}{\\author ");
            text(rtf, current, false);
            write(rtf, "}}");
        }
        int pieces = 1 + random.nextInt(20);
        for (int i = 0; i < pieces; i++) {
            switch (random.nextInt(14)) {
                case 0: case 1: case 2: text(rtf, current, true); break;
                case 3: text(rtf, current, false); break;
                case 4: text(rtf, CODES[random.nextInt(CODES.length)], true); break;
                case 5:
                    if (fonts[0] != null) {
                        int f = random.nextInt(fonts.length + 1);
                        write(rtf, "\\f" + f + " ");
                        if (f < fonts.length) current = fonts[f];
                    }
                    break;
                case 6: split(rtf, current); break;
                case 7: write(rtf, pick("\\'82", "\\'81 ", "\\'a4", "\\'ff\\'ff", "\\'80", "\\'a1\\'41", "\\'82\\par ",
                    "\\'e0\\'7f", "\\'fe\\'fe", "\\'8e")); break;
                case 8: write(rtf, pick("\\par ", "\\par\r\n", "\\line ", "\\tab ", "{\\b ", "}", "\\pard ")); break;
                case 9: write(rtf, pick("\\uc1\\u26085\\'93\\'fa", "\\uc2\\u26412\\'96\\'7b ", "\\u-15712?",
                    "\\uc0\\u12354 ", "\\u54620\\'c7")); break;
                case 10: write(rtf, "{\\field{\\*\\fldinst{HYPERLINK \"http://x.y/\"}}{\\fldrslt{");
                    text(rtf, current, true);
                    write(rtf, "}}}");
                    break;
                case 11: write(rtf, pick(ASCII)); break;
                case 12: write(rtf, "{\\*\\ignored "); text(rtf, current, true); write(rtf, "}"); break;
                default:
                    write(rtf, "{\\f" + random.nextInt(4) + " ");
                    text(rtf, CODES[random.nextInt(CODES.length)], random.nextBoolean());
                    write(rtf, "}");
            }
        }
        if (random.nextInt(8) > 0) write(rtf, "}");
        return rtf.toByteArray();
    }

    /** Words in the code's charset, as \'hh escapes or raw bytes. */
    static void text(ByteArrayOutputStream rtf, Code code, boolean escaped) throws Exception {
        int words = 1 + random.nextInt(4);
        for (int w = 0; w < words; w++) {
            String word = random.nextInt(4) == 0 ? pick(ASCII) : pick(code.words);
            byte[] bytes = word.getBytes(Charset.forName(code.java));
            for (byte b : bytes) {
                int value = b & 0xff;
                if (escaped && value >= 0x80 || value == '\\' || value == '{' || value == '}') {
                    write(rtf, String.format("\\'%02x", value));
                } else {
                    rtf.write(value);
                }
            }
        }
    }

    /** A double-byte character with something between its two bytes. */
    static void split(ByteArrayOutputStream rtf, Code code) throws Exception {
        byte[] bytes = pick(code.words).getBytes(Charset.forName(code.java));
        if (bytes.length < 2) return;
        write(rtf, String.format("\\'%02x", bytes[0] & 0xff));
        write(rtf, pick("{", "}", "\\b ", " ", "\\par ", "\\f0 ", "{\\i}", "\r\n", "\\u65?"));
        write(rtf, String.format("\\'%02x", bytes[1] & 0xff));
    }

    // ------------------------------------------------------------ reuse

    static final String[] EMPTY_TYPES = {"image/png", "application/zip", "image/jpeg", "application/x-tar", "image/gif"};

    static void reuseGroup(Path group, int index) throws Exception {
        Files.createDirectories(group);
        boolean rtf = index % 4 != 3;
        Files.writeString(group.resolve("group.type"), rtf ? "application/rtf" : pick(EMPTY_TYPES));
        if (random.nextInt(8) == 0) {
            Files.writeString(group.resolve("group.encoding"), pick("UTF-8", "ISO-8859-1"));
        }
        int members = 2 + random.nextInt(4);
        for (int m = 0; m < members; m++) {
            byte[] bytes;
            if (random.nextInt(12) == 0) {
                bytes = new byte[0];
            } else if (rtf) {
                bytes = reuseRtf().getBytes(StandardCharsets.ISO_8859_1);
            } else {
                bytes = new byte[1 + random.nextInt(40)];
                random.nextBytes(bytes);
            }
            Files.write(group.resolve(String.format("%02d.bin", m)), bytes);
        }
    }

    static String reuseRtf() {
        StringBuilder rtf = new StringBuilder("{\\rtf1\\ansi\\ansicpg1252");
        if (random.nextInt(5) > 0) {
            rtf.append("{\\info");
            String[] fields = {"title", "author", "subject", "keywords", "category", "comment", "company",
                "manager", "template", "title", "author", "title"};
            int n = random.nextInt(5);
            for (int i = 0; i < n; i++) {
                rtf.append("{\\").append(pick(fields)).append(' ')
                    .append(pick("Report", "", "Ann", "Bob Smith", "caf\\'e9", "two words", "\\u8364?")).append('}');
            }
            if (random.nextInt(3) == 0) rtf.append("{\\creatim\\yr2001\\mo2\\dy3\\hr4\\min5}");
            if (random.nextInt(3) == 0) rtf.append("{\\nofpages").append(random.nextInt(9)).append('}');
            if (random.nextInt(4) == 0) rtf.append("{\\nofwords").append(random.nextInt(99)).append('}');
            if (random.nextInt(5) == 0) rtf.append("{\\nofchars").append(random.nextInt(999)).append('}');
            rtf.append('}');
        }
        int pieces = random.nextInt(6);
        for (int i = 0; i < pieces; i++) {
            rtf.append(pick("Body text ", "\\par ", "{\\b bold} ", "caf\\'e9 ", "\\u8364? ",
                "{\\field{\\*\\fldinst{HYPERLINK \"http://example.com/\"}}{\\fldrslt{link}}} ", "\\tab x",
                "{\\object\\objemb{\\*\\objdata 0105}}", "{\\pict\\pngblip 89504e470d0a1a0a}"));
        }
        if (random.nextInt(10) > 0) rtf.append('}');
        return rtf.toString();
    }

    // ------------------------------------------------------------ pictures

    static void pictures(Path out) throws Exception {
        String[][] data = {
            {"rtf", hex("{\\rtf1\\ansi embedded {\\b rich} text\\par second}")},
            {"rtf-info", hex("{\\rtf1{\\info{\\title Inner}}inner body}")},
            {"pdf", hex(pdf())},
            {"text", hex("hello plain text\nsecond line\n")},
            {"html", hex("<html><head><title>T</title></head><body><p>html body</p></body></html>")},
            {"xml", hex("<?xml version=\"1.0\"?><root><a>xml text</a></root>")},
            {"zip", "504b0304140000000000"},
            {"ole", "d0cf11e0a1b11ae1000000000000000000000000"},
            {"random", "13a7c0ffee0042"},
            {"png", "89504e470d0a1a0a0000000d49484452"},
            {"one", "00"},
            {"empty", ""},
            {"utf16", "fffe680069002000"},
            {"gzip", "1f8b0800000000000000"},
            {"wmf", "d7cdc69a0000"},
        };
        String[] names = {"described", "blank", "none", "named-pdf"};
        Path dataDirectory = out.resolveSibling(out.getFileName() + "-data");
        Files.createDirectories(dataDirectory);
        for (String[] entry : data) {
            Files.write(dataDirectory.resolve(entry[0] + ".bin"), unhex(entry[1]));
            for (String name : names) {
                for (boolean object : new boolean[] {false, true}) {
                    String picture = "{\\pict" + picprop(name) + "\\pngblip\\picw10\\pich10 " + entry[1] + "}";
                    String body = object
                        ? "{\\object\\objemb{\\*\\objclass Paint}{\\result {\\*\\shppict" + picture + "}}}"
                        : "{\\*\\shppict" + picture + "}";
                    String rtf = "{\\rtf1\\ansi before " + body + " after\\par}";
                    Files.write(out.resolve(entry[0] + "-" + name + (object ? "-object" : "") + ".rtf"),
                        rtf.getBytes(StandardCharsets.ISO_8859_1));
                }
            }
        }
        // two pictures: the unknown-file counter and the thumbnail counter advance
        String twice = "{\\rtf1 a{\\pict\\pngblip " + hex("{\\rtf1 first}") + "}b{\\pict\\pngblip "
            + hex("{\\rtf1 second}") + "}c}";
        Files.write(out.resolve("rtf-twice.rtf"), twice.getBytes(StandardCharsets.ISO_8859_1));
        String nested = "{\\rtf1 outer{\\pict\\pngblip " + hex("{\\rtf1 middle{\\pict\\pngblip "
            + hex("{\\rtf1 innermost}") + "}end}") + "}tail}";
        Files.write(out.resolve("rtf-nested.rtf"), nested.getBytes(StandardCharsets.ISO_8859_1));
        String bin = "{\\rtf1 x{\\pict\\pngblip\\bin16 {\\rtf1 binary}}y}";
        Files.write(out.resolve("rtf-bin.rtf"), bin.getBytes(StandardCharsets.ISO_8859_1));
    }

    static String picprop(String name) {
        switch (name) {
            case "described": return "{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv picture.png}}}";
            case "blank": return "{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv }}}";
            case "named-pdf": return "{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv C:\\\\dir\\\\file.pdf}}}";
            default: return "";
        }
    }

    static String pdf() {
        String stream = "BT /F1 12 Tf 72 700 Td (pdf inside rtf) Tj ET";
        String[] objects = {
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>",
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
            "<</Length " + stream.length() + ">>stream\n" + stream + "\nendstream",
        };
        StringBuilder pdf = new StringBuilder("%PDF-1.4\n");
        int[] offsets = new int[objects.length];
        for (int i = 0; i < objects.length; i++) {
            offsets[i] = pdf.length();
            pdf.append(i + 1).append(" 0 obj\n").append(objects[i]).append("\nendobj\n");
        }
        int xref = pdf.length();
        pdf.append("xref\n0 ").append(objects.length + 1).append("\n0000000000 65535 f \n");
        for (int offset : offsets) pdf.append(String.format("%010d 00000 n \n", offset));
        pdf.append("trailer\n<</Size ").append(objects.length + 1).append("/Root 1 0 R>>\nstartxref\n")
            .append(xref).append("\n%%EOF\n");
        return pdf.toString();
    }

    static String hex(String text) {
        StringBuilder hex = new StringBuilder();
        for (byte b : text.getBytes(StandardCharsets.ISO_8859_1)) hex.append(String.format("%02x", b & 0xff));
        return hex.toString();
    }

    static byte[] unhex(String hex) {
        byte[] bytes = new byte[hex.length() / 2];
        for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) Integer.parseInt(hex.substring(2 * i, 2 * i + 2), 16);
        return bytes;
    }

    static void write(ByteArrayOutputStream out, String text) {
        byte[] bytes = text.getBytes(StandardCharsets.ISO_8859_1);
        out.write(bytes, 0, bytes.length);
    }

    @SafeVarargs
    static <T> T pick(T... values) {
        return values[random.nextInt(values.length)];
    }
}
