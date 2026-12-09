import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;

import org.apache.fontbox.ttf.TrueTypeFont;
import org.apache.fontbox.util.BoundingBox;
import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSBase;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDResources;
import org.apache.pdfbox.pdmodel.font.PDCIDFont;
import org.apache.pdfbox.pdmodel.font.PDCIDFontType2;
import org.apache.pdfbox.pdmodel.font.PDFont;
import org.apache.pdfbox.pdmodel.font.PDFontDescriptor;
import org.apache.pdfbox.pdmodel.font.PDTrueTypeFont;
import org.apache.pdfbox.pdmodel.font.PDType0Font;
import org.apache.pdfbox.pdmodel.font.PDType1Font;
import org.apache.pdfbox.pdmodel.font.encoding.GlyphList;
import org.apache.pdfbox.pdmodel.font.encoding.WinAnsiEncoding;
import org.apache.pdfbox.util.Matrix;
import org.apache.pdfbox.util.Vector;

/**
 * Font vectors for froe's port of PDFBox 2.0.35's PDFont hierarchy
 * (crates/froe/src/tika/pdf/font).
 *
 * <p>{@code java GenPdfFont write <out-dir> <font-dir>} writes one-page PDFs
 * whose page resources hold the fonts under test (standard 14 with and
 * without descriptors, Widths and Differences; TrueType embedded and not;
 * Type 0 Identity-H/V with DejaVu; Type 3; CID fonts on predefined CMaps;
 * malformed dictionaries). {@code java GenPdfFont dump <dir>} loads every
 * PDF as Tika does ({@code PDDocument.load}) and writes {@code NAME.txt}
 * beside it: per font, what the text engine reads from it.
 *
 * <p>Dump lines (floats as their {@code Float.floatToIntBits} in hex,
 * strings as UTF-16 code units in hex, {@code null}, or {@code !io:Class} /
 * {@code !rt:Class} for an IOException / another throwable):
 * <pre>
 * F name                          the resource name
 * class Simple                    or the creation failure
 * name s | vertical 0/1 | simple 0/1 | type3 0/1
 * space f | avg f | bbox f f f f | desc cap ascent descent | matrix 6f | upem i
 * read hexbytes code:length ...   readCode over a byte string until it ends
 * c code width dx dy unicode unicodeGlyphList [px py]
 * </pre>
 */
public class GenPdfFont {
    static String fontDirectory;
    static PDDocument document;
    static final GlyphList LEGACY;

    static {
        try {
            java.io.InputStream input = GlyphList.class.getResourceAsStream(
                    "/org/apache/pdfbox/resources/glyphlist/additional.txt");
            LEGACY = new GlyphList(GlyphList.getAdobeGlyphList(), input);
            input.close();
        } catch (IOException e) {
            throw new RuntimeException(e);
        }
    }

    public static void main(String[] args) throws Exception {
        if (args[0].equals("write")) {
            fontDirectory = args[2];
            write(Paths.get(args[1]));
        } else {
            File[] files = new File(args[1]).listFiles();
            Arrays.sort(files);
            for (File file : files) {
                if (file.getName().endsWith(".pdf")) {
                    dump(file);
                }
            }
        }
    }

    // ---------------------------------------------------------------- dump

    static void dump(File file) throws Exception {
        String base = file.getName().substring(0, file.getName().length() - 4);
        try (PDDocument loaded = PDDocument.load(file);
             PrintWriter out = new PrintWriter(new File(file.getParentFile(), base + ".txt"), "UTF-8")) {
            PDResources resources = loaded.getPage(0).getResources();
            List<String> names = new ArrayList<String>();
            for (COSName name : resources.getFontNames()) {
                names.add(name.getName());
            }
            for (String name : names) {
                out.println("F " + name);
                PDFont font;
                try {
                    font = resources.getFont(COSName.getPDFName(name));
                } catch (Throwable t) {
                    out.println("class " + error(t));
                    continue;
                }
                if (font == null) {
                    out.println("class null");
                    continue;
                }
                out.println("class " + font.getClass().getSimpleName());
                dumpFont(font, out);
            }
        }
    }

