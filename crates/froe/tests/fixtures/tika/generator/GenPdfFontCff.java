import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.apache.fontbox.cff.CFFStandardString;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSStream;

/**
 * Embedded CFF programs for froe's port of FontBox 2.0.35's CFFParser,
 * CFFType1Font, CFFCIDFont and Type2CharString (crates/froe/src/tika/pdf/font/
 * cff and type1c.rs), as PDType1CFont, PDCIDFontType0 and OTFParser read them.
 *
 * <p>{@code java GenPdfFontCff write <out-dir>} writes {@code 11-cff.pdf}: Type 1
 * fonts whose {@code FontFile3} is a CFF program built here byte by byte
 * (standard, expert and custom charsets, encodings with supplements), without
 * {@code Widths}, so every width comes from a Type 2 charstring; Type 0 fonts
 * over CIDFontType0 programs (FDSelect formats 0 and 3, several Font DICTs,
 * {@code DW 0} so the space width reads the program); damaged programs; and
 * CIDFontType2 fonts over OpenType ({@code OTTO}) programs with a {@code CFF }
 * table. {@code GenPdfFont dump} writes the expectations. Uses GenPdfFont's
 * helpers.
 */
public class GenPdfFontCff {

    public static void main(String[] args) throws Exception {
        GenPdfFont.save(Paths.get(args[1]), "11-cff", GenPdfFontCff::fonts);
    }

    // ------------------------------------------------------------ numbers

