import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSStream;

/**
 * Embedded Type 1 programs for froe's port of FontBox 2.0.35's Type1Parser,
 * Type1Lexer, PfbParser and Type1CharString (crates/froe/src/tika/pdf/font/
 * type1_program and charstring.rs), as PDType1Font reads them.
 *
 * <p>{@code java GenPdfFontType1 write <out-dir>} writes {@code 10-type1.pdf}:
 * fonts whose {@code FontFile} is a program built here byte by byte (cleartext
 * segment, eexec-encrypted private part in binary or hex, PFB records),
 * without {@code Widths}, so every width comes from rendering a charstring.
 * {@code GenPdfFont dump} writes the expectations. Uses GenPdfFont's helpers.
 */
public class GenPdfFontType1 {

    public static void main(String[] args) throws Exception {
        GenPdfFont.save(Paths.get(args[1]), "10-type1", GenPdfFontType1::fonts);
    }

    // ------------------------------------------------------------ charstrings

    static final Map<String, int[]> COMMANDS = new LinkedHashMap<String, int[]>();

    static {
        String[] one = {"hstem:1", "vstem:3", "vmoveto:4", "rlineto:5", "hlineto:6", "vlineto:7",
            "rrcurveto:8", "closepath:9", "callsubr:10", "return:11", "hsbw:13", "endchar:14",
            "rmoveto:21", "hmoveto:22", "vhcurveto:30", "hvcurveto:31", "unknown0:0", "unknown25:25"};
        for (String entry : one) {
            String[] parts = entry.split(":");
            COMMANDS.put(parts[0], new int[] {Integer.parseInt(parts[1])});
        }
        String[] two = {"dotsection:0", "vstem3:1", "hstem3:2", "seac:6", "sbw:7", "div:12",
            "callothersubr:16", "pop:17", "setcurrentpoint:33", "escape99:99"};
        for (String entry : two) {
            String[] parts = entry.split(":");
            COMMANDS.put(parts[0], new int[] {12, Integer.parseInt(parts[1])});
        }
    }