    static void dumpFont(PDFont font, PrintWriter out) {
        out.println("name " + string(font.getName()));
        out.println("vertical " + (font.isVertical() ? 1 : 0));
        out.println("simple " + (font instanceof org.apache.pdfbox.pdmodel.font.PDSimpleFont ? 1 : 0));
        out.println("type3 " + (font instanceof org.apache.pdfbox.pdmodel.font.PDType3Font ? 1 : 0));
        try {
            out.println("space " + bits(font.getSpaceWidth()));
        } catch (Throwable t) {
            out.println("space " + error(t));
        }
        try {
            out.println("avg " + bits(font.getAverageFontWidth()));
        } catch (Throwable t) {
            out.println("avg " + error(t));
        }
        try {
            BoundingBox box = font.getBoundingBox();
            out.println("bbox " + bits(box.getLowerLeftX()) + " " + bits(box.getLowerLeftY()) + " "
                    + bits(box.getUpperRightX()) + " " + bits(box.getUpperRightY()));
        } catch (Throwable t) {
            out.println("bbox " + error(t));
        }
        PDFontDescriptor descriptor = font.getFontDescriptor();
        if (descriptor == null) {
            out.println("desc null");
        } else {
            out.println("desc " + bits(descriptor.getCapHeight()) + " " + bits(descriptor.getAscent())
                    + " " + bits(descriptor.getDescent()));
        }
        try {
            Matrix m = font.getFontMatrix();
            out.println("matrix " + bits(m.getValue(0, 0)) + " " + bits(m.getValue(0, 1)) + " "
                    + bits(m.getValue(1, 0)) + " " + bits(m.getValue(1, 1)) + " "
                    + bits(m.getValue(2, 0)) + " " + bits(m.getValue(2, 1)));
        } catch (Throwable t) {
            out.println("matrix " + error(t));
        }
        out.println("upem " + unitsPerEm(font));
        List<Integer> codes = new ArrayList<Integer>();
        if (font instanceof PDType0Font) {
            byte[][] samples = {
                {0, 0, 0, 1, 0, 32, 0, 65, 1, 0, 0x30, 0x42, 0x4e, 0},
                {(byte) 0x82, (byte) 0xa0, 0x41, (byte) 0x88, (byte) 0x9f, 0x20, (byte) 0xff},
                {0x41},
                {}};
            for (byte[] sample : samples) {
                out.println("read " + hex(sample) + " " + readCodes(font, sample, codes));
            }
            for (int code : new int[] {0, 1, 2, 3, 32, 65, 100, 255, 256, 1000, 0x3042, 0x4e00,
                    0x82a0, 0xffff, 0x10000, -1}) {
                if (!codes.contains(code)) {
                    codes.add(code);
                }
            }
        } else {
            for (int code = 0; code < 256; code++) {
                codes.add(code);
            }
            codes.add(256);
            codes.add(-1);
        }
        for (int code : codes) {
            out.println("c " + code + " " + perCode(font, code));
        }
    }

    static String perCode(PDFont font, int code) {
        StringBuilder line = new StringBuilder();
        try {
            line.append(bits(font.getWidth(code)));
        } catch (Throwable t) {
            line.append(error(t));
        }
        try {
            Vector d = font.getDisplacement(code);
            line.append(' ').append(bits(d.getX())).append(' ').append(bits(d.getY()));
        } catch (Throwable t) {
            line.append(' ').append(error(t)).append(' ').append(error(t));
        }
        try {
            line.append(' ').append(string(font.toUnicode(code)));
        } catch (Throwable t) {
            line.append(' ').append(error(t));
        }
        try {
            line.append(' ').append(string(font.toUnicode(code, LEGACY)));
        } catch (Throwable t) {
            line.append(' ').append(error(t));
        }
        if (font.isVertical()) {
            try {
                Vector v = font.getPositionVector(code);
                line.append(' ').append(bits(v.getX())).append(' ').append(bits(v.getY()));
            } catch (Throwable t) {
                line.append(' ').append(error(t)).append(' ').append(error(t));
            }
        }
        return line.toString();
    }

    static String unitsPerEm(PDFont font) {
        try {
            TrueTypeFont ttf = null;
            if (font instanceof PDTrueTypeFont) {
                ttf = ((PDTrueTypeFont) font).getTrueTypeFont();
            } else if (font instanceof PDType0Font) {
                PDCIDFont cidFont = ((PDType0Font) font).getDescendantFont();
                if (cidFont instanceof PDCIDFontType2) {
                    ttf = ((PDCIDFontType2) cidFont).getTrueTypeFont();
                }
            }
            return ttf == null ? "null" : Integer.toString(ttf.getUnitsPerEm());
        } catch (Throwable t) {
            return error(t);
        }
    }

    static String readCodes(PDFont font, byte[] bytes, List<Integer> codes) {
        StringBuilder line = new StringBuilder();
        ByteArrayInputStream in = new ByteArrayInputStream(bytes);
        try {
            while (in.available() > 0) {
                int before = in.available();
                int code = font.readCode(in);
                line.append(code).append(':').append(before - in.available()).append(' ');
                if (!codes.contains(code)) {
                    codes.add(code);
                }
            }
            line.append('.');
        } catch (Throwable t) {
            line.append(error(t));
        }
        return line.toString();
    }

    static String bits(float value) {
        return String.format("%08x", Float.floatToRawIntBits(value));
    }

    static String string(String value) {
        if (value == null) {
            return "null";
        }
        StringBuilder hex = new StringBuilder("u:");
        for (int i = 0; i < value.length(); i++) {
            hex.append(String.format("%04x", (int) value.charAt(i)));
        }
        return hex.toString();
    }