    static byte[] concat(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) {
            out.write(part, 0, part.length);
        }
        return out.toByteArray();
    }

    static byte[] bytes(int... values) {
        byte[] out = new byte[values.length];
        for (int i = 0; i < values.length; i++) {
            out[i] = (byte) values[i];
        }
        return out;
    }

    /** A DICT integer in its shortest form. */
    static byte[] dictInt(int v) {
        if (v >= -107 && v <= 107) {
            return bytes(v + 139);
        } else if (v >= 108 && v <= 1131) {
            return bytes((v - 108) / 256 + 247, (v - 108) % 256);
        } else if (v <= -108 && v >= -1131) {
            return bytes((-v - 108) / 256 + 251, (-v - 108) % 256);
        } else if (v >= -32768 && v <= 32767) {
            return bytes(28, v >> 8, v);
        }
        return int5(v);
    }

    /** A DICT integer in five bytes (offsets, so the layout does not move). */
    static byte[] int5(int v) {
        return bytes(29, v >>> 24, v >>> 16, v >>> 8, v);
    }

    /** A DICT real from its decimal text. */
    static byte[] real(String text) {
        List<Integer> nibbles = new ArrayList<Integer>();
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c >= '0' && c <= '9') {
                nibbles.add(c - '0');
            } else if (c == '.') {
                nibbles.add(0xa);
            } else if (c == 'E' && i + 1 < text.length() && text.charAt(i + 1) == '-') {
                nibbles.add(0xc);
                i++;
            } else if (c == 'E') {
                nibbles.add(0xb);
            } else if (c == '-') {
                nibbles.add(0xe);
            }
        }
        nibbles.add(0xf);
        if (nibbles.size() % 2 == 1) {
            nibbles.add(0xf);
        }
        byte[] out = new byte[1 + nibbles.size() / 2];
        out[0] = 30;
        for (int i = 0; i < nibbles.size(); i += 2) {
            out[1 + i / 2] = (byte) (nibbles.get(i) << 4 | nibbles.get(i + 1));
        }
        return out;
    }

    /** DICT data: Integers, Strings as reals, int[] as operators, byte[] raw. */
    static byte[] dict(Object... items) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Object item : items) {
            byte[] part;
            if (item instanceof Integer) {
                part = dictInt((Integer) item);
            } else if (item instanceof String) {
                part = real((String) item);
            } else if (item instanceof int[]) {
                part = bytes((int[]) item);
            } else {
                part = (byte[]) item;
            }
            out.write(part, 0, part.length);
        }
        return out.toByteArray();
    }

    static final int[] FONT_BBOX = {5};
    static final int[] CHARSET = {15};
    static final int[] ENCODING = {16};
    static final int[] CHAR_STRINGS = {17};
    static final int[] PRIVATE = {18};
    static final int[] SUBRS = {19};
    static final int[] DEFAULT_WIDTH = {20};
    static final int[] NOMINAL_WIDTH = {21};
    static final int[] FONT_MATRIX = {12, 7};
    static final int[] SYNTHETIC_BASE = {12, 20};
    static final int[] ROS = {12, 30};
    static final int[] CID_COUNT = {12, 34};
    static final int[] FD_ARRAY = {12, 36};
    static final int[] FD_SELECT = {12, 37};
    static final int[] FONT_NAME = {12, 38};

    /** An INDEX with the smallest offset size. */
    static byte[] index(List<byte[]> items) {
        if (items.isEmpty()) {
            return bytes(0, 0);
        }
        int total = 1;
        for (byte[] item : items) {
            total += item.length;
        }
        int offSize = total <= 0xff ? 1 : total <= 0xffff ? 2 : total <= 0xffffff ? 3 : 4;
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(items.size() >> 8);
        out.write(items.size());
        out.write(offSize);
        int offset = 1;
        for (int i = 0; i <= items.size(); i++) {
            for (int shift = (offSize - 1) * 8; shift >= 0; shift -= 8) {
                out.write(offset >>> shift);
            }
            if (i < items.size()) {
                offset += items.get(i).length;
            }
        }
        for (byte[] item : items) {
            out.write(item, 0, item.length);
        }
        return out.toByteArray();
    }

    static List<byte[]> list(byte[]... items) {
        return new ArrayList<byte[]>(Arrays.asList(items));
    }

    // ------------------------------------------------------------ charstrings

    static final Map<String, int[]> OPERATORS = new HashMap<String, int[]>();

    static {
        String[] one = {"hstem:1", "vstem:3", "vmoveto:4", "rlineto:5", "hlineto:6", "vlineto:7",
            "rrcurveto:8", "callsubr:10", "return:11", "endchar:14", "hstemhm:18", "hintmask:19",
            "cntrmask:20", "rmoveto:21", "hmoveto:22", "vstemhm:23", "rcurveline:24", "rlinecurve:25",
            "vvcurveto:26", "hhcurveto:27", "callgsubr:29", "vhcurveto:30", "hvcurveto:31",
            "unknown0:0", "unknown2:2", "unknown9:9"};
        for (String entry : one) {
            String[] parts = entry.split(":");
            OPERATORS.put(parts[0], new int[] {Integer.parseInt(parts[1])});
        }
        String[] two = {"and:3", "or:4", "not:5", "abs:9", "add:10", "sub:11", "div:12", "neg:14",
            "eq:15", "drop:18", "put:20", "get:21", "ifelse:22", "random:23", "mul:24", "sqrt:26",
            "dup:27", "exch:28", "index:29", "roll:30", "hflex:34", "flex:35", "hflex1:36",
            "flex1:37", "escape99:99"};
        for (String entry : two) {
            String[] parts = entry.split(":");
            OPERATORS.put(parts[0], new int[] {12, Integer.parseInt(parts[1])});
        }
    }

    /** A Type 2 charstring: Integers, Doubles as 16.16 fixed (255), Strings as operators, byte[] raw. */
    static byte[] t2(Object... items) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Object item : items) {
            byte[] part;
            if (item instanceof Integer) {
                int v = (Integer) item;
                part = v >= -1131 && v <= 1131 ? dictInt(v) : bytes(28, v >> 8, v);
            } else if (item instanceof Double) {
                int fixed = (int) Math.round((Double) item * 65536);
                part = bytes(255, fixed >>> 24, fixed >>> 16, fixed >>> 8, fixed);
            } else if (item instanceof String) {
                int[] operator = OPERATORS.get((String) item);
                if (operator == null) {
                    throw new IllegalArgumentException((String) item);
                }
                part = bytes(operator);
            } else {
                part = (byte[]) item;
            }
            out.write(part, 0, part.length);
        }
        return out.toByteArray();
    }

    /** The charstrings of the Type 1-keyed fonts, by GID modulo the size. */
    static final byte[][] POOL = {
        t2("endchar"),
        t2(150, "endchar"),
        t2(200, 0, 0, "rmoveto", 300, 700, "rlineto", 300, -700, "rlineto", "endchar"),
        t2(50, 0, 20, 100, 20, "hstem", 0, 0, "rmoveto", 100, "hlineto", 100, "vlineto", "endchar"),
        t2(5, 20, 10, 30, 10, "hstemhm", 15, 10, "hintmask", bytes(0xe0), 0, 0, "rmoveto", "cntrmask",
                bytes(0xa0), "endchar"),
        t2(-107, "callsubr", "endchar"),
        t2(-107, "callgsubr", "endchar"),
        t2(300, 0, 0, 65, 66, "endchar"),
        t2(0, 0, 65, 66, "endchar"),
        t2(400, 0, "hmoveto", 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 50, "flex", "endchar"),
        t2(0, "hmoveto", 10, 20, 30, 40, 50, 60, 70, "hflex", 1, 2, 3, 4, 5, 6, 7, 8, 9, "hflex1", "endchar"),
        t2(10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, "flex1", 1, 2, 3, "hflex", "endchar"),
        t2(321.5, 0, "hmoveto", "endchar"),
        t2(1000, 2, "div", 0, "hmoveto", "endchar"),
        t2(100, 0, "hmoveto", 1, 2, 3, "flex", "endchar"),
        t2(1.5, "callsubr", "endchar"),
        t2(-300, "callsubr", "endchar"),
        t2(0, 0, "rmoveto", 10, 20, 30, 40, 50, 60, 70, 80, "rcurveline", 1, 2, 3, 4, 5, 6, 7, 8,
                "rlinecurve", 1, 2, 3, 4, 5, "vvcurveto", 1, 2, 3, 4, 5, "hhcurveto", 1, 2, 3, 4, 5, 6, 7, 8,
                "hvcurveto", 1, 2, 3, 4, "vhcurveto", 1, 2, 3, 4, 5, 6, "rrcurveto", "endchar"),
        t2(777, "escape99", 5, "unknown2", "endchar"),
        t2(32767, 0, "hmoveto", "endchar"),
        new byte[0],
        t2(600, 10, 20, "vstemhm", 30, "hmoveto", 40, "vlineto", "endchar"),
        t2(1, 2, "add", 3, "mul", 0, "hmoveto", 7, "neg", "abs", "drop", "endchar"),
        t2(5, "callsubr", "endchar"),
        t2(-106, "callsubr"),
        t2(-105, "callsubr", 0, "hmoveto", 10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140,
                "rrcurveto", "endchar", "return"),
        t2(-32000, 0, "hmoveto", "endchar"),
        t2(120, 1, 2, 3, 4, "vstem", 5, 6, "hintmask", bytes(0xff), "endchar"),
    };

    static List<byte[]> localSubrs() {
        return list(t2(0, 100, "rlineto", "return"), t2(250, 0, 0, 65, 66, "endchar"), t2(100, "return"));
    }

    // ------------------------------------------------------------ programs

    /** A Private DICT and its local subroutines. */
    static class Priv {
        byte[] dict = new byte[0];
        List<byte[]> subrs = new ArrayList<byte[]>();

        Priv(byte[] dict, List<byte[]> subrs) {
            this.dict = dict;
            this.subrs = subrs;
        }

        int size() {
            return subrs.isEmpty() ? dict.length : dict.length + 6;
        }

        byte[] bytes() {
            if (subrs.isEmpty()) {
                return dict;
            }
            return concat(dict, int5(size()), GenPdfFontCff.bytes(SUBRS), index(subrs));
        }
    }

    /** A Font DICT of a CID font. */
    static class Fd {
        byte[] dict;
        Priv priv;

        Fd(byte[] dict, Priv priv) {
            this.dict = dict;
            this.priv = priv;
        }
    }

    /** What a CFF program holds. */
    static class Cff {
        String name = "TestCFF";
        List<String> strings = new ArrayList<String>();
        List<byte[]> gsubrs = list(t2(0, 50, "rlineto", "return"));
        List<byte[]> charStrings = new ArrayList<byte[]>();
        byte[] top = new byte[0];
        byte[] charset;
        int charsetId = -1;
        byte[] encoding;
        int encodingId = -1;
        boolean charStringsEntry = true;
        Priv priv = new Priv(dict(500, DEFAULT_WIDTH, 100, NOMINAL_WIDTH), localSubrs());
        boolean cid;
        byte[] fdSelect;
        List<Fd> fds = new ArrayList<Fd>();

        int sid(String name) {
            if (STANDARD.containsKey(name)) {
                return STANDARD.get(name);
            }
            if (!strings.contains(name)) {
                strings.add(name);
            }
            return 391 + strings.indexOf(name);
        }

        byte[] build() {
            int registry = cid ? sid("Adobe") : 0;
            int ordering = cid ? sid("Identity") : 0;
            int[] offsets = new int[6];
            int[] fdPrivate = new int[fds.size()];
            byte[] result = null;
            for (int pass = 0; pass < 2; pass++) {
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                write(out, bytes(1, 0, 4, 4));
                write(out, index(list(name.getBytes(StandardCharsets.ISO_8859_1))));
                ByteArrayOutputStream top = new ByteArrayOutputStream();
                if (cid) {
                    write(top, dict(registry, ordering, 0, ROS));
                }
                write(top, this.top);
                if (charset != null) {
                    write(top, dict(int5(offsets[0]), CHARSET));
                } else if (charsetId >= 0) {
                    write(top, dict(charsetId, CHARSET));
                }
                if (encoding != null) {
                    write(top, dict(int5(offsets[1]), ENCODING));
                } else if (encodingId >= 0) {
                    write(top, dict(encodingId, ENCODING));
                }
                if (charStringsEntry) {
                    write(top, dict(int5(offsets[2]), CHAR_STRINGS));
                }
                if (!cid && priv != null) {
                    write(top, dict(int5(priv.size()), int5(offsets[3]), PRIVATE));
                }
                if (cid) {
                    write(top, dict(int5(offsets[4]), FD_ARRAY));
                    if (fdSelect != null) {
                        write(top, dict(int5(offsets[5]), FD_SELECT));
                    }
                }
                write(out, index(list(top.toByteArray())));
                List<byte[]> stringBytes = new ArrayList<byte[]>();
                for (String string : strings) {
                    stringBytes.add(string.getBytes(StandardCharsets.ISO_8859_1));
                }
                write(out, index(stringBytes));
                write(out, index(gsubrs));
                offsets[2] = out.size();
                write(out, index(charStrings));
                if (charset != null) {
                    offsets[0] = out.size();
                    write(out, charset);
                }
                if (encoding != null) {
                    offsets[1] = out.size();
                    write(out, encoding);
                }
                if (cid) {
                    if (fdSelect != null) {
                        offsets[5] = out.size();
                        write(out, fdSelect);
                    }
                    offsets[4] = out.size();
                    List<byte[]> fdDicts = new ArrayList<byte[]>();
                    for (int i = 0; i < fds.size(); i++) {
                        Fd fd = fds.get(i);
                        fdDicts.add(fd.priv == null ? fd.dict
                                : concat(fd.dict, dict(int5(fd.priv.size()), int5(fdPrivate[i]), PRIVATE)));
                    }
                    write(out, index(fdDicts));
                    for (int i = 0; i < fds.size(); i++) {
                        if (fds.get(i).priv != null) {
                            fdPrivate[i] = out.size();
                            write(out, fds.get(i).priv.bytes());
                        }
                    }
                } else if (priv != null) {
                    offsets[3] = out.size();
                    write(out, priv.bytes());
                }
                result = out.toByteArray();
            }
            return result;
        }
    }

    static void write(ByteArrayOutputStream out, byte[] bytes) {
        out.write(bytes, 0, bytes.length);
    }

    static final Map<String, Integer> STANDARD = new HashMap<String, Integer>();

    static {
        for (int sid = 0; sid <= 390; sid++) {
            STANDARD.put(CFFStandardString.getName(sid), sid);
        }
    }

    /** {@code .notdef space exclam quotedbl A … Z}: SIDs 0, 1–3, 34–59. */
    static List<String> latinNames() {
        List<String> names = new ArrayList<String>(Arrays.asList(".notdef", "space", "exclam", "quotedbl"));
        for (char c = 'A'; c <= 'Z'; c++) {
            names.add(String.valueOf(c));
        }
        return names;
    }

    static int code(String name) {
        switch (name) {
            case "space":
                return 32;
            case "exclam":
                return 33;
            case "quotedbl":
                return 34;
            default:
                return name.length() == 1 ? name.charAt(0) : 200 + name.charAt(name.length() - 1) - '0';
        }
    }

    /** A Type 1-keyed program over {@code names}, its charstrings from {@link #POOL}. */
    static Cff type1Keyed(List<String> names) {
        Cff cff = new Cff();
        for (int gid = 0; gid < names.size(); gid++) {
            cff.charStrings.add(POOL[gid % POOL.length]);
        }
        cff.top = dict(-50, -250, 1050, 900, FONT_BBOX);
        return cff;
    }

    /** Charset format 0: the SID of each GID after 0. */
    static byte[] charset0(Cff cff, List<String> names) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(0);
        for (int gid = 1; gid < names.size(); gid++) {
            int sid = cff.sid(names.get(gid));
            out.write(sid >> 8);
            out.write(sid);
        }
        return out.toByteArray();
    }

    /** Charset format 1 or 2: ranges of (first, nLeft). */
    static byte[] charsetRanges(int format, int... ranges) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(format);
        for (int i = 0; i < ranges.length; i += 2) {
            out.write(ranges[i] >> 8);
            out.write(ranges[i]);
            if (format == 2) {
                out.write(ranges[i + 1] >> 8);
            }
            out.write(ranges[i + 1]);
        }
        return out.toByteArray();
    }

    /** Encoding format 0: the code of each GID after 0. */
    static byte[] encoding0(List<String> names, int... supplements) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(supplements.length > 0 ? 0x80 : 0);
        out.write(names.size() - 1);
        for (int gid = 1; gid < names.size(); gid++) {
            out.write(code(names.get(gid)));
        }
        supplement(out, supplements);
        return out.toByteArray();
    }

    /** Supplements: (code, SID) pairs. */
    static void supplement(ByteArrayOutputStream out, int... pairs) {
        if (pairs.length == 0) {
            return;
        }
        out.write(pairs.length / 2);
        for (int i = 0; i < pairs.length; i += 2) {
            out.write(pairs[i]);
            out.write(pairs[i + 1] >> 8);
            out.write(pairs[i + 1]);
        }
    }

    // ------------------------------------------------------------ CID programs

    /** A CID-keyed program of {@code count} glyphs: GID g has width g * 10 + 1 over the nominal. */
    static Cff cidKeyed(int count) {
        Cff cff = new Cff();
        cff.cid = true;
        cff.priv = null;
        cff.charStrings.add(t2("endchar"));
        for (int gid = 1; gid < count; gid++) {
            cff.charStrings.add(t2(gid * 10 + 1, 0, "hmoveto", "endchar"));
        }
        cff.top = dict(-100, -200, 1100, 950, FONT_BBOX, count, CID_COUNT);
        return cff;
    }

    static Priv cidPrivate(int defaultWidth, int nominalWidth) {
        return new Priv(dict(defaultWidth, DEFAULT_WIDTH, nominalWidth, NOMINAL_WIDTH), new ArrayList<byte[]>());
    }

    static byte[] fdSelect3(int sentinel, int... ranges) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(3);
        out.write(ranges.length / 2 >> 8);
        out.write(ranges.length / 2);
        for (int i = 0; i < ranges.length; i += 2) {
            out.write(ranges[i] >> 8);
            out.write(ranges[i]);
            out.write(ranges[i + 1]);
        }
        out.write(sentinel >> 8);
        out.write(sentinel);
        return out.toByteArray();
    }

    /** CID charset format 0: CID 2 * GID. */
    static byte[] doubledCids(int count) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(0);
        for (int gid = 1; gid < count; gid++) {
            out.write(gid * 2 >> 8);
            out.write(gid * 2);
        }
        return out.toByteArray();
    }

    /** Two Font DICTs: FD 0 with a matrix and widths 500/100, FD 1 with 777/0. */
    static Cff twoFds(Cff cff) {
        cff.fds.add(new Fd(dict(cff.sid("TestCID-Zero"), FONT_NAME, "0.002", 0, 0, "0.002", 0, 0, FONT_MATRIX),
                cidPrivate(500, 100)));
        cff.fds.add(new Fd(dict(cff.sid("TestCID-One"), FONT_NAME), cidPrivate(777, 0)));
        return cff;
    }

    // ------------------------------------------------------------ OpenType

    /** An {@code OTTO} font of the given tables. */
    static byte[] otto(Map<String, byte[]> tables) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        write(out, "OTTO".getBytes(StandardCharsets.ISO_8859_1));
        write(out, bytes(tables.size() >> 8, tables.size(), 0, 0, 0, 0, 0, 0));
        int offset = 12 + 16 * tables.size();
        for (Map.Entry<String, byte[]> table : tables.entrySet()) {
            write(out, table.getKey().getBytes(StandardCharsets.ISO_8859_1));
            int length = table.getValue().length;
            write(out, bytes(0, 0, 0, 0, offset >>> 24, offset >>> 16, offset >>> 8, offset,
                    length >>> 24, length >>> 16, length >>> 8, length));
            offset += (length + 3) & ~3;
        }
        for (byte[] table : tables.values()) {
            write(out, table);
            write(out, new byte[((table.length + 3) & ~3) - table.length]);
        }
        return out.toByteArray();
    }

    /** {@code head}, {@code hhea}, {@code maxp} and {@code hmtx} for {@code count} glyphs. */
    static Map<String, byte[]> metricTables(int count) {
        Map<String, byte[]> tables = new LinkedHashMap<String, byte[]>();
        ByteBuffer head = ByteBuffer.allocate(54);
        head.putInt(0x00010000).putInt(0x00010000).putInt(0).putInt(0x5F0F3CF5).putShort((short) 0)
                .putShort((short) 2048).putLong(0).putLong(0).putShort((short) -50).putShort((short) -250)
                .putShort((short) 1050).putShort((short) 900).putShort((short) 0).putShort((short) 8)
                .putShort((short) 2).putShort((short) 0).putShort((short) 0);
        tables.put("head", head.array());
        ByteBuffer hhea = ByteBuffer.allocate(36);
        hhea.putInt(0x00010000).putShort((short) 800).putShort((short) -200).putShort((short) 0)
                .putShort((short) 1500).putShort((short) 0).putShort((short) 0).putShort((short) 1000)
                .putShort((short) 1).putShort((short) 0).putShort((short) 0).putLong(0).putShort((short) 0)
                .putShort((short) count);
        tables.put("hhea", hhea.array());
        ByteBuffer maxp = ByteBuffer.allocate(6);
        maxp.putInt(0x00005000).putShort((short) count);
        tables.put("maxp", maxp.array());
        ByteBuffer hmtx = ByteBuffer.allocate(4 * count);
        for (int gid = 0; gid < count; gid++) {
            hmtx.putShort((short) (1000 + gid * 7)).putShort((short) 0);
        }
        tables.put("hmtx", hmtx.array());
        return tables;
    }

    // ------------------------------------------------------------ PDF fonts

    static COSStream fontFile3(byte[] bytes, String subtype) throws java.io.IOException {
        COSStream stream = GenPdfFont.stream(bytes, true);
        if (subtype != null) {
            stream.setItem(COSName.SUBTYPE, COSName.getPDFName(subtype));
        }
        return stream;
    }

    static COSDictionary descriptor(String key, Object fontFile, Object bbox) {
        return GenPdfFont.dict("Type", "/FontDescriptor", "FontName", "/TestCFF", "Flags", 32,
                "FontBBox", bbox, "Ascent", 800, "Descent", -200, "CapHeight", 700, key, fontFile);
    }

    static final Object ZERO_BOX = new Object[] {0, 0, 0, 0};

    static COSDictionary type1C(byte[] program, Object bbox, Object... more) throws java.io.IOException {
        Object[] all = new Object[more.length + 2];
        all[0] = "FontDescriptor";
        all[1] = descriptor("FontFile3", fontFile3(program, "Type1C"), bbox);
        System.arraycopy(more, 0, all, 2, more.length);
        return GenPdfFont.font("Type1", "TestCFF", all);
    }

    static COSDictionary cidType0(byte[] program, Object bbox, Object... more) throws java.io.IOException {
        COSDictionary descriptor = descriptor("FontFile3", fontFile3(program, "CIDFontType0C"), bbox);
        Object[] all = new Object[more.length + 2];
        all[0] = "DW";
        all[1] = 0;
        System.arraycopy(more, 0, all, 2, more.length);
        return GenPdfFont.cidFont("CIDFontType0", "TestCID", "Identity", null, descriptor, all);
    }

    static COSDictionary cidType2(byte[] program, Object... more) throws java.io.IOException {
        COSDictionary descriptor = descriptor("FontFile3", fontFile3(program, "OpenType"), ZERO_BOX);
        Object[] all = new Object[more.length + 2];
        all[0] = "DW";
        all[1] = 0;
        System.arraycopy(more, 0, all, 2, more.length);
        return GenPdfFont.cidFont("CIDFontType2", "TestCID", "Identity", null, descriptor, all);
    }

    static COSDictionary type0(COSDictionary descendant, Object... more) {
        return GenPdfFont.type0("TestCID-Identity-H", "/Identity-H", descendant, more);
    }

    static COSStream spaceAt(String hex) throws java.io.IOException {
        return GenPdfFont.toUnicode("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n"
                + "1 beginbfchar\n<" + hex + "> <0020>\nendbfchar\n");
    }

    static List<COSDictionary> fonts() throws Exception {
        List<COSDictionary> list = new ArrayList<COSDictionary>();
        // 0: charset format 0 with custom strings, encoding format 0, the font's box.
        List<String> names = latinNames();
        names.add("Zcustom1");
        names.add("Zcustom2");
        Cff custom = type1Keyed(names);
        custom.charset = charset0(custom, names);
        custom.encoding = encoding0(names);
        byte[] customBytes = custom.build();
        list.add(type1C(customBytes, ZERO_BOX));
        // 1: charset format 1, encoding format 1 with supplements, a sheared matrix, the descriptor's box.
        List<String> latin = latinNames();
        Cff ranges = type1Keyed(latin);
        ranges.charset = charsetRanges(1, 1, 2, 34, 25);
        ByteArrayOutputStream encoding1 = new ByteArrayOutputStream();
        write(encoding1, bytes(0x81, 2, 32, 2, 65, 25));
        supplement(encoding1, 160, 1, 97, 34, 66, 36, 250, 999);
        ranges.encoding = encoding1.toByteArray();
        ranges.top = concat(ranges.top, dict("0.002", 0, "0.0005", "0.002", 3, 0, FONT_MATRIX));
        list.add(type1C(ranges.build(), new Object[] {-10, -20, 900, 800}));
        // 2: charset format 2, no Encoding entry (Standard), a four-number matrix, no box anywhere.
        Cff format2 = type1Keyed(latin);
        format2.charset = charsetRanges(2, 1, 2, 34, 25);
        format2.top = dict("0.001", 0, 0, "0.001", FONT_MATRIX);
        list.add(type1C(format2.build(), ZERO_BOX));
        // 3: the ISOAdobe charset (no entry) with the Expert encoding.
        Cff isoAdobe = type1Keyed(latin);
        isoAdobe.encodingId = 1;
        list.add(type1C(isoAdobe.build(), ZERO_BOX));
        // 4: the Expert charset (1) with a custom encoding of codes 32...
        Cff expert = type1Keyed(latin);
        expert.charsetId = 1;
        ByteArrayOutputStream codes = new ByteArrayOutputStream();
        codes.write(0);
        codes.write(latin.size() - 1);
        for (int gid = 1; gid < latin.size(); gid++) {
            codes.write(31 + gid);
        }
        expert.encoding = codes.toByteArray();
        list.add(type1C(expert.build(), ZERO_BOX));
        // 5: the ExpertSubset charset (2), Encoding 0 written, an explicit real box.
        Cff subset = type1Keyed(latin);
        subset.charsetId = 2;
        subset.encodingId = 0;
        subset.top = dict("-12.5", "-300.25", "1000.5", "9.5E2", FONT_BBOX);
        list.add(type1C(subset.build(), ZERO_BOX));
        // 6: the PDF's encoding over the built-in one.
        list.add(type1C(customBytes, ZERO_BOX, "Encoding", "/WinAnsiEncoding"));
        list.add(type1C(customBytes, ZERO_BOX, "Encoding",
                GenPdfFont.dict("Differences", new Object[] {65, "/B", "/Zcustom1", "/zzz", "/space"})));
        // 8: no space glyph (getStringWidth's IllegalArgumentException); local subrs past 1240 (bias 1131).
        List<String> noSpace = latinNames();
        noSpace.remove("space");
        Cff withoutSpace = type1Keyed(noSpace);
        withoutSpace.charset = charset0(withoutSpace, noSpace);
        withoutSpace.encoding = encoding0(noSpace);
        List<byte[]> manySubrs = new ArrayList<byte[]>();
        for (int i = 0; i < 1300; i++) {
            manySubrs.add(t2(i, "return"));
        }
        withoutSpace.priv = new Priv(dict(400, DEFAULT_WIDTH), manySubrs);
        list.add(type1C(withoutSpace.build(), ZERO_BOX));
        // 9: a space glyph that throws (getSpaceWidth's catch).
        Cff badSpace = type1Keyed(names);
        badSpace.charStrings.set(1, POOL[14]);
        badSpace.charset = charset0(badSpace, names);
        badSpace.encoding = encoding0(names);
        badSpace.priv = new Priv(new byte[0], new ArrayList<byte[]>());
        list.add(type1C(badSpace.build(), ZERO_BOX));
        // 10: the same program inside an OTTO wrapper.
        Map<String, byte[]> cffOnly = new LinkedHashMap<String, byte[]>();
        cffOnly.put("CFF ", customBytes);
        list.add(type1C(otto(cffOnly), ZERO_BOX));
        // 11: OTTO without a CFF table; a TrueType tag; a collection tag.
        Map<String, byte[]> noCff = new LinkedHashMap<String, byte[]>();
        noCff.put("head", new byte[54]);
        list.add(type1C(otto(noCff), ZERO_BOX));
        list.add(type1C(concat(bytes(0, 1, 0, 0), customBytes), ZERO_BOX));
        list.add(type1C(concat("ttcf".getBytes(StandardCharsets.ISO_8859_1), customBytes), ZERO_BOX));
        // 14: empty, truncated, not CFF at all.
        list.add(type1C(new byte[0], ZERO_BOX));
        list.add(type1C(Arrays.copyOf(customBytes, customBytes.length / 2), ZERO_BOX));
        list.add(type1C("%!PS-AdobeFont-1.0: Test\n".getBytes(StandardCharsets.ISO_8859_1), ZERO_BOX));
        // 17: no Private, synthetic, no CharStrings, a bad encoding format (IOExceptions: damaged).
        Cff noPrivate = type1Keyed(latin);
        noPrivate.priv = null;
        list.add(type1C(noPrivate.build(), ZERO_BOX));
        Cff synthetic = type1Keyed(latin);
        synthetic.top = dict(0, SYNTHETIC_BASE);
        list.add(type1C(synthetic.build(), ZERO_BOX));
        Cff noCharStrings = type1Keyed(latin);
        noCharStrings.charStringsEntry = false;
        list.add(type1C(noCharStrings.build(), ZERO_BOX));
        Cff badEncoding = type1Keyed(latin);
        badEncoding.encoding = bytes(2, 0);
        list.add(type1C(badEncoding.build(), ZERO_BOX));
        // 21: an illegal real nibble (IllegalArgumentException: runtime); a CID program (damaged).
        Cff badReal = type1Keyed(latin);
        badReal.top = concat(bytes(30, 0x1d, 0xff), bytes(FONT_BBOX));
        list.add(type1C(badReal.build(), ZERO_BOX));
        Cff cidProgram = twoFds(cidKeyed(40));
        cidProgram.fdSelect = fdSelect3(40, 0, 0, 10, 1);
        cidProgram.charset = doubledCids(40);
        byte[] cidBytes = cidProgram.build();
        list.add(type1C(cidBytes, ZERO_BOX));
        // 23: a Type 1-keyed program whose nominal width is real and whose default is absent.
        Cff realWidths = type1Keyed(names);
        realWidths.charset = charset0(realWidths, names);
        realWidths.encoding = encoding0(names, 196, 391);
        realWidths.priv = new Priv(dict("10.5", NOMINAL_WIDTH), localSubrs());
        list.add(type1C(realWidths.build(), ZERO_BOX));

        // ---- Type 0 over CIDFontType0.
        // 24: FDSelect 3, charset format 0 (CID 2 * GID), FD 0's matrix, the space at CID 32 (FD 1).
        list.add(type0(cidType0(cidBytes, ZERO_BOX)));
        // 25: FDSelect 0, charset format 1, a top matrix concatenated with FD 0's, the space at CID 36.
        Cff format0 = twoFds(cidKeyed(40));
        ByteArrayOutputStream select0 = new ByteArrayOutputStream();
        select0.write(0);
        for (int gid = 0; gid < 40; gid++) {
            select0.write(gid % 2);
        }
        format0.fdSelect = select0.toByteArray();
        format0.charset = charsetRanges(1, 1, 9, 30, 28);
        format0.top = concat(format0.top, dict("0.001", 0, "0.0002", "0.001", 5, 0, FONT_MATRIX));
        byte[] format0Bytes = format0.build();
        list.add(type0(cidType0(format0Bytes, new Object[] {-1, -2, 3, 4}), "ToUnicode", spaceAt("0024")));
        list.add(type0(cidType0(format0Bytes, ZERO_BOX), "ToUnicode", spaceAt("0025")));
        // 27: charset format 2 (CIDs 100...): CID 32 is GID 0.
        Cff cidFormat2 = twoFds(cidKeyed(40));
        cidFormat2.fdSelect = fdSelect3(40, 0, 1);
        cidFormat2.charset = charsetRanges(2, 100, 38);
        byte[] cidFormat2Bytes = cidFormat2.build();
        list.add(type0(cidType0(cidFormat2Bytes, ZERO_BOX)));
        list.add(type0(cidType0(cidFormat2Bytes, ZERO_BOX), "ToUnicode", spaceAt("0066")));
        // 29: no charset (CID = GID), 40 glyphs and exactly 32 (CID 32 past the end).
        Cff empty40 = twoFds(cidKeyed(40));
        empty40.fdSelect = fdSelect3(40, 0, 1, 20, 0);
        list.add(type0(cidType0(empty40.build(), ZERO_BOX)));
        Cff empty32 = twoFds(cidKeyed(32));
        empty32.fdSelect = fdSelect3(32, 0, 0);
        list.add(type0(cidType0(empty32.build(), ZERO_BOX)));
        // 31: '%' first (damaged), truncated (damaged), a Type 1-keyed program (GID = CID).
        list.add(type0(cidType0("%!PS-Adobe-3.0 Resource-CIDFont\n".getBytes(StandardCharsets.ISO_8859_1),
                ZERO_BOX)));
        list.add(type0(cidType0(Arrays.copyOf(cidBytes, cidBytes.length - 40), ZERO_BOX)));
        list.add(type0(cidType0(customBytes, ZERO_BOX)));
        list.add(type0(cidType0(customBytes, ZERO_BOX), "ToUnicode", spaceAt("0005")));
        // 35: FD 1 without a Private DICT (widths 1000 / 0 there); no FD with one (damaged).
        Cff halfPrivate = cidKeyed(40);
        halfPrivate.fds.add(new Fd(dict(halfPrivate.sid("A0"), FONT_NAME), cidPrivate(600, 10)));
        halfPrivate.fds.add(new Fd(dict(halfPrivate.sid("A1"), FONT_NAME), null));
        halfPrivate.fdSelect = fdSelect3(40, 0, 0, 30, 1);
        list.add(type0(cidType0(halfPrivate.build(), ZERO_BOX)));
        Cff noFdPrivate = cidKeyed(40);
        noFdPrivate.fds.add(new Fd(dict(noFdPrivate.sid("A0"), FONT_NAME), null));
        noFdPrivate.fdSelect = fdSelect3(40, 0, 0);
        list.add(type0(cidType0(noFdPrivate.build(), ZERO_BOX)));
        // 37: an FDSelect index past the FDs; FDSelect format 5 (IllegalArgumentException: runtime).
        Cff pastFds = twoFds(cidKeyed(40));
        pastFds.fdSelect = fdSelect3(40, 0, 7);
        list.add(type0(cidType0(pastFds.build(), ZERO_BOX)));
        Cff badSelect = twoFds(cidKeyed(40));
        badSelect.fdSelect = bytes(5, 0, 0);
        byte[] badSelectBytes = badSelect.build();
        list.add(type0(cidType0(badSelectBytes, ZERO_BOX)));
        // 39: no FontBBox in the descriptor (NullPointerException), a CIDToGIDMap stream, a matrix
        // that is not six numbers.
        Cff fiveMatrix = twoFds(cidKeyed(40));
        fiveMatrix.fdSelect = fdSelect3(40, 0, 0);
        fiveMatrix.top = concat(fiveMatrix.top, dict(1, 2, 3, 4, 5, FONT_MATRIX));
        list.add(type0(cidType0(fiveMatrix.build(), null, "CIDToGIDMap",
                GenPdfFont.stream(bytes(0, 1, 0, 2, 0, 3), false))));
        list.add(type0(cidType0(cidBytes, ZERO_BOX, "CIDToGIDMap", "/Identity")));

        // ---- Type 0 over CIDFontType2 with OpenType CFF programs.
        // 41: only a CFF table (IOException: no head, damaged); a CFF table that throws (runtime).
        Map<String, byte[]> cidOnly = new LinkedHashMap<String, byte[]>();
        cidOnly.put("CFF ", cidBytes);
        list.add(type0(cidType2(otto(cidOnly))));
        Map<String, byte[]> badOnly = new LinkedHashMap<String, byte[]>();
        badOnly.put("CFF ", badSelectBytes);
        list.add(type0(cidType2(otto(badOnly))));
        // 43: a complete OpenType CFF font: embedded, widths from hmtx.
        Map<String, byte[]> complete = metricTables(40);
        complete.put("CFF ", cidBytes);
        list.add(type0(cidType2(otto(complete))));
        Map<String, byte[]> completeBad = metricTables(40);
        completeBad.put("CFF ", Arrays.copyOf(cidBytes, 30));
        list.add(type0(cidType2(otto(completeBad))));
        return list;
    }
}
