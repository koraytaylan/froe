import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.Method;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Calendar;
import java.util.List;
import java.util.TimeZone;

import javax.crypto.Cipher;
import javax.crypto.spec.IvParameterSpec;
import javax.crypto.spec.SecretKeySpec;

import org.apache.fontbox.cmap.CMap;
import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSBase;
import org.apache.pdfbox.cos.COSBoolean;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDDocumentInformation;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageContentStream;
import org.apache.pdfbox.pdmodel.common.PDMetadata;
import org.apache.pdfbox.pdmodel.common.PDRectangle;
import org.apache.pdfbox.pdmodel.common.PDStream;
import org.apache.pdfbox.pdmodel.encryption.AccessPermission;
import org.apache.pdfbox.pdmodel.encryption.PDEncryption;
import org.apache.pdfbox.pdmodel.encryption.StandardProtectionPolicy;
import org.apache.pdfbox.pdmodel.encryption.StandardSecurityHandler;
import org.apache.pdfbox.pdmodel.font.PDFont;
import org.apache.pdfbox.pdmodel.font.PDType0Font;
import org.apache.pdfbox.pdmodel.font.PDType1Font;
import org.apache.pdfbox.pdmodel.interactive.action.PDActionGoTo;
import org.apache.pdfbox.pdmodel.interactive.action.PDActionURI;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotation;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotationLink;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotationTextMarkup;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.destination.PDPageFitDestination;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.outline.PDDocumentOutline;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.outline.PDOutlineItem;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.outline.PDOutlineNode;
import org.apache.pdfbox.util.Matrix;

/**
 * The second half of the PDF corpus (GenPdf kinds 10–19): Type 3 fonts;
 * rotated pages and rotated, skewed and mirrored text matrices; columns and
 * overlapping text; non-embedded CID fonts over the predefined CMaps
 * (UniJIS/UniGB/UniKS/UniCNS-UCS2, 90ms-RKSJ, Identity, horizontal and
 * vertical) with and without /ToUnicode; encryption variants (RC4 40/128,
 * AESV2, AESV3, an RC4 crypt filter, EncryptMetadata false, owner-only and
 * empty passwords, a user password Tika cannot supply); marked content with
 * /ActualText, diacritics, ligatures and right-to-left text; document
 * information with custom keys, XMP, nested outlines; every AcroForm field
 * type; link and markup annotations. specials() adds a document whose
 * content inflates past Tika's SecureContentHandler limits.
 *
 * All randomness is GenPdf.RANDOM (or a SecureRandom seeded from it).
 */
final class GenPdfExtended {
    static final String[] LATIN = {"alpha", "beta", "Gamma", "delta", "word", "x", "text.", "end", "I", "a",
        "column", "rotated", "AcroForm", "über", "naïve"};

    private GenPdfExtended() {
    }

    static byte[] document(int kind) throws Exception {
        try (PDDocument document = new PDDocument()) {
            document.getDocument().setVersion(1.6f);
            switch (kind) {
                case 10: type3Pages(document); break;
                case 11: rotatedPages(document); break;
                case 12: columnPages(document); break;
                case 13: cjkPages(document); break;
                case 14:
                    columnPages(document);
                    if (GenPdf.RANDOM.nextBoolean()) GenPdf.information(document);
                    if (GenPdf.RANDOM.nextBoolean()) xmp(document);
                    if (GenPdf.RANDOM.nextBoolean()) markup(document);
                    encrypt(document);
                    break;
                case 15: scriptPages(document); break;
                case 16:
                    rotatedPages(document);
                    customInformation(document);
                    if (GenPdf.RANDOM.nextInt(4) > 0) xmp(document);
                    nestedOutline(document);
                    break;
                case 17:
                    columnPages(document);
                    fields(document);
                    markup(document);
                    break;
                default:
                    mixed(document);
            }
            return GenPdf.save(document);
        }
    }

    static void mixed(PDDocument document) throws Exception {
        int parts = 1 + GenPdf.RANDOM.nextInt(3);
        for (int i = 0; i < parts; i++) {
            switch (GenPdf.RANDOM.nextInt(5)) {
                case 0: type3Pages(document); break;
                case 1: rotatedPages(document); break;
                case 2: cjkPages(document); break;
                case 3: scriptPages(document); break;
                default: columnPages(document);
            }
        }
        if (GenPdf.RANDOM.nextBoolean()) customInformation(document);
        if (GenPdf.RANDOM.nextBoolean()) xmp(document);
        if (GenPdf.RANDOM.nextBoolean()) nestedOutline(document);
        if (GenPdf.RANDOM.nextBoolean()) fields(document);
        if (GenPdf.RANDOM.nextBoolean()) markup(document);
        if (GenPdf.RANDOM.nextInt(4) == 0) encrypt(document);
    }

    // ---------------------------------------------------------------- raw pages

    /** A content stream written operator by operator. */
    static final class Content {
        final ByteArrayOutputStream bytes = new ByteArrayOutputStream();

        Content op(String text) {
            byte[] raw = text.getBytes(StandardCharsets.ISO_8859_1);
            bytes.write(raw, 0, raw.length);
            bytes.write('\n');
            return this;
        }

        String hex(byte[] codes) {
            StringBuilder hex = new StringBuilder("<");
            for (byte b : codes) hex.append(String.format("%02X", b & 0xff));
            return hex.append('>').toString();
        }

        byte[] toBytes() {
            return bytes.toByteArray();
        }
    }

    static PDPage rawPage(PDDocument document, COSDictionary fonts, byte[] content) throws IOException {
        PDPage page = new PDPage(GenPdf.RANDOM.nextInt(6) == 0 ? PDRectangle.A4 : PDRectangle.LETTER);
        COSDictionary resources = new COSDictionary();
        resources.setItem(COSName.FONT, fonts);
        page.getCOSObject().setItem(COSName.RESOURCES, resources);
        PDStream stream = new PDStream(document, new ByteArrayInputStream(content),
            GenPdf.RANDOM.nextInt(5) == 0 ? null : COSName.FLATE_DECODE);
        page.setContents(stream);
        document.addPage(page);
        return page;
    }

    static COSStream stream(PDDocument document, byte[] data) throws IOException {
        COSStream stream = document.getDocument().createCOSStream();
        java.io.OutputStream out = stream.createOutputStream(COSName.FLATE_DECODE);
        out.write(data);
        out.close();
        return stream;
    }

    static COSArray numbers(float... values) {
        COSArray array = new COSArray();
        for (float value : values) {
            if (value == (int) value) array.add(COSInteger.get((int) value));
            else array.add(new COSFloat(value));
        }
        return array;
    }