    /** A plain charstring: Integers as Type 1 numbers, Strings as commands, byte[] raw. */
    static byte[] cs(Object... items) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Object item : items) {
            if (item instanceof Integer) {
                number(out, (Integer) item);
            } else if (item instanceof byte[]) {
                out.write((byte[]) item, 0, ((byte[]) item).length);
            } else {
                int[] command = COMMANDS.get((String) item);
                if (command == null) {
                    throw new IllegalArgumentException((String) item);
                }
                for (int b : command) {
                    out.write(b);
                }
            }
        }
        return out.toByteArray();
    }

    static void number(ByteArrayOutputStream out, int v) {
        if (v >= -107 && v <= 107) {
            out.write(v + 139);
        } else if (v >= 108 && v <= 1131) {
            out.write((v - 108) / 256 + 247);
            out.write((v - 108) % 256);
        } else if (v <= -108 && v >= -1131) {
            out.write((-v - 108) / 256 + 251);
            out.write((-v - 108) % 256);
        } else {
            out.write(255);
            out.write(v >>> 24);
            out.write(v >>> 16);
            out.write(v >>> 8);
            out.write(v);
        }
    }

    /** Type 1 encryption with {@code lenIV} leading bytes (-1: none). */
    static byte[] encrypt(byte[] plain, int r, int lenIV) {
        if (lenIV < 0) {
            return plain;
        }
        byte[] in = new byte[plain.length + lenIV];
        for (int i = 0; i < lenIV; i++) {
            in[i] = (byte) (0x41 + i);
        }
        System.arraycopy(plain, 0, in, lenIV, plain.length);
        byte[] out = new byte[in.length];
        for (int i = 0; i < in.length; i++) {
            int c = ((in[i] & 0xff) ^ (r >> 8)) & 0xff;
            out[i] = (byte) c;
            r = ((c + r) * 52845 + 22719) & 0xffff;
        }
        return out;
    }

    // ---------------------------------------------------------------- programs

    /** What a program holds; the defaults make a well-formed font. */
    static class Program {
        String header = "%!PS-AdobeFont-1.0: Test 001\n";
        String prefix = "";
        String encoding = "/Encoding StandardEncoding def\n";
        String matrix = "/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n";
        String bbox = "/FontBBox {-50 -250 1050 900} readonly def\n";
        String fontInfo = "/FontInfo 3 dict dup begin\n/version (001.000) readonly def\n"
                + "/ItalicAngle 0 def\n/isFixedPitch false def\nend readonly def\n";
        String extra = "";
        String privateExtra = "/BlueValues [-20 0 700 720] def\n/BlueScale 0.039625 def\n/ForceBold false def\n";
        int lenIV = 4;
        boolean lenIVEntry = false;
        List<byte[]> subrs = new ArrayList<byte[]>();
        int subrsDeclared = -1;
        Map<String, byte[]> glyphs = new LinkedHashMap<String, byte[]>();
        String charStringsTail = "end\n";

        byte[] first() {
            String text = header + prefix + "12 dict begin\n" + fontInfo + "/FontName /Test def\n"
                    + encoding + "/PaintType 0 def\n/FontType 1 def\n" + matrix + bbox + extra
                    + "currentdict end\ncurrentfile eexec\n";
            return text.getBytes(StandardCharsets.ISO_8859_1);
        }

        byte[] plainPrivate() {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            write(out, "dup /Private 10 dict dup begin\n/RD{string currentfile exch readstring pop}executeonly def\n"
                    + "/ND{noaccess def}executeonly def\n/NP{noaccess put}executeonly def\n");
            if (lenIVEntry) {
                write(out, "/lenIV " + lenIV + " def\n");
            }
            write(out, privateExtra);
            int declared = subrsDeclared >= 0 ? subrsDeclared : subrs.size();
            write(out, "/Subrs " + declared + " array\n");
            for (int i = 0; i < subrs.size(); i++) {
                byte[] data = encrypt(subrs.get(i), 4330, lenIV);
                write(out, "dup " + i + " " + data.length + " RD ");
                out.write(data, 0, data.length);
                write(out, " NP\n");
            }
            write(out, "ND\n2 index /CharStrings " + glyphs.size() + " dict dup begin\n");
            for (Map.Entry<String, byte[]> glyph : glyphs.entrySet()) {
                byte[] data = encrypt(glyph.getValue(), 4330, lenIV);
                write(out, "/" + glyph.getKey() + " " + data.length + " RD ");
                out.write(data, 0, data.length);
                write(out, " ND\n");
            }
            write(out, charStringsTail + "end\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\n"
                    + "mark currentfile closefile\n");
            return out.toByteArray();
        }

        byte[] second() {
            return encrypt(plainPrivate(), 55665, 4);
        }

        byte[] secondHex() {
            byte[] binary = second();
            StringBuilder hex = new StringBuilder();
            for (int i = 0; i < binary.length; i++) {
                hex.append(String.format("%02x", binary[i] & 0xff));
                if (i % 32 == 31) {
                    hex.append('\n');
                }
            }
            hex.append('\n');
            return hex.toString().getBytes(StandardCharsets.ISO_8859_1);
        }
    }

    static void write(ByteArrayOutputStream out, String text) {
        byte[] bytes = text.getBytes(StandardCharsets.ISO_8859_1);
        out.write(bytes, 0, bytes.length);
    }

    static byte[] concat(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) {
            out.write(part, 0, part.length);
        }
        return out.toByteArray();
    }

    static byte[] pfbRecord(int type, byte[] data) {
        byte[] header = {(byte) 0x80, (byte) type, (byte) data.length, (byte) (data.length >> 8),
            (byte) (data.length >> 16), (byte) (data.length >> 24)};
        return concat(header, data);
    }

    static final byte[] TRAILER = ("0000000000000000000000000000000000000000000000000000000000000000\n"
            + "cleartomark\n").getBytes(StandardCharsets.ISO_8859_1);

    /** The standard glyph set: names a well-formed font has. */
    static Program standard() {
        Program p = new Program();
        // Subrs 0-3: the flex and hint replacement subroutines.
        p.subrs.add(cs(3, 0, "callothersubr", "pop", "pop", "setcurrentpoint", "return"));
        p.subrs.add(cs(0, 1, "callothersubr", "return"));
        p.subrs.add(cs(0, 2, "callothersubr", "return"));
        p.subrs.add(cs("return"));
        p.subrs.add(cs(1, 3, "callothersubr", "pop", "callsubr", "return"));
        p.subrs.add(cs(50, 0, "rlineto", "return"));
        p.glyphs.put(".notdef", cs(0, 250, "hsbw", "endchar"));
        p.glyphs.put("space", cs(0, 278, "hsbw", "endchar"));
        p.glyphs.put("A", cs(10, 667, "hsbw", 0, 0, "rmoveto", 300, 700, "rlineto", 300, -700, "rlineto",
                "closepath", "endchar"));
        p.glyphs.put("B", cs(20, 0, 611, 0, "sbw", 0, 0, "rmoveto", 0, 700, "rlineto", "closepath", "endchar"));
        p.glyphs.put("acute", cs(30, 333, "hsbw", 100, 600, "rmoveto", 100, 100, "rlineto", "endchar"));
        p.glyphs.put("Aacute", cs(10, 667, "hsbw", 0, 167, 0, 65, 194, "seac"));
        p.glyphs.put("C", cs(0, 1001, 2, "div", "hsbw", 5, "callsubr", "endchar"));
        p.glyphs.put("D", cs(0, 722, "hsbw", 1, "callsubr", 10, 0, "rmoveto", 10, 10, "rmoveto", 10, 10,
                "rmoveto", 10, 10, "rmoveto", 10, 10, "rmoveto", 10, 10, "rmoveto", 10, 10, "rmoveto",
                50, 20, 30, 0, "callsubr", 2, "callsubr", "endchar"));
        p.glyphs.put("E", cs(0, 556, "hsbw", 5, 4, "callsubr", "endchar"));
        p.glyphs.put("F", cs(0, 500, "hsbw", "pop", "endchar"));
        p.glyphs.put("G", cs(0, 600, "hsbw", 9, "callsubr", "endchar"));
        p.glyphs.put("H", cs(0, 0, 0, 65, 194, "seac", 0, 640, "hsbw", "endchar"));
        p.glyphs.put("I", cs(0, 278, "hsbw", 0, 0, "rmoveto", 0, 700, "rlineto", 0, 0, 0, 73, 0, "seac"));
        p.glyphs.put("J", cs(0, 0, 0, 74, 0, "seac", 0, 500, "hsbw", 0, 0, "rmoveto"));
        p.glyphs.put("K", cs(0, 722, "hsbw", "unknown25", "escape99", "unknown0", "return", 400, "hlineto",
                "dotsection", "endchar"));
        p.glyphs.put("L", cs(0, 556, "hsbw", 0, 0, 0, 77, 76, "seac", "endchar"));
        p.glyphs.put("M", cs(0, 833, "hsbw", 0, 0, 0, 65, 77, "seac", "endchar"));
        p.glyphs.put("N", cs(0, 70000, "hsbw", "endchar"));
        p.glyphs.put("O", cs(0, 778, "hsbw", 3, 2, 1, 4, 0, "callothersubr", "pop", "pop", "endchar"));
        p.glyphs.put("P", cs(0, 667, "hsbw", 7, 5, 2, 9, "div", 3, 2, 7, "callothersubr", "pop", "pop",
                "pop", "endchar"));
        p.glyphs.put("Q", cs(0, 778, "hsbw", "callsubr", 5, 9, "endchar"));
        p.glyphs.put("R", cs(1, 2, "callothersubr", "pop", "endchar"));
        p.glyphs.put("S", cs(0, 556, "hsbw", 0, 9, 12, "div", "pop", "endchar"));
        p.glyphs.put("T", cs(1, 611, "hsbw", 1, "div", "endchar"));
        p.glyphs.put("U", cs(0, -722, "hsbw", "endchar"));
        p.glyphs.put("V", new byte[] {(byte) 139, (byte) 247});
        p.glyphs.put("W", new byte[] {12});
        return p;
    }

    static final String CUSTOM_ENCODING = "/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n"
            + "dup 32 /space put\ndup 65 /A put\ndup 66 /B put\ndup 67 /C put\ndup 68 /D put\n"
            + "dup 69 /E put\ndup 70 /F put\ndup 71 /G put\ndup 72 /H put\ndup 73 /I put\n"
            + "dup 74 /J put\ndup 75 /K put\ndup 76 /L put\ndup 77 /M put\ndup 78 /N put\n"
            + "dup 79 /O put\ndup 80 /P put\ndup 81 /Q put\ndup 82 /R put\ndup 83 /S put\n"
            + "dup 84 /T put\ndup 85 /U put\ndup 86 /V put\ndup 87 /W put\ndup 88 /Aacute put\n"
            + "dup 89 /missing put\ndup 90 /acute put\ndup 160 /space put\ndup 33 /space put\n"
            + "dup 300 /B put\ndup -5 /A put\ndup 65 /A put\nreadonly def\n";

    static COSDictionary descriptor(Object fontFile, Object bbox, int flags) {
        return GenPdfFont.dict("Type", "/FontDescriptor", "FontName", "/TestType1", "Flags", flags,
                "FontBBox", bbox, "FontFile", fontFile);
    }

    static COSStream fontFile(byte[] bytes, Integer length1, Integer length2) throws java.io.IOException {
        COSStream stream = GenPdfFont.stream(bytes, true);
        if (length1 != null) {
            stream.setInt(COSName.LENGTH1, length1);
        }
        if (length2 != null) {
            stream.setInt(COSName.LENGTH2, length2);
        }
        stream.setInt(COSName.getPDFName("Length3"), 0);
        return stream;
    }

    static COSDictionary type1(Program p, byte[] bytes, Integer length1, Integer length2, Object bbox,
            Object... more) throws java.io.IOException {
        Object[] all = new Object[more.length + 2];
        all[0] = "FontDescriptor";
        all[1] = descriptor(fontFile(bytes, length1, length2), bbox, flags);
        System.arraycopy(more, 0, all, 2, more.length);
        return GenPdfFont.font("Type1", "TestType1", all);
    }

    static COSDictionary segments(Program p, Object bbox, Object... more) throws java.io.IOException {
        byte[] first = p.first();
        byte[] second = p.second();
        return type1(p, concat(first, second, TRAILER), first.length, second.length, bbox, more);
    }

    static final Object ZERO_BOX = new Object[] {0, 0, 0, 0};

    /** The descriptor flags the next font gets (32: non-symbolic). */
    static int flags = 32;

    static List<COSDictionary> fonts() throws Exception {
        List<COSDictionary> list = new ArrayList<COSDictionary>();
        // 0: binary eexec, custom built-in encoding, every glyph form.
        Program custom = standard();
        custom.encoding = CUSTOM_ENCODING;
        list.add(segments(custom, ZERO_BOX));
        // 1: hex eexec, StandardEncoding, a sheared and translated matrix, the font's box.
        Program hex = standard();
        hex.matrix = "/FontMatrix [0.002 0 0.0005 0.002 3 0] readonly def\n";
        byte[] first = hex.first();
        byte[] second = hex.secondHex();
        list.add(type1(hex, concat(first, second, TRAILER), first.length, second.length, ZERO_BOX));
        // 2: PFB records with a cleartomark trailer; the descriptor's box.
        Program pfb = standard();
        pfb.encoding = CUSTOM_ENCODING;
        list.add(type1(pfb, concat(pfbRecord(1, pfb.first()), pfbRecord(2, pfb.second()),
                pfbRecord(1, TRAILER), new byte[] {(byte) 0x80, 3}), null, null,
                new Object[] {-10, -20, 900, 800}));
        // 3: PFB split into several records, ASCII after binary.
        byte[] pfbSecond = pfb.second();
        int half = pfbSecond.length / 2;
        list.add(type1(pfb, concat(pfbRecord(1, pfb.first()), pfbRecord(2, java.util.Arrays.copyOf(pfbSecond, half)),
                pfbRecord(1, "% comment\n".getBytes(StandardCharsets.ISO_8859_1)),
                pfbRecord(2, java.util.Arrays.copyOfRange(pfbSecond, half, pfbSecond.length))), null, null,
                ZERO_BOX));
        // 4: the PDF's Encoding over the built-in one; Length1 wrong (repaired).
        Program differences = standard();
        differences.encoding = CUSTOM_ENCODING;
        byte[] dFirst = differences.first();
        byte[] dSecond = differences.second();
        flags = 4;
        list.add(type1(differences, concat(dFirst, dSecond), dFirst.length + 7, dSecond.length + 99, ZERO_BOX,
                "Encoding", GenPdfFont.dict("Differences", new Object[] {65, "/B", "/C", "/zzz"})));
        flags = 32;
        // 5: lenIV -1 (charstrings not encrypted), FontDirectory prefix, systemdict wrapper, Metrics.
        Program plain = standard();
        plain.lenIV = -1;
        plain.lenIVEntry = true;
        plain.prefix = "FontDirectory /Test known {/Test findfont dup /UniqueID known {dup /UniqueID get 5 eq exch "
                + "/FontType get 1 eq and} {pop false} ifelse {save true} {false} ifelse} {false} ifelse\n";
        plain.extra = "/UniqueID 4 systemdict /internaldict known {1183615869 systemdict /internaldict get exec "
                + "/StemSnapLength 2 index put} {} ifelse {pop 5} if def\n"
                + "/Metrics 2 dict dup begin /A 600 def /B [0 500] def end readonly def\n"
                + "/StrokeWidth 0 def /FID 8#17 def\n";
        plain.encoding = CUSTOM_ENCODING;
        list.add(segments(plain, ZERO_BOX));
        // 6: lenIV 0, a Subrs array declared larger than filled, NP and | forms.
        Program zero = standard();
        zero.lenIV = 0;
        zero.lenIVEntry = true;
        zero.subrsDeclared = 12;
        zero.encoding = CUSTOM_ENCODING;
        list.add(segments(zero, ZERO_BOX));
        // 7: no FontBBox in the program and an all-zero descriptor box: getBoundingBox throws.
        Program noBox = standard();
        noBox.bbox = "";
        noBox.matrix = "/FontMatrix [0.001 0 0 0.001] readonly def\n";
        list.add(segments(noBox, ZERO_BOX));
        // 8: no Encoding in the program or the PDF: readEncodingFromFont's NullPointerException.
        Program noEncoding = standard();
        noEncoding.encoding = "";
        list.add(segments(noEncoding, ZERO_BOX));
        // 9: the same, but the PDF names an encoding.
        list.add(segments(noEncoding, ZERO_BOX, "Encoding", "/WinAnsiEncoding"));
        // 10: damaged: bad start of the ASCII segment (substitute).
        Program badStart = standard();
        badStart.header = "XX";
        list.add(segments(badStart, ZERO_BOX));
        // 11: damaged: a stray parenthesis.
        Program paren = standard();
        paren.extra = ") def\n";
        list.add(segments(paren, ZERO_BOX));
        // 12: damaged: FontInfo's ItalicAngle is not a number (NumberFormatException in the ASCII part).
        Program angle = standard();
        angle.fontInfo = "/FontInfo 2 dict dup begin\n/ItalicAngle abc def\n/version () def\nend readonly def\n";
        list.add(segments(angle, ZERO_BOX));
        // 13: runtime: BlueScale is not a number (NumberFormatException in the binary part).
        Program blue = standard();
        blue.privateExtra = "/BlueScale x1 def\n";
        list.add(segments(blue, ZERO_BOX));
        // 14: runtime: lenIV is not a number (NumberFormatException in the binary part).
        Program emptyValue = standard();
        emptyValue.privateExtra = "/lenIV [] def\n";
        list.add(segments(emptyValue, ZERO_BOX));
        // 15: damaged: no CharStrings.
        Program noCharStrings = standard();
        noCharStrings.glyphs.clear();
        noCharStrings.charStringsTail = "";
        byte[] ncFirst = noCharStrings.first();
        byte[] ncSecond = encrypt("dup /Private 1 dict dup begin\n/ND{noaccess def}executeonly def\nend\n"
                .getBytes(StandardCharsets.ISO_8859_1), 55665, 4);
        list.add(type1(noCharStrings, concat(ncFirst, ncSecond), ncFirst.length, ncSecond.length, ZERO_BOX));
        // 16: a program without .notdef: missing glyphs throw IOException.
        Program noNotdef = standard();
        noNotdef.glyphs.remove(".notdef");
        noNotdef.encoding = CUSTOM_ENCODING;
        list.add(segments(noNotdef, ZERO_BOX));
        // 17: the first segment only (Length2 0): not embedded, the substitute.
        Program onlyFirst = standard();
        byte[] ofFirst = onlyFirst.first();
        list.add(type1(onlyFirst, ofFirst, ofFirst.length, 0, ZERO_BOX));
        // 18: PFB damaged: bad record type, then a truncated record.
        list.add(type1(pfb, concat(pfbRecord(1, pfb.first()), new byte[] {(byte) 0x80, 7, 0, 0, 0, 0}), null, null,
                ZERO_BOX));
        byte[] truncated = concat(pfbRecord(1, pfb.first()), pfbRecord(2, pfb.second()));
        list.add(type1(pfb, java.util.Arrays.copyOf(truncated, truncated.length - 10), null, null, ZERO_BOX));
        // 20: an encoding with a named encoding other than StandardEncoding (damaged).
        Program iso = standard();
        iso.encoding = "/Encoding ISOLatin1Encoding def\n";
        list.add(segments(iso, ZERO_BOX));
        // 21: radix and real numbers, an encoding with odd codes, a FontMatrix of reals.
        Program numbers = standard();
        numbers.encoding = "/Encoding 8#400 array\ndup 32 /space put dup 16#41 /B put dup 66 /A put readonly def\n";
        numbers.matrix = "/FontMatrix [1.0e-3 0 0 .001 0 0] readonly def\n";
        list.add(segments(numbers, ZERO_BOX));
        // 22: a negative charstring length (NegativeArraySizeException).
        Program negative = standard();
        negative.privateExtra = "/OtherBlues [] def\n";
        byte[] nFirst = negative.first();
        byte[] nPlain = concat(negative.plainPrivate());
        String nText = new String(nPlain, StandardCharsets.ISO_8859_1).replaceFirst("/space [0-9]+ RD", "/space -6 RD");
        byte[] nSecond = encrypt(nText.getBytes(StandardCharsets.ISO_8859_1), 55665, 4);
        list.add(type1(negative, concat(nFirst, nSecond), nFirst.length, nSecond.length, ZERO_BOX));
        // 23: an undefined subroutine in the space glyph (getSpaceWidth catches, others throw).
        Program undefinedSubr = standard();
        undefinedSubr.subrsDeclared = 9;
        undefinedSubr.glyphs.put("space", cs(0, 278, "hsbw", 8, "callsubr", "endchar"));
        undefinedSubr.encoding = CUSTOM_ENCODING;
        list.add(segments(undefinedSubr, ZERO_BOX));
        // 24: the space glyph throws while rendering after its width (Unhandled command).
        Program spacePop = standard();
        spacePop.glyphs.put("space", cs(0, 333, "hsbw", "pop", "endchar"));
        spacePop.encoding = CUSTOM_ENCODING;
        list.add(segments(spacePop, ZERO_BOX));
        // 25-26: huge and overlapping W/W2 ranges (PDFBox puts every CID).
        Object[] hugeW = {0, 3000000, 500, 10, 20, 700, 2999990, new Object[] {100, 200}, 5, 4, 900};
        Object[] hugeW2 = {0, 2500000, -900, 400, 880, 7, 9, -500, 1, 2, 3, new Object[] {-1, 2, 3}};
        list.add(GenPdfFont.type0("Huge-Identity-V", "/Identity-V", GenPdfFont.cidFont("CIDFontType0",
                "Huge", null, GenPdfFont.array(hugeW), null, "W2", GenPdfFont.array(hugeW2))));
        Object[] bigW = {0, 1000000, 250, 32, 32, 0, 40, new Object[] {300, 0, -5}};
        list.add(GenPdfFont.type0("Big-Identity-H", "/Identity-H", GenPdfFont.cidFont("CIDFontType2",
                "Big", null, GenPdfFont.array(bigW), null, "DW", 0)));
        return list;
    }
}