    static String hex(byte[] bytes) {
        StringBuilder hex = new StringBuilder("h:");
        for (byte b : bytes) {
            hex.append(String.format("%02x", b & 0xff));
        }
        return hex.toString();
    }

    static String error(Throwable t) {
        return (t instanceof IOException ? "!io:" : "!rt:") + t.getClass().getSimpleName();
    }

    // ---------------------------------------------------------------- write

    static void write(Path out) throws Exception {
        Files.createDirectories(out);
        save(out, "01-standard14", standard14());
        save(out, "02-standard14-variants", standard14Variants());
        save(out, "03-type1-other", type1Other());
        save(out, "04-truetype", trueType());
        save(out, "05-type0-dejavu", type0());
        save(out, "06-type3", type3());
        save(out, "07-cid-predefined", cidPredefined());
        save(out, "08-malformed", malformed());
        save(out, "09-substitutes", substitutes());
    }

    interface Fonts {
        List<COSDictionary> make() throws Exception;
    }

    static void save(Path out, String name, Fonts fonts) throws Exception {
        try (PDDocument doc = new PDDocument()) {
            document = doc;
            PDPage page = new PDPage();
            doc.addPage(page);
            COSDictionary fontResources = new COSDictionary();
            List<COSDictionary> list = fonts.make();
            StringBuilder content = new StringBuilder("BT\n");
            for (int i = 0; i < list.size(); i++) {
                fontResources.setItem(COSName.getPDFName("F" + i), list.get(i));
                content.append("/F").append(i).append(" 10 Tf 10 ").append(700 - i * 12)
                        .append(" Td (A) Tj\n");
            }
            content.append("ET\n");
            COSDictionary resources = new COSDictionary();
            resources.setItem(COSName.FONT, fontResources);
            page.getCOSObject().setItem(COSName.RESOURCES, resources);
            page.getCOSObject().setItem(COSName.CONTENTS, stream(content.toString().getBytes(StandardCharsets.ISO_8859_1), false));
            COSArray ids = new COSArray();
            ids.add(new COSString(new byte[16]));
            ids.add(new COSString(new byte[16]));
            doc.getDocument().getTrailer().setItem(COSName.ID, ids);
            doc.save(out.resolve(name + ".pdf").toFile());
        }
    }

    static COSStream stream(byte[] bytes, boolean flate) throws IOException {
        COSStream stream = document.getDocument().createCOSStream();
        OutputStream output = flate ? stream.createOutputStream(COSName.FLATE_DECODE) : stream.createOutputStream();
        output.write(bytes);
        output.close();
        return stream;
    }

    static COSArray array(Object... values) {
        COSArray array = new COSArray();
        for (Object value : values) {
            array.add(cos(value));
        }
        return array;
    }

    static COSBase cos(Object value) {
        if (value instanceof COSBase) {
            return (COSBase) value;
        } else if (value instanceof Integer) {
            return COSInteger.get((Integer) value);
        } else if (value instanceof Float) {
            return new COSFloat((Float) value);
        } else if (value instanceof Double) {
            return new COSFloat(((Double) value).floatValue());
        } else if (value instanceof String && ((String) value).startsWith("/")) {
            return COSName.getPDFName(((String) value).substring(1));
        } else if (value instanceof String) {
            return new COSString((String) value);
        } else if (value instanceof Object[]) {
            return array((Object[]) value);
        }
        throw new IllegalArgumentException(String.valueOf(value));
    }

    static COSDictionary dict(Object... keyValues) {
        COSDictionary dictionary = new COSDictionary();
        for (int i = 0; i < keyValues.length; i += 2) {
            if (keyValues[i + 1] != null) {
                dictionary.setItem(COSName.getPDFName((String) keyValues[i]), cos(keyValues[i + 1]));
            }
        }
        return dictionary;
    }

    static COSDictionary font(String subtype, String baseFont, Object... more) {
        Object[] all = new Object[more.length + 6];
        all[0] = "Type";
        all[1] = "/Font";
        all[2] = "Subtype";
        all[3] = "/" + subtype;
        all[4] = "BaseFont";
        all[5] = "/" + baseFont;
        System.arraycopy(more, 0, all, 6, more.length);
        return dict(all);
    }

    static Object[] widths(int count, int start, int step) {
        Object[] widths = new Object[count];
        for (int i = 0; i < count; i++) {
            widths[i] = start + i * step;
        }
        return widths;
    }

    static COSStream toUnicode(String body) throws IOException {
        String cmap = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n"
                + "/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n"
                + "/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n" + body
                + "endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        return stream(cmap.getBytes(StandardCharsets.ISO_8859_1), false);
    }