    static COSDictionary dictionary(Object... pairs) {
        COSDictionary dictionary = new COSDictionary();
        for (int i = 0; i < pairs.length; i += 2) {
            Object value = pairs[i + 1];
            COSBase base;
            if (value instanceof String) base = COSName.getPDFName((String) value);
            else if (value instanceof Integer) base = COSInteger.get((Integer) value);
            else base = (COSBase) value;
            dictionary.setItem(COSName.getPDFName((String) pairs[i]), base);
        }
        return dictionary;
    }

    /** A /ToUnicode CMap: one bfchar per code (codes of the given width in bytes). */
    static byte[] toUnicodeCMap(int width, int[] codes, String[] unicode) {
        StringBuilder cmap = new StringBuilder("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n"
            + "/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n"
            + "/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n"
            + (width == 1 ? "<00> <FF>" : "<0000> <FFFF>") + "\nendcodespacerange\n");
        for (int start = 0; start < codes.length; start += 100) {
            int end = Math.min(codes.length, start + 100);
            cmap.append(end - start).append(" beginbfchar\n");
            for (int i = start; i < end; i++) {
                cmap.append(String.format(width == 1 ? "<%02X> <" : "<%04X> <", codes[i]));
                for (char c : unicode[i].toCharArray()) cmap.append(String.format("%04X", (int) c));
                cmap.append(">\n");
            }
            cmap.append("endbfchar\n");
        }
        cmap.append("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        return cmap.toString().getBytes(StandardCharsets.ISO_8859_1);
    }

    // ---------------------------------------------------------------- Type 3

    static void type3Pages(PDDocument document) throws Exception {
        int pages = 1 + GenPdf.RANDOM.nextInt(2);
        for (int p = 0; p < pages; p++) {
            COSDictionary fonts = new COSDictionary();
            int style = GenPdf.RANDOM.nextInt(4);
            float scale = GenPdf.pick(0.001f, 0.001f, 0.01f, 0.002f);
            fonts.setItem(COSName.getPDFName("T3"), type3Font(document, style, scale));
            fonts.setItem(COSName.getPDFName("F1"), PDType1Font.HELVETICA.getCOSObject());
            Content content = new Content();
            int runs = 1 + GenPdf.RANDOM.nextInt(6);
            float y = 700;
            for (int r = 0; r < runs; r++) {
                boolean type3 = GenPdf.RANDOM.nextInt(4) > 0;
                float size = GenPdf.pick(12f, 10f, 1f, 24f);
                content.op("BT").op((type3 ? "/T3 " : "/F1 ") + size + " Tf");
                if (GenPdf.RANDOM.nextInt(4) == 0) content.op(GenPdf.pick("2 Tc", "4 Tw", "-1 Tc", "150 Tz"));
                content.op("72 " + y + " Td");
                String words = latin(1 + GenPdf.RANDOM.nextInt(6)).replace("ü", "u").replace("ï", "i");
                if (GenPdf.RANDOM.nextInt(4) == 0) {
                    content.op("[(" + words + ") -250 (" + latin(1) + ")] TJ");
                } else {
                    content.op("(" + words + ") Tj");
                }
                content.op("ET");
                y -= GenPdf.pick(14f, 14f, 30f, 0f, 7f);
            }
            rawPage(document, fonts, content.toBytes());
        }
    }

    /** Glyphs for codes 32..126: names by style (0 standard, 1 private, 2 uniXXXX, 3 mixed). */
    static COSDictionary type3Font(PDDocument document, int style, float scale) throws IOException {
        COSDictionary font = dictionary("Type", "Font", "Subtype", "Type3");
        float unit = 1 / scale;
        font.setItem(COSName.FONT_BBOX, numbers(0, 0, unit * 0.6f, unit * 0.7f));
        font.setItem(COSName.FONT_MATRIX, numbers(scale, 0, 0, scale, 0, 0));
        COSArray differences = new COSArray();
        differences.add(COSInteger.get(32));
        COSDictionary procs = new COSDictionary();
        COSStream box = stream(document, (Math.round(unit * 0.5f) + " 0 0 0 " + Math.round(unit * 0.5f) + " "
            + Math.round(unit * 0.7f) + " d1 0 0 " + Math.round(unit * 0.4f) + " " + Math.round(unit * 0.6f)
            + " re f").getBytes(StandardCharsets.ISO_8859_1));
        COSStream blank = stream(document, (Math.round(unit * 0.25f) + " 0 d0").getBytes(StandardCharsets.ISO_8859_1));
        COSArray widths = new COSArray();
        int[] codes = new int[95];
        String[] unicode = new String[95];
        for (int code = 32; code <= 126; code++) {
            String name = glyphName(code, style);
            differences.add(COSName.getPDFName(name));
            procs.setItem(COSName.getPDFName(name), code == 32 ? blank : box);
            widths.add(COSInteger.get(Math.round(unit * (code == 32 ? 0.25f : 0.5f))));
            codes[code - 32] = code;
            unicode[code - 32] = GenPdf.RANDOM.nextInt(10) == 0 ? "é" : String.valueOf((char) code);
        }
        font.setItem(COSName.ENCODING, dictionary("Type", "Encoding", "Differences", differences));
        font.setItem(COSName.CHAR_PROCS, procs);
        font.setItem(COSName.FIRST_CHAR, COSInteger.get(32));
        font.setItem(COSName.LAST_CHAR, COSInteger.get(126));
        font.setItem(COSName.WIDTHS, widths);
        font.setItem(COSName.RESOURCES, new COSDictionary());
        if (style == 3 || GenPdf.RANDOM.nextInt(4) == 0) {
            font.setItem(COSName.TO_UNICODE, stream(document, toUnicodeCMap(1, codes, unicode)));
        }
        return font;
    }

    static String glyphName(int code, int style) {
        String standard = org.apache.pdfbox.pdmodel.font.encoding.WinAnsiEncoding.INSTANCE.getName(code);
        switch (style == 3 ? code % 3 : style) {
            case 0: return standard;
            case 1: return "g" + code;
            default: return String.format("uni%04X", code);
        }
    }

    // ---------------------------------------------------------------- rotation

    static void rotatedPages(PDDocument document) throws Exception {
        int pages = 1 + GenPdf.RANDOM.nextInt(3);
        for (int p = 0; p < pages; p++) {
            PDPage page = new PDPage(GenPdf.RANDOM.nextBoolean() ? PDRectangle.LETTER
                : new PDRectangle(GenPdf.pick(400f, 842f), GenPdf.pick(300f, 595f)));
            page.getCOSObject().setInt(COSName.ROTATE, GenPdf.pick(90, 180, 270, 0, 90, 270, -90, 360, 450, 45));
            document.addPage(page);
            try (PDPageContentStream stream = new PDPageContentStream(document, page)) {
                if (GenPdf.RANDOM.nextInt(4) == 0) {
                    stream.transform(Matrix.getRotateInstance(Math.toRadians(GenPdf.pick(90, 180, 270, 30)), 300, 300));
                }
                int runs = 1 + GenPdf.RANDOM.nextInt(6);
                for (int r = 0; r < runs; r++) {
                    PDFont font = GenPdf.pick(GenPdf.STANDARD);
                    float size = GenPdf.pick(12f, 10f, 18f, 8f);
                    stream.beginText();
                    stream.setFont(font, size);
                    float x = 50 + GenPdf.RANDOM.nextInt(400);
                    float y = 50 + GenPdf.RANDOM.nextInt(600);
                    stream.setTextMatrix(matrix(x, y));
                    stream.setLeading(size * 1.2f);
                    int lines = 1 + GenPdf.RANDOM.nextInt(3);
                    for (int l = 0; l < lines; l++) {
                        stream.showText(GenPdf.text(font, 1 + GenPdf.RANDOM.nextInt(6)));
                        if (l + 1 < lines) stream.newLine();
                    }
                    stream.endText();
                }
            }
        }
    }

    static Matrix matrix(float x, float y) {
        switch (GenPdf.RANDOM.nextInt(9)) {
            case 0: case 1: return Matrix.getRotateInstance(Math.toRadians(GenPdf.pick(90, 180, 270)), x, y);
            case 2: return Matrix.getRotateInstance(Math.toRadians(GenPdf.pick(30, 45, 135, 225, 315, 10, 1)), x, y);
            case 3: return new Matrix(1, 0, (float) Math.tan(Math.toRadians(GenPdf.pick(15, 30, -20))), 1, x, y);
            case 4: return new Matrix(1, (float) Math.tan(Math.toRadians(GenPdf.pick(10, -10, 45))), 0, 1, x, y);
            case 5: return new Matrix(-1, 0, 0, 1, x, y);
            case 6: return new Matrix(1, 0, 0, -1, x, y);
            case 7: return new Matrix(GenPdf.pick(2f, 0.5f), 0, 0, GenPdf.pick(1f, 3f), x, y);
            default: return Matrix.getTranslateInstance(x, y);
        }
    }

    // ---------------------------------------------------------------- columns and overlaps

    static void columnPages(PDDocument document) throws Exception {
        int pages = 1 + GenPdf.RANDOM.nextInt(2);
        for (int p = 0; p < pages; p++) {
            PDPage page = new PDPage(PDRectangle.LETTER);
            document.addPage(page);
            PDFont font = GenPdf.pick(GenPdf.STANDARD);
            float size = GenPdf.pick(10f, 11f, 12f, 9f);
            int columns = 2 + GenPdf.RANDOM.nextInt(2);
            int rows = 2 + GenPdf.RANDOM.nextInt(8);
            float gap = GenPdf.pick(8f, 20f, 40f, 2f);
            float width = (468 - gap * (columns - 1)) / columns;
            String[][] cells = new String[columns][rows];
            for (int c = 0; c < columns; c++) {
                for (int r = 0; r < rows; r++) cells[c][r] = GenPdf.text(font, 1 + GenPdf.RANDOM.nextInt(4));
            }
            boolean byRow = GenPdf.RANDOM.nextBoolean();
            try (PDPageContentStream stream = new PDPageContentStream(document, page)) {
                for (int a = 0; a < (byRow ? rows : columns); a++) {
                    for (int b = 0; b < (byRow ? columns : rows); b++) {
                        int c = byRow ? b : a;
                        int r = byRow ? a : b;
                        float x = 72 + c * (width + gap);
                        float y = 700 - r * size * GenPdf.pick(1.2f, 1.2f, 1.5f, 2.5f);
                        show(stream, font, size, x, y, cells[c][r]);
                        int overlap = GenPdf.RANDOM.nextInt(10);
                        if (overlap == 0) {
                            show(stream, font, size, x, y, cells[c][r]);
                        } else if (overlap == 1) {
                            show(stream, font, size, x + GenPdf.pick(0.5f, 1f, 3f), y + GenPdf.pick(0f, 0.5f), cells[c][r]);
                        } else if (overlap == 2) {
                            show(stream, font, size, x + 5, y, GenPdf.text(font, 2));
                        }
                    }
                }
            }
        }
    }

    static void show(PDPageContentStream stream, PDFont font, float size, float x, float y, String text)
            throws IOException {
        stream.beginText();
        stream.setFont(font, size);
        stream.newLineAtOffset(x, y);
        stream.showText(text);
        stream.endText();
    }

    // ---------------------------------------------------------------- CJK

    static final String[][] CJK = {
        // cmap, ordering, base font, sample text
        {"UniJIS-UCS2-H", "Japan1", "HeiseiMin-W3", "日本語のテキスト。カタカナ、ひらがな ABC 123"},
        {"UniJIS-UCS2-V", "Japan1", "HeiseiKakuGo-W5", "縦書きの日本語"},
        {"UniGB-UCS2-H", "GB1", "STSong-Light", "中文文本，简体字 abc"},
        {"UniGB-UCS2-V", "GB1", "STSong-Light", "竖排中文"},
        {"UniKS-UCS2-H", "Korea1", "HYSMyeongJo-Medium", "한국어 텍스트입니다 xyz"},
        {"UniCNS-UCS2-H", "CNS1", "MSung-Light", "繁體中文測試，臺灣"},
        {"90ms-RKSJ-H", "Japan1", "HeiseiMin-W3", "シフトJISの文字列 ｶﾀｶﾅ 漢字 9"},
        {"90ms-RKSJ-V", "Japan1", "HeiseiMin-W3", "縦のシフトJIS"},
        {"Identity-H", "Japan1", "KozMinPro-Regular", "アイデンティティ 東京"},
        {"Identity-V", "Japan1", "KozMinPro-Regular", "縦アイデンティティ"},
        {"Identity-H", "GB1", "AdobeSongStd-Light", "身份编码 北京"},
        {"Identity-H", "Korea1", "AdobeMyungjoStd-Medium", "서울 아이덴티티"},
    };

    static void cjkPages(PDDocument document) throws Exception {
        int pages = 1 + GenPdf.RANDOM.nextInt(2);
        for (int p = 0; p < pages; p++) {
            COSDictionary fonts = new COSDictionary();
            Content content = new Content();
            int runs = 1 + GenPdf.RANDOM.nextInt(4);
            float y = 700;
            for (int r = 0; r < runs; r++) {
                String[] spec = GenPdf.pick(CJK);
                String name = "C" + r;
                boolean toUnicode = GenPdf.RANDOM.nextInt(3) == 0;
                String text = spec[3];
                if (GenPdf.RANDOM.nextBoolean()) text = text.substring(0, 1 + GenPdf.RANDOM.nextInt(text.length()));
                byte[] codes = encodeCjk(spec[0], spec[1], text);
                if (GenPdf.RANDOM.nextInt(10) == 0) {
                    codes = Arrays.copyOf(codes, codes.length + 1);
                    codes[codes.length - 1] = (byte) (int) GenPdf.pick(0x41, 0x81, 0xe0, 0xff);
                }
                if (GenPdf.RANDOM.nextInt(10) == 0 && codes.length > 1) {
                    codes[GenPdf.RANDOM.nextInt(codes.length)] = (byte) (int) GenPdf.pick(0xe0, 0x00, 0xf8);
                }
                fonts.setItem(COSName.getPDFName(name), cjkFont(document, spec, toUnicode ? text : null));
                float size = GenPdf.pick(12f, 10f, 16f);
                content.op("BT").op("/" + name + " " + size + " Tf");
                if (spec[0].endsWith("-V")) content.op((100 + 40 * r) + " 700 Td");
                else content.op("72 " + y + " Td");
                if (GenPdf.RANDOM.nextInt(4) == 0) {
                    int cut = codes.length / 2 & ~1;
                    content.op("[" + content.hex(Arrays.copyOf(codes, cut)) + " -500 "
                        + content.hex(Arrays.copyOfRange(codes, cut, codes.length)) + "] TJ");
                } else {
                    content.op(content.hex(codes) + " Tj");
                }
                content.op("ET");
                y -= size * 2;
            }
            rawPage(document, fonts, content.toBytes());
        }
    }

    static byte[] encodeCjk(String cmap, String ordering, String text) throws IOException {
        if (cmap.startsWith("90ms-RKSJ")) {
            return text.getBytes(Charset.forName("windows-31j"));
        }
        if (cmap.startsWith("Identity")) {
            CMap ucs = new org.apache.fontbox.cmap.CMapParser().parsePredefined(ucs2(ordering));
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            for (char c : text.toCharArray()) {
                int cid = ucs.toCID(c);
                out.write(cid >> 8);
                out.write(cid);
            }
            return out.toByteArray();
        }
        return text.getBytes(StandardCharsets.UTF_16BE);
    }

    static String ucs2(String ordering) {
        switch (ordering) {
            case "Japan1": return "UniJIS-UCS2-H";
            case "GB1": return "UniGB-UCS2-H";
            case "Korea1": return "UniKS-UCS2-H";
            default: return "UniCNS-UCS2-H";
        }
    }

    /** A Type 0 font over a non-embedded CIDFontType0/2 with explicit widths and bounding box. */
    static COSDictionary cjkFont(PDDocument document, String[] spec, String toUnicodeText) throws IOException {
        COSDictionary descriptor = dictionary("Type", "FontDescriptor", "FontName", spec[2], "Flags", 4,
            "ItalicAngle", 0, "Ascent", 880, "Descent", -120, "CapHeight", 700, "StemV", 80);
        descriptor.setItem(COSName.FONT_BBOX, numbers(0, -140, 1000, 880));
        COSDictionary system = new COSDictionary();
        system.setString(COSName.REGISTRY, "Adobe");
        system.setString(COSName.ORDERING, spec[1]);
        system.setInt(COSName.SUPPLEMENT, GenPdf.pick(2, 0, 4));
        COSDictionary cid = dictionary("Type", "Font", "Subtype",
            GenPdf.RANDOM.nextInt(3) == 0 ? "CIDFontType2" : "CIDFontType0", "BaseFont", spec[2]);
        cid.setItem(COSName.CIDSYSTEMINFO, system);
        cid.setItem(COSName.FONT_DESC, descriptor);
        if (GenPdf.RANDOM.nextBoolean()) cid.setInt(COSName.DW, GenPdf.pick(1000, 500));
        if (GenPdf.RANDOM.nextBoolean()) {
            COSArray w = new COSArray();
            w.add(COSInteger.get(1));
            w.add(numbers(250, 333, 420, 500, 500, 833));
            w.add(COSInteger.get(231));
            w.add(COSInteger.get(632));
            w.add(COSInteger.get(500));
            cid.setItem(COSName.W, w);
        }
        if (spec[0].endsWith("-V") && GenPdf.RANDOM.nextBoolean()) {
            cid.setItem(COSName.getPDFName("DW2"), numbers(880, -1000));
        }
        COSDictionary font = dictionary("Type", "Font", "Subtype", "Type0",
            "BaseFont", spec[2] + (spec[0].startsWith("Identity") ? "" : "-" + spec[0]), "Encoding", spec[0]);
        COSArray descendants = new COSArray();
        descendants.add(cid);
        font.setItem(COSName.DESCENDANT_FONTS, descendants);
        if (toUnicodeText != null) {
            byte[] codes = encodeCjk(spec[0].startsWith("90ms") ? "UniJIS-UCS2-H" : spec[0], spec[1], toUnicodeText);
            List<Integer> seen = new ArrayList<>();
            List<String> unicode = new ArrayList<>();
            for (int i = 0; i + 1 < codes.length; i += 2) {
                int code = (codes[i] & 0xff) << 8 | codes[i + 1] & 0xff;
                if (!seen.contains(code)) {
                    seen.add(code);
                    char c = toUnicodeText.charAt(i / 2);
                    unicode.add(GenPdf.RANDOM.nextInt(8) == 0 ? "〓" : String.valueOf(c));
                }
            }
            if (!spec[0].startsWith("90ms")) {
                font.setItem(COSName.TO_UNICODE, stream(document, toUnicodeCMap(2,
                    seen.stream().mapToInt(Integer::intValue).toArray(), unicode.toArray(new String[0]))));
            }
        }
        return font;
    }

    // ---------------------------------------------------------------- scripts

    static final String[] SCRIPT = {"été", "ño", "Å", "ﬁne", "ﬂow", "ﬀ",
        "ﬃx", "ﬄ", "שלום עולם", "مرحبا",
        "ﻣﺮﺣﺒﺎ", "abc אבג 123", "العربية 2024",
        "ö", "plain", "‫embedded‬", "é", "Ǆ", "ŉ", "İstanbul"};

    static void scriptPages(PDDocument document) throws Exception {
        PDPage page = new PDPage(PDRectangle.LETTER);
        document.addPage(page);
        PDType0Font dejavu = PDType0Font.load(document, new File(GenPdf.fontDirectory, "DejaVuSans.ttf"));
        PDFont helvetica = PDType1Font.HELVETICA;
        COSDictionary ligatures = dictionary("Type", "Font", "Subtype", "Type1", "BaseFont", "Helvetica");
        COSArray differences = new COSArray();
        differences.add(COSInteger.get(1));
        differences.add(COSName.getPDFName("fi"));
        differences.add(COSName.getPDFName("fl"));
        differences.add(COSName.getPDFName("ff"));
        differences.add(COSName.getPDFName("ffi"));
        differences.add(COSName.getPDFName("acute"));
        differences.add(COSName.getPDFName("dieresis"));
        differences.add(COSName.getPDFName("circumflex"));
        ligatures.setItem(COSName.ENCODING, dictionary("Type", "Encoding", "BaseEncoding", "WinAnsiEncoding",
            "Differences", differences));
        try (PDPageContentStream stream = new PDPageContentStream(document, page)) {
            page.getResources().put(COSName.getPDFName("Lig"),
                org.apache.pdfbox.pdmodel.font.PDFontFactory.createFont(ligatures));
            int runs = 2 + GenPdf.RANDOM.nextInt(6);
            float y = 720;
            for (int r = 0; r < runs; r++) {
                y -= GenPdf.pick(14f, 20f, 0f);
                int kind = GenPdf.RANDOM.nextInt(6);
                boolean actual = GenPdf.RANDOM.nextInt(4) == 0;
                if (actual) {
                    stream.appendRawCommands("/Span <</ActualText " + GenPdf.pick("(replacement)", "<FEFF00660069>",
                        "()", "<FEFF05E905DC>", "(\\(x\\))") + ">> BDC\n");
                } else if (GenPdf.RANDOM.nextInt(6) == 0) {
                    stream.appendRawCommands("/P <</MCID " + r + ">> BDC\n");
                    actual = true;
                }
                stream.beginText();
                if (kind == 0) {
                    stream.setFont(helvetica, 12);
                    stream.newLineAtOffset(72, y);
                    stream.showTextWithPositioning(new Object[] {GenPdf.pick("e", "o", "u", "A"),
                        GenPdf.pick(400f, 556f, 300f, 0f), GenPdf.pick("´", "¨", "ˆ", "˜", "`")});
                } else if (kind == 1) {
                    stream.appendRawCommands("/Lig 12 Tf 72 " + y + " Td (\\001n\\002 o\\003 \\004x) Tj e"
                        + " [(e) 400 (\\005) ( u) 400 (\\006) ( o) 450 (\\007)] TJ\n");
                } else {
                    stream.setFont(dejavu, GenPdf.pick(12f, 10f, 14f));
                    stream.newLineAtOffset(72 + GenPdf.RANDOM.nextInt(200), y);
                    StringBuilder text = new StringBuilder();
                    for (int w = 0; w < 1 + GenPdf.RANDOM.nextInt(4); w++) {
                        text.append(GenPdf.pick(SCRIPT)).append(' ');
                    }
                    stream.showText(usable(dejavu, text.toString()));
                }
                stream.endText();
                if (actual) stream.appendRawCommands("EMC\n");
            }
        }
    }

    static String usable(PDFont font, String text) {
        StringBuilder out = new StringBuilder();
        text.codePoints().forEach(c -> {
            String s = new String(Character.toChars(c));
            try {
                font.encode(s);
                out.append(s);
            } catch (Exception e) {
                // no glyph
            }
        });
        return out.toString();
    }

    // ---------------------------------------------------------------- metadata

    static void customInformation(PDDocument document) {
        PDDocumentInformation information = document.getDocumentInformation();
        if (GenPdf.RANDOM.nextBoolean()) information.setTitle(GenPdf.pick("Custom keys", "Título", "日本語"));
        if (GenPdf.RANDOM.nextBoolean()) information.setAuthor(GenPdf.pick("A. Author", "", "Ünïcødé"));
        COSDictionary info = information.getCOSObject();
        int keys = 1 + GenPdf.RANDOM.nextInt(5);
        for (int i = 0; i < keys; i++) {
            String key = GenPdf.pick("Company", "SourceModified", "My Key", "dc:title", "Custom" + i, "AppVersion",
                "Title2", "x");
            switch (GenPdf.RANDOM.nextInt(6)) {
                case 0: info.setItem(COSName.getPDFName(key), COSInteger.get(GenPdf.RANDOM.nextInt(100))); break;
                case 1: info.setItem(COSName.getPDFName(key), COSName.getPDFName("NameValue")); break;
                case 2: info.setItem(COSName.getPDFName(key), COSBoolean.TRUE); break;
                case 3: info.setString(key, "D:20240102030405+01'00'"); break;
                case 4: info.setString(key, GenPdf.pick("Ελληνικά", "value " + i, "")); break;
                default: info.setString(key, "v" + GenPdf.RANDOM.nextInt(9));
            }
        }
        if (GenPdf.RANDOM.nextBoolean()) {
            Calendar date = Calendar.getInstance(TimeZone.getTimeZone("UTC"));
            date.setTimeInMillis(1_500_000_000_000L + GenPdf.RANDOM.nextInt(1_000_000) * 1000L);
            information.setCreationDate(date);
        }
        if (GenPdf.RANDOM.nextInt(4) == 0) information.setKeywords("k1; k2, k3");
    }

    static void xmp(PDDocument document) throws IOException {
        String title = GenPdf.pick("XMP title", "Ünïcødé XMP", "");
        StringBuilder xmp = new StringBuilder("<?xpacket begin=\"﻿\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n"
            + "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n"
            + "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\""
            + " xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\""
            + " xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\n");
        if (GenPdf.RANDOM.nextBoolean()) {
            xmp.append("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">").append(title)
                .append("</rdf:li></rdf:Alt></dc:title>\n");
        }
        if (GenPdf.RANDOM.nextBoolean()) {
            xmp.append("<dc:creator><rdf:Seq><rdf:li>First Creator</rdf:li><rdf:li>Second</rdf:li></rdf:Seq></dc:creator>\n");
        }
        if (GenPdf.RANDOM.nextBoolean()) {
            xmp.append("<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Described</rdf:li>"
                + "<rdf:li xml:lang=\"de\">Beschrieben</rdf:li></rdf:Alt></dc:description>\n");
        }
        if (GenPdf.RANDOM.nextBoolean()) {
            xmp.append("<dc:subject><rdf:Bag><rdf:li>one</rdf:li><rdf:li>two</rdf:li></rdf:Bag></dc:subject>\n");
        }
        if (GenPdf.RANDOM.nextBoolean()) xmp.append("<xmp:CreateDate>2020-01-02T03:04:05Z</xmp:CreateDate>\n");
        if (GenPdf.RANDOM.nextBoolean()) xmp.append("<xmp:CreatorTool>GenPdf</xmp:CreatorTool>\n");
        if (GenPdf.RANDOM.nextBoolean()) xmp.append("<pdf:Producer>XMP Producer</pdf:Producer>\n");
        if (GenPdf.RANDOM.nextBoolean()) xmp.append("<pdf:Keywords>xmp, keywords</pdf:Keywords>\n");
        if (GenPdf.RANDOM.nextBoolean()) xmp.append("<xmpMM:DocumentID>uuid:1234</xmpMM:DocumentID>\n");
        if (GenPdf.RANDOM.nextInt(4) == 0) xmp.append("<pdfaid:part>1</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\n");
        xmp.append("</rdf:Description></rdf:RDF></x:xmpmeta>\n");
        if (GenPdf.RANDOM.nextInt(10) == 0) xmp.setLength(xmp.length() / 2);
        xmp.append("<?xpacket end=\"w\"?>");
        PDMetadata metadata = new PDMetadata(document);
        metadata.importXMPMetadata(xmp.toString().getBytes(StandardCharsets.UTF_8));
        document.getDocumentCatalog().setMetadata(metadata);
    }

    static void nestedOutline(PDDocument document) {
        PDDocumentOutline outline = new PDDocumentOutline();
        document.getDocumentCatalog().setDocumentOutline(outline);
        addItems(document, outline, 0);
        if (GenPdf.RANDOM.nextBoolean()) outline.openNode();
    }

    static void addItems(PDDocument document, PDOutlineNode parent, int depth) {
        int items = 1 + GenPdf.RANDOM.nextInt(depth == 0 ? 4 : 3);
        for (int i = 0; i < items; i++) {
            PDOutlineItem item = new PDOutlineItem();
            item.setTitle(GenPdf.pick("Chapter " + depth + "." + i, "", "Ünïcødé " + i, "日本 " + i, "  spaced  "));
            if (GenPdf.RANDOM.nextBoolean() && document.getNumberOfPages() > 0) {
                PDPageFitDestination destination = new PDPageFitDestination();
                destination.setPage(document.getPage(GenPdf.RANDOM.nextInt(document.getNumberOfPages())));
                if (GenPdf.RANDOM.nextBoolean()) {
                    item.setDestination(destination);
                } else {
                    PDActionGoTo action = new PDActionGoTo();
                    action.setDestination(destination);
                    item.setAction(action);
                }
            }
            parent.addLast(item);
            if (depth < 3 && GenPdf.RANDOM.nextInt(3) > 0) addItems(document, item, depth + 1);
            if (GenPdf.RANDOM.nextBoolean()) item.openNode();
        }
    }

    // ---------------------------------------------------------------- forms and annotations

    static void fields(PDDocument document) throws IOException {
        if (document.getNumberOfPages() == 0) document.addPage(new PDPage());
        PDPage page = document.getPage(0);
        COSDictionary form = new COSDictionary();
        COSArray fields = new COSArray();
        form.setItem(COSName.FIELDS, fields);
        form.setString(COSName.DA, "/Helv 0 Tf 0 g");
        COSDictionary helv = new COSDictionary();
        helv.setItem(COSName.getPDFName("Helv"), PDType1Font.HELVETICA.getCOSObject());
        form.setItem(COSName.DR, dictionary("Font", helv));
        if (GenPdf.RANDOM.nextInt(5) == 0) form.setBoolean(COSName.NEED_APPEARANCES, true);
        document.getDocumentCatalog().getCOSObject().setItem(COSName.ACRO_FORM, form);
        int count = 2 + GenPdf.RANDOM.nextInt(6);
        COSDictionary parent = null;
        for (int i = 0; i < count; i++) {
            COSDictionary field = field(i);
            field.setItem(COSName.RECT, numbers(50, 50 + 30 * i, 250, 70 + 30 * i));
            field.setItem(COSName.TYPE, COSName.ANNOT);
            field.setItem(COSName.SUBTYPE, COSName.WIDGET);
            field.setItem(COSName.P, page.getCOSObject());
            COSArray annotations = (COSArray) page.getCOSObject().getDictionaryObject(COSName.ANNOTS);
            if (annotations == null) {
                annotations = new COSArray();
                page.getCOSObject().setItem(COSName.ANNOTS, annotations);
            }
            annotations.add(field);
            if (parent == null && GenPdf.RANDOM.nextInt(3) == 0) {
                parent = new COSDictionary();
                parent.setString(COSName.T, "group");
                if (GenPdf.RANDOM.nextBoolean()) parent.setString(COSName.TU, "Group alternate");
                parent.setItem(COSName.KIDS, new COSArray());
                fields.add(parent);
            }
            if (parent != null && GenPdf.RANDOM.nextBoolean()) {
                field.setItem(COSName.PARENT, parent);
                ((COSArray) parent.getDictionaryObject(COSName.KIDS)).add(field);
            } else {
                fields.add(field);
            }
        }
    }

    static COSDictionary field(int i) {
        COSDictionary field = new COSDictionary();
        field.setString(COSName.T, GenPdf.pick("field" + i, "Name " + i, "Ünï" + i, ""));
        if (GenPdf.RANDOM.nextInt(3) == 0) field.setString(COSName.TU, "Alternate " + i);
        if (GenPdf.RANDOM.nextInt(6) == 0) field.setString(COSName.TM, "mapping" + i);
        switch (GenPdf.RANDOM.nextInt(8)) {
            case 0: // text, multiline, value or default value only
                field.setItem(COSName.FT, COSName.TX);
                if (GenPdf.RANDOM.nextBoolean()) field.setInt(COSName.FF, 1 << 12);
                if (GenPdf.RANDOM.nextBoolean()) field.setString(COSName.V, GenPdf.pick("line one\rline two", "value", ""));
                if (GenPdf.RANDOM.nextBoolean()) field.setString(COSName.DV, "default");
                break;
            case 1: // checkbox
                field.setItem(COSName.FT, COSName.BTN);
                field.setItem(COSName.V, COSName.getPDFName(GenPdf.pick("Yes", "Off", "On")));
                field.setItem(COSName.AS, field.getDictionaryObject(COSName.V));
                break;
            case 2: // radio
                field.setItem(COSName.FT, COSName.BTN);
                field.setInt(COSName.FF, 1 << 15);
                field.setItem(COSName.V, COSName.getPDFName(GenPdf.pick("Choice1", "Off")));
                COSArray options = new COSArray();
                options.add(new COSString("Choice one"));
                options.add(new COSString("Choice two"));
                if (GenPdf.RANDOM.nextBoolean()) field.setItem(COSName.OPT, options);
                break;
            case 3: // push button
                field.setItem(COSName.FT, COSName.BTN);
                field.setInt(COSName.FF, 1 << 16);
                break;
            case 4: // combo box
            case 5: // list box, maybe multi-select with an array value
                field.setItem(COSName.FT, COSName.CH);
                boolean combo = GenPdf.RANDOM.nextBoolean();
                field.setInt(COSName.FF, (combo ? 1 << 17 : 0) | (GenPdf.RANDOM.nextBoolean() ? 1 << 21 : 0));
                COSArray choices = new COSArray();
                for (String choice : new String[] {"Red", "Green", "Blue"}) {
                    if (GenPdf.RANDOM.nextBoolean()) {
                        COSArray pair = new COSArray();
                        pair.add(new COSString(choice.toLowerCase()));
                        pair.add(new COSString(choice));
                        choices.add(pair);
                    } else {
                        choices.add(new COSString(choice));
                    }
                }
                field.setItem(COSName.OPT, choices);
                if (GenPdf.RANDOM.nextBoolean()) {
                    COSArray values = new COSArray();
                    values.add(new COSString("Red"));
                    values.add(new COSString("blue"));
                    field.setItem(COSName.V, values);
                } else if (GenPdf.RANDOM.nextBoolean()) {
                    field.setString(COSName.V, GenPdf.pick("Green", "custom entry"));
                }
                break;
            case 6: // signature, unsigned
                field.setItem(COSName.FT, COSName.SIG);
                break;
            default: // no field type
                field.setString(COSName.V, "typeless");
        }
        return field;
    }

    static void markup(PDDocument document) throws IOException {
        if (document.getNumberOfPages() == 0) document.addPage(new PDPage());
        PDPage page = document.getPage(GenPdf.RANDOM.nextInt(document.getNumberOfPages()));
        int count = 1 + GenPdf.RANDOM.nextInt(5);
        for (int i = 0; i < count; i++) {
            PDAnnotation annotation;
            switch (GenPdf.RANDOM.nextInt(8)) {
                case 0: case 1: {
                    PDAnnotationTextMarkup markup = new PDAnnotationTextMarkup(GenPdf.pick(
                        PDAnnotationTextMarkup.SUB_TYPE_HIGHLIGHT, PDAnnotationTextMarkup.SUB_TYPE_UNDERLINE,
                        PDAnnotationTextMarkup.SUB_TYPE_STRIKEOUT, PDAnnotationTextMarkup.SUB_TYPE_SQUIGGLY));
                    markup.setQuadPoints(new float[] {100, 120, 200, 120, 100, 100, 200, 100});
                    if (GenPdf.RANDOM.nextBoolean()) markup.setTitlePopup("Reviewer " + i);
                    if (GenPdf.RANDOM.nextBoolean()) markup.setSubject("Markup subject");
                    annotation = markup;
                    break;
                }
                case 2: {
                    PDAnnotationLink link = new PDAnnotationLink();
                    PDActionURI uri = new PDActionURI();
                    uri.setURI(GenPdf.pick("https://example.org/path?q=1", "", "file:///tmp/x", "ünï"));
                    link.setAction(uri);
                    annotation = link;
                    break;
                }
                case 3: {
                    PDAnnotationLink link = new PDAnnotationLink();
                    PDPageFitDestination destination = new PDPageFitDestination();
                    destination.setPage(page);
                    link.setDestination(destination);
                    annotation = link;
                    break;
                }
                default: {
                    COSDictionary raw = dictionary("Type", "Annot", "Subtype",
                        GenPdf.pick("FreeText", "Square", "Circle", "Stamp", "Line", "Ink", "Popup", "FileAttachment",
                            "Caret", "Polygon", "Sound", "Redact"));
                    if (GenPdf.RANDOM.nextBoolean()) raw.setString(COSName.T, "Author " + i);
                    if (GenPdf.RANDOM.nextBoolean()) raw.setString(COSName.getPDFName("Subj"), "Subject " + i);
                    if (GenPdf.RANDOM.nextBoolean()) raw.setString(COSName.getPDFName("RC"), "<body><p>rich</p></body>");
                    annotation = PDAnnotation.createAnnotation(raw);
                }
            }
            annotation.setRectangle(new PDRectangle(60 + 20 * i, 300, 100, 20));
            if (GenPdf.RANDOM.nextInt(3) > 0) {
                annotation.setContents(GenPdf.pick("Comment " + i, "Ünïcødé note", "", "multi\nline"));
            }
            page.getAnnotations().add(annotation);
        }
    }

    // ---------------------------------------------------------------- encryption

    static void encrypt(PDDocument document) throws IOException {
        int variant = GenPdf.RANDOM.nextInt(12);
        AccessPermission permission = new AccessPermission();
        if (GenPdf.RANDOM.nextInt(4) == 0) permission.setCanExtractContent(false);
        if (GenPdf.RANDOM.nextInt(6) == 0) permission.setCanExtractForAccessibility(false);
        String owner = variant == 9 ? "" : "owner";
        String user = variant == 10 || variant == 11 ? "user" : "";
        StandardProtectionPolicy policy = new StandardProtectionPolicy(owner, user, permission);
        int[] lengths = {40, 128, 128, 256, 128, 128, 256, 128, 128, 128, 40, 256};
        policy.setEncryptionKeyLength(lengths[variant]);
        policy.setPreferAES(variant == 2 || variant == 4 || variant == 5 || variant == 8 || variant == 9);
        protect(document, policy, variant == 5 || variant == 6 || variant == 7 || variant == 8, variant == 4 || variant == 8);
    }

    /** document.protect with a handler whose randomness is seeded and which can vary the dictionary. */
    static void protect(PDDocument document, StandardProtectionPolicy policy, boolean metadataClear,
            boolean rc4Filter) throws IOException {
        document.protect(policy);
        Variant handler = new Variant(policy, metadataClear, rc4Filter);
        document.getEncryption().setSecurityHandler(handler);
    }

    static SecureRandom seeded() {
        try {
            SecureRandom random = SecureRandom.getInstance("SHA1PRNG");
            random.setSeed(GenPdf.RANDOM.nextLong());
            return random;
        } catch (Exception e) {
            throw new IllegalStateException(e);
        }
    }

    /**
     * A StandardSecurityHandler (final, so wrapped) with seeded randomness, an
     * optional RC4 crypt filter and EncryptMetadata false.
     */
    static final class Variant extends org.apache.pdfbox.pdmodel.encryption.SecurityHandler {
        final StandardSecurityHandler standard;
        final StandardProtectionPolicy policy;
        final boolean metadataClear;
        final boolean rc4Filter;
        final SecureRandom random = seeded();

        Variant(StandardProtectionPolicy policy, boolean metadataClear, boolean rc4Filter) {
            this.standard = new StandardSecurityHandler(policy);
            this.policy = policy;
            this.metadataClear = metadataClear;
            this.rc4Filter = rc4Filter;
            setProtectionPolicy(policy);
            setCustomSecureRandom(random);
        }

        @Override
        public void prepareForDecryption(PDEncryption encryption, COSArray ids,
                org.apache.pdfbox.pdmodel.encryption.DecryptionMaterial material) {
            throw new UnsupportedOperationException();
        }

        @Override
        public void prepareDocumentForEncryption(PDDocument document) throws IOException {
            standard.prepareDocumentForEncryption(document);
            setKeyLength(standard.getKeyLength());
            setAES(standard.isAES());
            setEncryptionKey(standard.getEncryptionKey());
            PDEncryption encryption = document.getEncryption();
            int revision = encryption.getRevision();
            if (rc4Filter && revision == 4) {
                encryption.getStdCryptFilterDictionary().setCryptFilterMethod(COSName.getPDFName("V2"));
                setAES(false);
            }
            if (metadataClear) {
                encryption.getCOSObject().setBoolean(COSName.ENCRYPT_META_DATA, false);
            }
            try {
                if (revision == 6) {
                    revision6(encryption);
                } else if (revision == 4 && metadataClear) {
                    byte[] user = policy.getUserPassword().getBytes(StandardCharsets.ISO_8859_1);
                    byte[] o = encryption.getOwnerKey();
                    int permissions = encryption.getPermissions();
                    byte[] id = document.getDocument().getDocumentID().getString(0).getBytes();
                    int length = getKeyLength() / 8;
                    encryption.setUserKey(standard.computeUserPassword(user, o, permissions, id, 4, length, false));
                    setEncryptionKey(standard.computeEncryptedKey(user, o, null, null, null, permissions, id, 4, length,
                        false, false));
                }
            } catch (ReflectiveOperationException | java.security.GeneralSecurityException e) {
                throw new IOException(e);
            }
        }

        /** prepareEncryptionDictRev6 again, with the seeded random and the EncryptMetadata flag in /Perms. */
        void revision6(PDEncryption encryption) throws ReflectiveOperationException,
                java.security.GeneralSecurityException, IOException {
            Method hash = StandardSecurityHandler.class.getDeclaredMethod("computeHash2B", byte[].class,
                byte[].class, byte[].class);
            hash.setAccessible(true);
            Cipher cipher = Cipher.getInstance("AES/CBC/NoPadding");
            byte[] key = new byte[32];
            random.nextBytes(key);
            setEncryptionKey(key);
            String ownerPassword = policy.getOwnerPassword().isEmpty() ? policy.getUserPassword() : policy.getOwnerPassword();
            byte[] userPassword = policy.getUserPassword().getBytes(StandardCharsets.UTF_8);
            byte[] ownerBytes = ownerPassword.getBytes(StandardCharsets.UTF_8);
            byte[] userValidation = new byte[8];
            byte[] userKeySalt = new byte[8];
            random.nextBytes(userValidation);
            random.nextBytes(userKeySalt);
            byte[] hashU = (byte[]) hash.invoke(null, concat(userPassword, userValidation), userPassword, null);
            byte[] u = concat(concat(hashU, userValidation), userKeySalt);
            byte[] hashUE = (byte[]) hash.invoke(null, concat(userPassword, userKeySalt), userPassword, null);
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(hashUE, "AES"), new IvParameterSpec(new byte[16]));
            byte[] ue = cipher.doFinal(key);
            byte[] ownerValidation = new byte[8];
            byte[] ownerKeySalt = new byte[8];
            random.nextBytes(ownerValidation);
            random.nextBytes(ownerKeySalt);
            byte[] hashO = (byte[]) hash.invoke(null, concat(concat(ownerBytes, ownerValidation), u), ownerBytes, u);
            byte[] o = concat(concat(hashO, ownerValidation), ownerKeySalt);
            byte[] hashOE = (byte[]) hash.invoke(null, concat(concat(ownerBytes, ownerKeySalt), u), ownerBytes, u);
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(hashOE, "AES"), new IvParameterSpec(new byte[16]));
            byte[] oe = cipher.doFinal(key);
            encryption.setUserKey(u);
            encryption.setUserEncryptionKey(ue);
            encryption.setOwnerKey(o);
            encryption.setOwnerEncryptionKey(oe);
            int permissions = encryption.getPermissions();
            byte[] perms = new byte[16];
            perms[0] = (byte) permissions;
            perms[1] = (byte) (permissions >>> 8);
            perms[2] = (byte) (permissions >>> 16);
            perms[3] = (byte) (permissions >>> 24);
            perms[4] = perms[5] = perms[6] = perms[7] = (byte) 0xff;
            perms[8] = (byte) (metadataClear ? 'F' : 'T');
            perms[9] = 'a';
            perms[10] = 'd';
            perms[11] = 'b';
            for (int i = 12; i < 16; i++) perms[i] = (byte) random.nextInt();
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(key, "AES"), new IvParameterSpec(new byte[16]));
            encryption.setPerms(cipher.doFinal(perms));
        }

        @Override
        public void encryptStream(COSStream stream, long objectNumber, int generation) throws IOException {
            if (metadataClear && COSName.METADATA.equals(stream.getCOSName(COSName.TYPE))) {
                return;
            }
            super.encryptStream(stream, objectNumber, generation);
        }
    }

    static byte[] concat(byte[] a, byte[] b) {
        byte[] out = Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, out, a.length, b.length);
        return out;
    }

    // ---------------------------------------------------------------- specials

    /**
     * 0: 36 pages sharing one small Flate content stream of 1000 lines of 31
     * letters: over 1,000,000 characters from about 2 KB, so Tika's
     * SecureContentHandler throws. 1: the same stream on a single page.
     */
    static byte[][] specials() throws Exception {
        return new byte[][] {inflating(36), inflating(1)};
    }

    static byte[] inflating(int pages) throws Exception {
        try (PDDocument document = new PDDocument()) {
            StringBuilder text = new StringBuilder("BT /F1 10 Tf 12 TL 20 12900 Td\n");
            for (int line = 0; line < 1000; line++) {
                text.append("(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa) '\n");
            }
            text.append("ET\n");
            COSStream content = stream(document, text.toString().getBytes(StandardCharsets.ISO_8859_1));
            COSDictionary fonts = new COSDictionary();
            fonts.setItem(COSName.getPDFName("F1"), PDType1Font.HELVETICA.getCOSObject());
            COSDictionary resources = dictionary("Font", fonts);
            for (int p = 0; p < pages; p++) {
                PDPage page = new PDPage(new PDRectangle(300, 13000));
                page.getCOSObject().setItem(COSName.RESOURCES, resources);
                page.getCOSObject().setItem(COSName.CONTENTS, content);
                document.addPage(page);
            }
            return GenPdf.save(document);
        }
    }

    static String latin(int words) {
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < words; i++) text.append(i == 0 ? "" : " ").append(GenPdf.pick(LATIN));
        return text.toString();
    }
}