    static final String[] STANDARD = {"Courier", "Courier-Bold", "Courier-BoldOblique",
        "Courier-Oblique", "Helvetica", "Helvetica-Bold", "Helvetica-BoldOblique",
        "Helvetica-Oblique", "Symbol", "Times-Bold", "Times-BoldItalic", "Times-Italic",
        "Times-Roman", "ZapfDingbats"};

    static Fonts standard14() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            for (String name : STANDARD) {
                list.add(font("Type1", name));
            }
            for (String name : STANDARD) {
                list.add(font("Type1", name, "Encoding", "/WinAnsiEncoding"));
            }
            return list;
        };
    }

    static Fonts standard14Variants() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            list.add(font("Type1", "Helvetica", "Encoding", "/MacRomanEncoding"));
            list.add(font("Type1", "Times-Roman", "Encoding", "/StandardEncoding"));
            list.add(font("Type1", "Courier", "Encoding", "/MacExpertEncoding"));
            list.add(font("Type1", "Helvetica", "Encoding", "/NoSuchEncoding"));
            list.add(font("Type1", "ZapfDingbats", "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "Symbol", "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "Arial,Bold", "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "TimesNewRoman"));
            list.add(font("Type1", "CourierNew,BoldItalic", "Encoding", "/WinAnsiEncoding"));
            // Differences that only restate the base encoding: still standard 14.
            list.add(font("Type1", "Helvetica", "Encoding", dict("Type", "/Encoding",
                    "BaseEncoding", "/WinAnsiEncoding", "Differences", array(65, "/A", "/B"))));
            // Differences that change names, with and without Widths.
            list.add(font("Type1", "Helvetica", "Encoding", dict("Type", "/Encoding",
                    "BaseEncoding", "/WinAnsiEncoding", "Differences",
                    array(65, "/B", "/C", 97, "/space", "/bullet", "/nbspace", "/sfthyphen", "/uni0041", "/g12", "/zzz", 1, "/space"))));
            list.add(font("Type1", "Helvetica", "Encoding", dict("Type", "/Encoding",
                    "Differences", array(32, "/a", "/b", 200, "/Euro", "/.notdef"))));
            list.add(font("Type1", "Times-Roman", "FirstChar", 32, "LastChar", 126,
                    "Widths", array(widths(95, 100, 3)), "Encoding", dict("Differences", array(33, "/space"))));
            list.add(font("Type1", "Symbol", "Encoding", dict("Differences", array(65, "/Alpha", "/zeta"))));
            list.add(font("Type1", "ZapfDingbats", "Encoding", dict("Differences", array(65, "/a1", "/a2"))));
            // Widths with descriptors.
            COSDictionary descriptor = dict("Type", "/FontDescriptor", "FontName", "/Helvetica",
                    "Flags", 32, "FontBBox", array(-166, -225, 1000, 931), "ItalicAngle", 0,
                    "Ascent", 718, "Descent", -207, "CapHeight", 718, "StemV", 88, "MissingWidth", 333);
            list.add(font("Type1", "Helvetica", "FirstChar", 65, "LastChar", 70,
                    "Widths", array(500, 510.5f, "/x", 530, 540, 550), "FontDescriptor", descriptor,
                    "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "Helvetica", "FirstChar", 65, "LastChar", 90,
                    "Widths", array(500, 510, 520), "Encoding", "/WinAnsiEncoding"));
            COSDictionary noBox = dict("Type", "/FontDescriptor", "FontName", "/Times-Bold",
                    "Flags", 34, "ItalicAngle", 0, "Ascent", 683, "Descent", -217, "CapHeight", -676);
            list.add(font("Type1", "Times-Bold", "FontDescriptor", noBox, "Encoding", "/WinAnsiEncoding"));
            COSDictionary symbolic = dict("Type", "/FontDescriptor", "FontName", "/Courier",
                    "Flags", 4, "FontBBox", array(0, 0, 0, 0), "MissingWidth", 0);
            list.add(font("Type1", "Courier", "FontDescriptor", symbolic, "Encoding",
                    dict("Differences", array(65, "/B"))));
            list.add(font("Type1", "Courier", "FontDescriptor", symbolic, "FirstChar", 0, "LastChar", 3,
                    "Widths", array(0, 0, -5, 0)));
            // ToUnicode CMaps.
            list.add(font("Type1", "Helvetica", "Encoding", "/WinAnsiEncoding", "ToUnicode",
                    toUnicode("1 begincodespacerange\n<00> <FF>\nendcodespacerange\n"
                            + "2 beginbfchar\n<41> <0062>\n<20> <0020>\nendbfchar\n"
                            + "1 beginbfrange\n<61> <63> [<0078> <00790079> <D83DDE00>]\nendbfrange\n")));
            list.add(font("Type1", "Helvetica", "Encoding", "/WinAnsiEncoding", "ToUnicode",
                    toUnicode("1 begincodespacerange\n<00> <FF>\nendcodespacerange\n"
                            + "1 beginbfchar\n<41> <0020>\nendbfchar\n")));
            list.add(font("Type1", "Helvetica", "Encoding", "/WinAnsiEncoding", "ToUnicode", "/Identity-H"));
            list.add(font("Type1", "Helvetica", "ToUnicode", toUnicode("")));
            list.add(font("Type1", "Helvetica", "ToUnicode", 12));
            return list;
        };
    }

    static Fonts type1Other() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            COSDictionary descriptor = dict("Type", "/FontDescriptor", "FontName", "/Verdana",
                    "Flags", 32, "FontBBox", array(-50, -200, 1000, 900), "ItalicAngle", 0,
                    "Ascent", 1005, "Descent", -209, "CapHeight", 727, "StemV", 80);
            list.add(font("Type1", "Verdana", "FirstChar", 32, "LastChar", 126,
                    "Widths", array(widths(95, 300, 5)), "FontDescriptor", descriptor,
                    "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "Verdana", "FirstChar", 32, "LastChar", 126,
                    "Widths", array(widths(95, 300, 5)), "FontDescriptor", descriptor,
                    "Encoding", "/WinAnsiEncoding", "ToUnicode",
                    toUnicode("1 begincodespacerange\n<00> <FF>\nendcodespacerange\n"
                            + "1 beginbfchar\n<20> <0020>\nendbfchar\n")));
            list.add(font("MMType1", "Helvetica", "Encoding", "/WinAnsiEncoding"));
            list.add(font("Foo", "Times-Italic", "Encoding", "/WinAnsiEncoding"));
            list.add(dict("Type", "/Font", "Subtype", "/Type1", "Encoding", "/WinAnsiEncoding"));
            list.add(dict("Type", "/Font", "Subtype", "/Type1", "BaseFont", "Helvetica"));
            list.add(dict("Type", "/Foo", "Subtype", "/Type1", "BaseFont", "/Courier"));
            return list;
        };
    }

    static Fonts trueType() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            COSDictionary sans = PDTrueTypeFont.load(document, new File(fontDirectory, "DejaVuSans.ttf"),
                    WinAnsiEncoding.INSTANCE).getCOSObject();
            list.add(sans);
            COSBase program = sans.getCOSDictionary(COSName.FONT_DESC).getItem(COSName.FONT_FILE2);
            // Embedded, symbolic, no Encoding: the built-in encoding from cmap and post.
            COSDictionary symbolic = dict("Type", "/FontDescriptor", "FontName", "/DejaVuSans",
                    "Flags", 4, "FontBBox", array(-1021, -463, 1793, 1232), "ItalicAngle", 0,
                    "Ascent", 928, "Descent", -236, "CapHeight", 0, "FontFile2", program);
            list.add(font("TrueType", "DejaVuSans", "FontDescriptor", symbolic));
            COSDictionary nonSymbolic = dict("Type", "/FontDescriptor", "FontName", "/DejaVuSans",
                    "Flags", 32, "ItalicAngle", 0, "Ascent", 928, "Descent", -236,
                    "FontFile2", program);
            list.add(font("TrueType", "DejaVuSans-Bold", "FontDescriptor", nonSymbolic,
                    "Encoding", dict("BaseEncoding", "/MacRomanEncoding", "Differences", array(65, "/eacute", "/uni20AC", "/g100"))));
            list.add(font("TrueType", "DejaVuSans-Bold", "FontDescriptor", nonSymbolic,
                    "FirstChar", 32, "LastChar", 40, "Widths", array(widths(9, 600, 1))));
            // Damaged font program: falls back to a substitute.
            COSDictionary damaged = dict("Type", "/FontDescriptor", "FontName", "/Broken",
                    "Flags", 32, "FontBBox", array(0, -200, 1000, 800), "Ascent", 800, "Descent", -200,
                    "CapHeight", 700, "FontFile2", stream("not a font".getBytes(StandardCharsets.ISO_8859_1), false));
            list.add(font("TrueType", "Broken", "FontDescriptor", damaged, "FirstChar", 32,
                    "LastChar", 126, "Widths", array(widths(95, 500, 0)), "Encoding", "/WinAnsiEncoding"));
            // Not embedded.
            COSDictionary arial = dict("Type", "/FontDescriptor", "FontName", "/Arial",
                    "Flags", 32, "FontBBox", array(-665, -325, 2000, 1040), "ItalicAngle", 0,
                    "Ascent", 905, "Descent", -212, "CapHeight", 716, "AvgWidth", 441, "MaxWidth", 2000, "StemV", 80);
            list.add(font("TrueType", "Arial", "FirstChar", 32, "LastChar", 126,
                    "Widths", array(widths(95, 250, 7)), "FontDescriptor", arial, "Encoding", "/WinAnsiEncoding"));
            list.add(font("TrueType", "Arial,Bold", "FirstChar", 32, "LastChar", 126,
                    "Widths", array(widths(95, 250, 7)), "Encoding", "/WinAnsiEncoding"));
            list.add(font("TrueType", "Calibri", "Encoding", "/WinAnsiEncoding"));
            return list;
        };
    }

    /** Embeds a subset of printable ASCII and a few more (PDPageContentStream would). */
    static void addSubsetCodePoints(PDType0Font font) throws IOException {
        for (int codePoint = 0x20; codePoint < 0x7f; codePoint++) {
            font.addToSubset(codePoint);
        }
        for (int codePoint : new int[] {0xa2, 0x13d, 0x13e, 0x453, 0x20ac}) {
            font.addToSubset(codePoint);
        }
        font.subset();
    }

    static Fonts type0() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            // A subset only embeds the code points added to it before saving.
            PDType0Font subset = PDType0Font.load(document, new File(fontDirectory, "DejaVuSans.ttf"));
            addSubsetCodePoints(subset);
            list.add(subset.getCOSObject());
            PDType0Font full = PDType0Font.load(document,
                    new java.io.FileInputStream(new File(fontDirectory, "DejaVuSansMono.ttf")), false);
            list.add(full.getCOSObject());
            PDType0Font vertical = PDType0Font.loadVertical(document, new File(fontDirectory, "DejaVuSansMono.ttf"));
            addSubsetCodePoints(vertical);
            list.add(vertical.getCOSObject());
            // Without ToUnicode: the embedded font's cmap answers. A copy of
            // the full font's dictionary, sharing its descendant and program.
            COSDictionary bare = new COSDictionary();
            for (Map.Entry<COSName, COSBase> entry : full.getCOSObject().entrySet()) {
                if (!COSName.TO_UNICODE.equals(entry.getKey())) {
                    bare.setItem(entry.getKey(), entry.getValue());
                }
            }
            list.add(bare);
            return list;
        };
    }

    static COSDictionary type3(Object widths, Object matrix, Object bbox, Object encoding, Object name) throws IOException {
        COSDictionary procs = dict(
                "a", stream("500 0 d0 0 0 m 1 1 l S".getBytes(StandardCharsets.ISO_8859_1), false),
                "b", stream("600 0 -10 -20 610 700 d1".getBytes(StandardCharsets.ISO_8859_1), false),
                "c", stream("0 0 m".getBytes(StandardCharsets.ISO_8859_1), false),
                "space", stream("250 0 d0".getBytes(StandardCharsets.ISO_8859_1), false),
                "e", stream(new byte[0], false),
                "f", stream("(x) 0 d0".getBytes(StandardCharsets.ISO_8859_1), false),
                "g", stream("700.5 0 0 0 100 100 d1".getBytes(StandardCharsets.ISO_8859_1), false));
        return dict("Type", "/Font", "Subtype", "/Type3", "Name", name, "FontMatrix", matrix,
                "FontBBox", bbox, "CharProcs", procs, "Encoding", encoding,
                "FirstChar", widths == null ? null : 97, "LastChar", widths == null ? null : 103, "Widths", widths);
    }

    static Fonts type3() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            COSDictionary encoding = dict("Type", "/Encoding",
                    "Differences", array(32, "/space", 97, "/a", "/b", "/c", "/d", "/e", "/f", "/g"));
            list.add(type3(array(500, 600, 0, 700, 800, 900, 1000), array(0.001, 0, 0, 0.001, 0, 0),
                    array(0, 0, 1000, 1000), encoding, null));
            list.add(type3(null, array(0.01, 0, 0, 0.01, 5, 7), array(0, 0, 0, 0), encoding, "/F3"));
            list.add(type3(array(5, 6), array(1, 2, 3), array(-10, -10, 100, 100), "/WinAnsiEncoding", "/Helvetica"));
            list.add(type3(null, array(0.001, 0, 0, 0.002, 0, 0), null, dict("Differences", array(97, "/b", "/g", "/q")), null));
            return list;
        };
    }

    static COSDictionary cidFont(String subtype, String baseFont, Object ordering, Object w, Object descriptor, Object... more) {
        Object[] all = new Object[more.length + 8];
        all[0] = "CIDSystemInfo";
        all[1] = ordering == null ? null : dict("Registry", "Adobe", "Ordering", ordering, "Supplement", 6);
        all[2] = "W";
        all[3] = w;
        all[4] = "FontDescriptor";
        all[5] = descriptor;
        all[6] = "DW";
        all[7] = 1000;
        System.arraycopy(more, 0, all, 8, more.length);
        return font(subtype, baseFont, all);
    }

    static COSDictionary type0(String baseFont, Object encoding, COSDictionary descendant, Object... more) {
        Object[] all = new Object[more.length + 4];
        all[0] = "Encoding";
        all[1] = encoding;
        all[2] = "DescendantFonts";
        all[3] = array(descendant);
        System.arraycopy(more, 0, all, 4, more.length);
        return font("Type0", baseFont, all);
    }

    static Fonts cidPredefined() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            COSDictionary descriptor = dict("Type", "/FontDescriptor", "FontName", "/KozMinPro-Regular",
                    "Flags", 6, "FontBBox", array(-195, -272, 1110, 1075), "ItalicAngle", 0,
                    "Ascent", 880, "Descent", -120, "CapHeight", 740, "StemV", 86);
            COSArray w = array(1, array(250, 333.5f, 408), 100, 200, 500, 231, 632, 500, 0x3042, array(1000, 900), "/bad", 5, 7);
            list.add(type0("KozMinPro-Regular-UniJIS-UCS2-H", "/UniJIS-UCS2-H",
                    cidFont("CIDFontType0", "KozMinPro-Regular", "Japan1", w, descriptor)));
            list.add(type0("KozMinPro-Regular-90ms-RKSJ-H", "/90ms-RKSJ-H",
                    cidFont("CIDFontType0", "KozMinPro-Regular", "Japan1", w, descriptor)));
            list.add(type0("STSong-Light-UniGB-UCS2-H", "/UniGB-UCS2-H",
                    cidFont("CIDFontType0", "STSong-Light", "GB1", null, descriptor)));
            list.add(type0("KozMinPro-Regular-Identity-V", "/Identity-V",
                    cidFont("CIDFontType0", "KozMinPro-Regular", "Japan1", w, descriptor,
                            "DW2", array(900, -1100),
                            "W2", array(1, array(-1000, 500, 880, -900, 400, 800), 100, 102, -500, 250, 770))));
            list.add(type0("KozMinPro-Regular-Identity-H", "/Identity-H",
                    cidFont("CIDFontType0", "KozMinPro-Regular", "Japan1", w, descriptor)));
            list.add(type0("Foo-Identity-H", "/Identity-H",
                    cidFont("CIDFontType2", "Foo", null, w, descriptor), "ToUnicode",
                    toUnicode("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n"
                            + "2 beginbfchar\n<0001> <0041>\n<0003> <0020>\nendbfchar\n")));
            list.add(type0("Foo-Identity-H", "/Identity-H",
                    cidFont("CIDFontType2", "Foo", "Korea1", w, descriptor)));
            list.add(type0("NoDescriptor", "/UniKS-UCS2-H",
                    cidFont("CIDFontType0", "HYSMyeongJo-Medium", "Korea1", w, null)));
            list.add(type0("Custom", toUnicode("1 begincodespacerange\n<00> <80>\n<8140> <FFFF>\nendcodespacerange\n"
                            + "1 begincidrange\n<20> <7e> 1\nendcidrange\n1 begincidchar\n<8140> 633\nendcidchar\n"),
                    cidFont("CIDFontType0", "KozMinPro-Regular", "Japan1", w, descriptor)));
            return list;
        };
    }

    static Fonts malformed() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            list.add(font("Type0", "NoDescendants", "Encoding", "/Identity-H"));
            list.add(font("Type0", "EmptyDescendants", "Encoding", "/Identity-H", "DescendantFonts", array()));
            list.add(font("Type0", "BadDescendant", "Encoding", "/Identity-H", "DescendantFonts", array(5)));
            list.add(font("Type0", "WrongType", "Encoding", "/Identity-H", "DescendantFonts",
                    array(dict("Type", "/Foo", "Subtype", "/CIDFontType2"))));
            list.add(font("Type0", "WrongSubtype", "Encoding", "/Identity-H", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/Type1"))));
            list.add(font("Type0", "NoEncoding", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/CIDFontType0", "BaseFont", "/X"))));
            list.add(font("Type0", "UnknownCMap", "Encoding", "/No-Such-CMap", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/CIDFontType0", "BaseFont", "/X"))));
            list.add(font("CIDFontType2", "Alone"));
            list.add(font("CIDFontType0", "Alone"));
            list.add(font("Type0", "BadDW2", "Encoding", "/Identity-V", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/CIDFontType0", "BaseFont", "/X", "DW2", array(5)))));
            list.add(font("Type0", "BadW2", "Encoding", "/Identity-V", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/CIDFontType0", "BaseFont", "/X", "W2", array(1, 2, 3)))));
            list.add(font("Type0", "StringW", "Encoding", "/Identity-H", "DescendantFonts",
                    array(dict("Type", "/Font", "Subtype", "/CIDFontType0", "BaseFont", "/X", "DW", 0,
                            "W", array("x", 1, array(5, "/n", -3), 10, 12, 0, 13)))));
            list.add(font("TrueType", "Helvetica", "Encoding", "/WinAnsiEncoding"));
            list.add(font("TrueType", "Symbol"));
            return list;
        };
    }

    /** Fonts that are not embedded, for FontMapperImpl's picks among the image's fonts. */
    static Fonts substitutes() {
        return () -> {
            List<COSDictionary> list = new ArrayList<COSDictionary>();
            COSDictionary names = dict("Differences", array(32, "/space", "/fi", "/fl", "/ff", "/ffi",
                    "/ellipsis", "/uni0041", "/g36", "/Euro", "/a1", "/A.sc", "/uni20AC", "/nbspace",
                    "/Omega", "/afii10017", "/IJ", "/st", "/u1F600", "/g99999999999", "/uniD800",
                    "/.notdef", "/zero.alt", "/germandbls"));
            list.add(font("Type1", "DejaVuSans"));
            list.add(font("Type1", "DejaVuSerif-Bold", "Encoding", "/WinAnsiEncoding"));
            list.add(font("Type1", "ABCDEF+DejaVuSansMono,Bold", "Encoding", names));
            list.add(font("Type1", "Wingdings,Bold", "Encoding", names));
            list.add(font("Type1", "SomeFont-Bold", "FontDescriptor", dict("Type", "/FontDescriptor",
                    "FontName", "/SomeFont-Bold", "Flags", 66, "FontBBox", array(0, 0, 0, 0))));
            list.add(font("Type1", "ZapfDingbats", "FontDescriptor", dict("Type", "/FontDescriptor",
                    "FontName", "/ZapfDingbats", "Flags", 4, "FontBBox", array(0, 0, 0, 0))));
            list.add(font("Type1", "Arial,Bold", "Encoding", names, "FontDescriptor", dict("Type",
                    "/FontDescriptor", "FontName", "/Arial,Bold", "Flags", 32, "FontBBox", array(0, 0, 0, 0))));
            list.add(font("MMType1", "DejaVuSans-Bold", "FirstChar", 65, "LastChar", 66, "Widths", array(0, -5)));
            list.add(font("Type1", "dejavu-sans-mono", "Encoding", "/MacRomanEncoding"));
            list.add(font("TrueType", "DejaVuSans"));
            list.add(font("TrueType", "DejaVuSansMono-Oblique", "Encoding", "/WinAnsiEncoding",
                    "FontDescriptor", dict("Type", "/FontDescriptor", "Flags", 32)));
            list.add(font("TrueType", "DejaVuSerif", "Encoding", dict("BaseEncoding", "/MacRomanEncoding",
                    "Differences", array(65, "/Omega", "/uni20AC", "/g5")),
                    "FontDescriptor", dict("Type", "/FontDescriptor", "Flags", 4)));
            list.add(font("TrueType", "ZapfDingbats"));
            list.add(font("TrueType", "Foo", "FontDescriptor", dict("Type", "/FontDescriptor", "Flags", 4)));
            list.add(font("TrueType", "Foo,Italic", "Encoding", "/MacRomanEncoding",
                    "FontDescriptor", dict("Type", "/FontDescriptor", "Flags", 32)));
            COSArray w = array(3, array(600, 0, 700), 36, 40, 0);
            COSStream unicode = toUnicode("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n"
                    + "4 beginbfchar\n<0003> <0020>\n<0024> <0041>\n<0025> <20AC>\n<0026> <D83DDE00>\nendbfchar\n");
            COSDictionary zero = dict("Type", "/FontDescriptor", "FontName", "/X", "Flags", 4,
                    "FontBBox", array(0, 0, 0, 0));
            byte[] map = new byte[200];
            for (int i = 0; i < map.length; i += 2) {
                map[i + 1] = (byte) (i / 2 + 7);
            }
            list.add(type0("DejaVuSans-Identity-H", "/Identity-H",
                    cidFont("CIDFontType2", "DejaVuSans", null, w, null, "DW", 0)));
            list.add(type0("DejaVuSans-Identity-H", "/Identity-H",
                    cidFont("CIDFontType2", "DejaVuSans", null, w, zero, "DW", 0), "ToUnicode", unicode));
            list.add(type0("DejaVuSans-Identity-H", "/Identity-H",
                    cidFont("CIDFontType2", "DejaVuSans", null, w, null, "DW", 0,
                            "CIDToGIDMap", stream(map, false))));
            list.add(type0("Foo-Identity-V", "/Identity-V",
                    cidFont("CIDFontType2", "Foo", "Japan1", w, zero, "DW", 0,
                            "CIDToGIDMap", stream(map, false))));
            list.add(type0("MS-Mincho-UniJIS-UCS2-H", "/UniJIS-UCS2-H",
                    cidFont("CIDFontType2", "MS-Mincho", "Japan1", w, zero, "DW", 0)));
            list.add(type0("DejaVuSerif-Identity-H", "/Identity-H",
                    cidFont("CIDFontType0", "DejaVuSerif", null, w, zero, "DW", 0), "ToUnicode", unicode));
            list.add(type0("Foo-Identity-H", "/Identity-H",
                    cidFont("CIDFontType0", "Foo", "GB1", w, zero, "DW", 0)));
            return list;
        };
    }
}
