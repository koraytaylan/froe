import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.TreeMap;
import java.util.TreeSet;

import org.apache.fontbox.cmap.CMap;
import org.apache.fontbox.cmap.CMapParser;
import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.pdmodel.font.encoding.DictionaryEncoding;
import org.apache.pdfbox.pdmodel.font.encoding.Encoding;
import org.apache.pdfbox.pdmodel.font.encoding.GlyphList;

/**
 * Writes the vectors crates/froe/tests/fixtures/tika/pdf-font-data/ holds, by running the
 * image's own FontBox/PDFBox 2.0.35 classes (README.md there describes each file):
 *
 *   predefined.txt  CMapManager.getPredefinedCMap for every cmap resource and a few other
 *                   names, with samples through readCode, toCID and toUnicode;
 *   parse.txt       CMapParser.parse of hand-written tricky CMaps and fuzzed ones (fixed seed),
 *                   with the full parsed state and samples;
 *   glyphs.txt      GlyphList.toUnicode of the Adobe list, LegacyPDFStreamEngine's list and
 *                   the Zapf Dingbats list for every listed name and tricky ones;
 *   encodings.txt   the code/name maps of the built-in encodings, Type1Encoding of the 14
 *                   AFMs, and DictionaryEncodings built from small COS dictionaries;
 *   unicode.txt     Character.digit/getDirectionality/getType and NFKC for sampled units.
 *
 * Run: java --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED -cp $CP PdfFontDataVectors.java <out>
 */
public class PdfFontDataVectors {
    static final Random RANDOM = new Random(20261209L);

    public static void main(String[] args) throws Exception {
        Path out = Path.of(args[0]);
        Files.createDirectories(out);
        try (PrintWriter w = writer(out.resolve("predefined.txt"))) { predefined(w); }
        try (PrintWriter w = writer(out.resolve("parse.txt"))) { parses(w); }
        try (PrintWriter w = writer(out.resolve("glyphs.txt"))) { glyphs(w); }
        try (PrintWriter w = writer(out.resolve("encodings.txt"))) { encodings(w); }
        try (PrintWriter w = writer(out.resolve("unicode.txt"))) { unicode(w); }
    }

    static PrintWriter writer(Path path) throws IOException {
        return new PrintWriter(Files.newBufferedWriter(path, StandardCharsets.UTF_8));
    }

    static String hex(byte[] bytes) {
        StringBuilder b = new StringBuilder();
        for (byte x : bytes) b.append(String.format("%02X", x & 0xFF));
        return b.toString();
    }

    /**
     * A string as "-" (null) or "=" + its UTF-16 units: printable ASCII other than a backslash
     * as itself, anything else as backslash, u and four hex digits.
     */
    static String units(String s) {
        if (s == null) return "-";
        StringBuilder b = new StringBuilder("=");
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c > 0x20 && c < 0x7F && c != '\\') b.append(c);
            else b.append(String.format("\\u%04X", (int) c));
        }
        return b.toString();
    }

    static String error(Throwable e) {
        if (e instanceof IOException) {
            return "error Io " + units(String.valueOf(e.getMessage()).replaceAll("@[0-9a-f]+", "@?"));
        }
        return "error Runtime " + e.getClass().getName();
    }

    static Object field(Object target, String name) throws Exception {
        Field field = target.getClass().getDeclaredField(name);
        field.setAccessible(true);
        return field.get(target);
    }

    // ---------------------------------------------------------------- CMaps

    static void props(PrintWriter w, CMap cmap) throws Exception {
        w.println("props " + cmap.getWMode() + " " + units(cmap.getName()) + " " + units(cmap.getVersion()) + " "
            + cmap.getType() + " " + units(cmap.getRegistry()) + " " + units(cmap.getOrdering()) + " "
            + cmap.getSupplement() + " " + cmap.getSpaceMapping() + " " + cmap.hasCIDMappings() + " "
            + cmap.hasUnicodeMappings() + " " + field(cmap, "minCodeLength") + " " + field(cmap, "maxCodeLength"));
    }

    @SuppressWarnings("unchecked")
    static void dump(PrintWriter w, CMap cmap) throws Exception {
        for (Object range : (List<Object>) field(cmap, "codespaceRanges")) {
            int[] start = (int[]) field(range, "start");
            int[] end = (int[]) field(range, "end");
            byte[] s = new byte[start.length], e = new byte[end.length];
            for (int i = 0; i < s.length; i++) { s[i] = (byte) start[i]; e[i] = (byte) end[i]; }
            w.println("cs " + (s.length == 0 ? "-" : hex(s)) + " " + (e.length == 0 ? "-" : hex(e)));
        }
        for (Map.Entry<Integer, String> e : new TreeMap<>((Map<Integer, String>) field(cmap, "charToUnicode")).entrySet()) {
            w.println("u " + e.getKey() + " " + units(e.getValue()));
        }
        for (Map.Entry<Integer, Integer> e : new TreeMap<>((Map<Integer, Integer>) field(cmap, "codeToCid")).entrySet()) {
            w.println("c " + e.getKey() + " " + e.getValue());
        }
        for (Object range : (List<Object>) field(cmap, "codeToCidRanges")) {
            w.println("r " + (int) (Character) field(range, "from") + " " + (int) (Character) field(range, "to") + " "
                + field(range, "cid"));
        }
    }

    @SuppressWarnings("unchecked")
    static int size(CMap cmap) throws Exception {
        return ((Map<?, ?>) field(cmap, "charToUnicode")).size() + ((Map<?, ?>) field(cmap, "codeToCid")).size();
    }

    @SuppressWarnings("unchecked")
    static void samples(PrintWriter w, CMap cmap, int count) throws Exception {
        TreeSet<Integer> codes = new TreeSet<>();
        List<Integer> unicodeKeys = new ArrayList<>(((Map<Integer, String>) field(cmap, "charToUnicode")).keySet());
        List<Integer> cidKeys = new ArrayList<>(((Map<Integer, Integer>) field(cmap, "codeToCid")).keySet());
        unicodeKeys.sort(null);
        cidKeys.sort(null);
        for (int i = 0; i < count / 4 && !unicodeKeys.isEmpty(); i++) codes.add(unicodeKeys.get(RANDOM.nextInt(unicodeKeys.size())));
        for (int i = 0; i < count / 4 && !cidKeys.isEmpty(); i++) codes.add(cidKeys.get(RANDOM.nextInt(cidKeys.size())));
        List<Object> ranges = (List<Object>) field(cmap, "codeToCidRanges");
        for (int i = 0; i < Math.min(ranges.size(), count / 8); i++) {
            Object range = ranges.get(RANDOM.nextInt(ranges.size()));
            int from = (Character) field(range, "from"), to = (Character) field(range, "to");
            codes.add(from); codes.add(to); codes.add(to + 1); codes.add(from - 1); codes.add(from + 0x10000);
        }
        for (int i = 0; i < count / 4; i++) codes.add(RANDOM.nextInt(0x10000));
        codes.add(0); codes.add(-1); codes.add(Integer.MAX_VALUE); codes.add(Integer.MIN_VALUE);
        for (int code : codes) {
            w.println("code " + code + " " + cmap.toCID(code) + " " + units(cmap.toUnicode(code)));
        }
        List<int[][]> codespace = new ArrayList<>();
        for (Object range : (List<Object>) field(cmap, "codespaceRanges")) {
            codespace.add(new int[][] {(int[]) field(range, "start"), (int[]) field(range, "end")});
        }
        for (int i = 0; i < count / 4; i++) {
            byte[] input = new byte[RANDOM.nextInt(7)];
            for (int j = 0; j < input.length; j++) {
                int choice = RANDOM.nextInt(4);
                if (choice < 2 && !codespace.isEmpty()) {
                    int[][] range = codespace.get(RANDOM.nextInt(codespace.size()));
                    int k = Math.min(j, Math.max(range[0].length - 1, 0));
                    if (range[0].length == 0) { input[j] = (byte) RANDOM.nextInt(256); continue; }
                    int lo = range[0][k], hi = range[1][k];
                    int value = choice == 0 ? (lo <= hi ? lo + RANDOM.nextInt(hi - lo + 1) : lo) : (RANDOM.nextBoolean() ? lo : hi);
                    input[j] = (byte) value;
                } else {
                    input[j] = (byte) RANDOM.nextInt(256);
                }
            }
            read(w, cmap, input);
        }
    }

    /** Reads codes off the input until it is exhausted (or 8 codes), as showText does. */
    static void read(PrintWriter w, CMap cmap, byte[] input) {
        ByteArrayInputStream in = new ByteArrayInputStream(input);
        StringBuilder line = new StringBuilder("read " + (input.length == 0 ? "-" : hex(input)));
        try {
            for (int n = 0; n < 8 && (n == 0 || in.available() > 0); n++) {
                int before = in.available();
                int code = cmap.readCode(in);
                line.append(" ").append(code).append(":").append(before - in.available());
            }
        } catch (Throwable e) {
            line.append(" !").append(e.getClass().getName());
        }
        w.println(line);
    }

    static void predefined(PrintWriter w) throws Exception {
        Class<?> manager = Class.forName("org.apache.pdfbox.pdmodel.font.CMapManager");
        Method get = manager.getDeclaredMethod("getPredefinedCMap", String.class);
        get.setAccessible(true);
        List<String> names = new ArrayList<>();
        try (java.util.jar.JarFile jar = new java.util.jar.JarFile("/a/org/apache/pdfbox/fontbox/2.0.35/fontbox-2.0.35.jar")) {
            jar.stream().map(e -> e.getName()).filter(n -> n.startsWith("org/apache/fontbox/cmap/") && n.length() > 24
                && n.indexOf('/', 24) < 0).sorted().forEach(n -> names.add(n.substring(24)));
        }
        names.add("NoSuchCMap");
        names.add("identity-h");
        names.add("Identity-H ");
        for (String name : names) {
            w.println("cmap " + units(name));
            try {
                CMap cmap = (CMap) get.invoke(null, name);
                props(w, cmap);
                samples(w, cmap, 200);
            } catch (java.lang.reflect.InvocationTargetException e) {
                w.println(error(e.getCause()));
            }
            w.println("end");
        }
    }

    static final String[] CASES = {
        // a typical ToUnicode
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n"
            + "/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n"
            + "3 beginbfchar\n<0003> <0020>\n<0011> <002E>\n<0024> <0041>\nendbfchar\n2 beginbfrange\n<0044> <0046> <0061>\n"
            + "<00FE> <0102> [<0041> <0042> <0043> <D835DC00> <00660069>]\nendbfrange\nendcmap CMapName currentdict /CMap defineresource pop end end",
        // carries
        "1 begincodespacerange <00> <FF> endcodespacerange 2 beginbfrange <FC> <FF> <00FE> <01> <05> <D7FE> endbfrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <00FE> <0103> <FFFE> endbfrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <FFFE> <FFFF> <0041> endbfrange",
        // values: odd lengths, surrogates, BOMs, empty, names
        "1 begincodespacerange <00> <FF> endcodespacerange 16 beginbfchar <01> <D800> <02> <DC00> <03> <FFFE> <04> <FEFF>"
            + " <05> <D83D> <06> <D83DDE00> <07> <D8000041> <08> <D80000> <09> <004100> <0A> <41> <0B> <E9> <0C> <>"
            + " <0D> /space <0E> <0020> <0F> <DC00D800> <10> <00410042004300> endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 3 beginbfrange <01> <03> <> <04> <06> [<> <0041> <42>] <07> <07> <0020> endbfrange",
        // arrays one short, too short, with non-strings
        "1 begincodespacerange <00> <FF> endcodespacerange 3 beginbfrange <01> <04> [<0041> <0042> <0043>] <10> <14> [<0041>] <20> <20> [] endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <01> <03> [<0041> 5 <0043>] endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <01> <03> [<0041> (]) <0043>] endbfrange",
        // end below start stops the block
        "1 begincodespacerange <00> <FF> endcodespacerange 3 beginbfrange <05> <01> <0041> <10> <11> <0042> endbfrange 1 beginbfchar <20> <0043> endbfchar",
        // the identity special case and its short-code failure
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0000> <FFFF> <0000> endbfrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <00> <FFFF> <0000> endbfrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <> <FFFF> <0000> endbfrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0000> <01FF> <0000> endbfrange",
        // codespaces
        "1 begincodespacerange <00> <FFFF> endcodespacerange",
        "1 begincodespacerange <01> <FFFF> endcodespacerange",
        "1 begincodespacerange <00> endcodespacerange",
        "1 begincodespacerange <00> 5 endcodespacerange",
        "1 begincodespacerange <00>",
        "2 begincodespacerange <> <> <00> <FF> endcodespacerange",
        "1 begincodespacerange <> <> endcodespacerange",
        "3 begincodespacerange <00> <80> <8140> <9FFC> <A0> <DF> endcodespacerange 1 begincidrange <8140> <817E> 633 endcidrange",
        "2 begincodespacerange <000000> <FFFFFF> <00000000> <7FFFFFFF> endcodespacerange 1 beginbfchar <010203> <0041> endbfchar",
        "1 begincodespacerange <0000000000> <FFFFFFFFFF> endcodespacerange 1 beginbfchar <0102030405> <0041> endbfchar",
        "1 begincodespacerange <00> <7F> endcodespacerange 1 begincodespacerange <8000> <FFFF> endcodespacerange",
        "2 begincodespacerange <00> <7F> endcodespacerange",
        "1 begincodespacerange <00> <FF> endbfchar",
        "1 beginbfchar <41> <0042> endbfchar",
        // CIDs
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 4 begincidrange <0000> <00FF> 0 <0100> <01FF> 256 <0300> <0300> 7 <0400> <03FF> 9 endcidrange"
            + " 2 begincidchar <0500> 99 <05> 98 endcidchar",
        "1 begincodespacerange <000000> <FFFFFF> endcodespacerange 1 begincidrange <000010> <000015> 100 endcidrange",
        "1 begincodespacerange <000000> <FFFFFF> endcodespacerange 1 begincidrange <0001FE> <000203> 100 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <10> <000012> 5 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 2.0 begincidrange <0000> <00FF> 0 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> <00FF> (x) endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> <00FF>",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <0000> 5 6 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidrange <> <0001> 6 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidchar <> 6 endcidchar",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidchar <0001> 6.5 endcidchar",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 2 begincidrange <0000> <0010> 0 <0011> <0020> 17 endcidrange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 2 begincidrange <0000> <0010> 2147483640 <0011> <0020> -2147483639 endcidrange",
        // usecmap
        "/Identity-H usecmap 1 beginbfchar <0041> <0042> endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 begincidrange <0000> <0005> 9 endcidrange /UniJIS-UCS2-H usecmap",
        "/NoSuchCMap usecmap",
        "/package.html usecmap",
        "/CMap.class usecmap",
        "/Identity-V usecmap 1 begincidrange <0100> <01FF> 0 endcidrange",
        // properties
        "/WMode 1 def /CMapName /Foo-Bar def /CMapVersion 3.002 def /CMapType 1 def /Registry (Adobe) def /Ordering (Japan1) def /Supplement 6 def",
        "/CMapVersion 10 def /CMapName (x) /WMode 1.5 /Supplement /x /Registry /y",
        "/CMapVersion (1.0) def /CMapName/A/CMapName/B",
        "/CMapVersion 12345678.5 /CMapType 2",
        "/CMapVersion 0.0001",
        "/CMapVersion 0.001",
        "/CMapVersion 1.",
        "/WMode 1 begincodespacerange <00> <FF> endcodespacerange",
        "/WMode",
        // tokens
        "%!PS-Adobe-3.0 Resource-CMap\n% comment with <> [ ] ( \n1 begincodespacerange <00> <FF> endcodespacerange % trailing",
        "<< /A << /B [1 2 (x)] >> /C 3 >> 1 begincodespacerange <00> <FF> endcodespacerange",
        "<< /A 1 (x) >> 1 begincodespacerange <00> <FF> endcodespacerange",
        "1 begincodespacerange <00> <FF> endcodespacerange > 1 beginbfchar <01> <0041> endbfchar",
        "1 begincodespacerange <0 0> < F\nF > endcodespacerange",
        "1 begincodespacerange <00> <F\tF> endcodespacerange",
        "1 begincodespacerange <0g> <FF> endcodespacerange",
        "1 begincodespacerange <0> <F> endcodespacerange",
        "1.2.3 begincodespacerange",
        "99999999999 begincodespacerange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> 5 endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> foo endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> [<0041>] endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01>",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar (x) <0041> endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <> <0041> endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 2 beginbfchar <01> <0041> endcidchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <01> endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <01> 5 <0041> endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange 5 <01> <0041> endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfrange <01> <02> null endbfrange",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> <0041> endbfchar endcmap 1 beginbfchar <02> <0042> endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> <0041> endbfchar 12",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> <0041> endbfchar\t2 beginbfchar\f<02> <0042>\0<03> <0043> endbfchar",
        "1begincodespacerange<00><FF>endcodespacerange 1beginbfchar<01><0041>endbfchar",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> <0041> endbfchar /Supplement 7",
        "1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <01> /a/b endbfchar",
        "[ [ [ (a) ] ] ] 1 begincodespacerange <00> <FF> endcodespacerange",
        "[ 1 begincodespacerange <00> <FF> endcodespacerange",
        "(unterminated",
        "",
        "   \n\t ",
        "1 begincodespacerange <" + "00".repeat(512) + "> <" + "FF".repeat(512) + "> endcodespacerange",
        "1 begincodespacerange <" + "00".repeat(513) + "> <FF> endcodespacerange",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0000> <0005> <0041> endbfrange 1 beginbfchar <0003> <0020> endbfchar",
    };

    static void parse(PrintWriter w, byte[] input, int full) throws Exception {
        w.println("case " + (input.length == 0 ? "-" : hex(input)));
        try {
            CMap cmap = new CMapParser().parse(new ByteArrayInputStream(input));
            props(w, cmap);
            if (size(cmap) <= full) dump(w, cmap); else w.println("partial");
            samples(w, cmap, 24);
        } catch (Throwable e) {
            w.println(error(e));
        }
        w.println("end");
    }

    static final String[] FUZZ_TOKENS = {"begincodespacerange", "endcodespacerange", "beginbfchar", "endbfchar",
        "beginbfrange", "endbfrange", "begincidrange", "endcidrange", "begincidchar", "endcidchar", "usecmap",
        "endcmap", "def", "/WMode", "/CMapName", "/Identity-H", "/space", "(Adobe)", "(])", "]", "[", ">>", "<<",
        "%c\n", "1", "2", "3", "0", "1.5", "/Registry", "/Supplement", "/CMapVersion", "/x", "<>", "\n", " ", "\t"};

    static String fuzzHex() {
        int length = RANDOM.nextInt(10) == 0 ? RANDOM.nextInt(5) : 1 + RANDOM.nextInt(2);
        StringBuilder b = new StringBuilder("<");
        for (int i = 0; i < length; i++) {
            int value = RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(256) : (RANDOM.nextBoolean() ? 0 : RANDOM.nextInt(4) + 0xFC);
            b.append(String.format("%02X", value));
        }
        if (RANDOM.nextInt(20) == 0) b.append('A');
        return b.append('>').toString();
    }

    static byte[] fuzz() {
        StringBuilder b = new StringBuilder();
        if (RANDOM.nextBoolean()) b.append("1 begincodespacerange <00> <FF> <0000> <FFFF> endcodespacerange\n");
        int tokens = 5 + RANDOM.nextInt(40);
        for (int i = 0; i < tokens; i++) {
            int choice = RANDOM.nextInt(10);
            if (choice < 4) b.append(fuzzHex());
            else if (choice < 5) b.append(RANDOM.nextInt(6));
            else if (choice < 6) b.append('[').append(fuzzHex()).append(' ').append(fuzzHex()).append(']');
            else b.append(FUZZ_TOKENS[RANDOM.nextInt(FUZZ_TOKENS.length)]);
            b.append(RANDOM.nextInt(8) == 0 ? "" : " ");
        }
        return b.toString().getBytes(StandardCharsets.ISO_8859_1);
    }

    static void parses(PrintWriter w) throws Exception {
        for (String text : CASES) parse(w, text.getBytes(StandardCharsets.ISO_8859_1), 3000);
        for (int i = 0; i < 500; i++) parse(w, fuzz(), 3000);
        byte[] base = CASES[0].getBytes(StandardCharsets.ISO_8859_1);
        for (int i = 0; i < 200; i++) {
            byte[] mutated = base.clone();
            int edits = 1 + RANDOM.nextInt(4);
            for (int j = 0; j < edits; j++) mutated[RANDOM.nextInt(mutated.length)] = (byte) " <>[]()/%0123456789ABFabf\n"
                .charAt(RANDOM.nextInt(26));
            parse(w, mutated, 3000);
        }
    }

    // ---------------------------------------------------------------- glyph lists

    @SuppressWarnings("unchecked")
    static Map<String, String> names(GlyphList list) throws Exception {
        return (Map<String, String>) field(list, "nameToUnicode");
    }

    static String name(String name) {
        return name.matches("[A-Za-z0-9._-]+") ? name : "?" + units(name);
    }

    static void glyphs(PrintWriter w) throws Exception {
        Class<?> engine = Class.forName("org.apache.pdfbox.text.LegacyPDFStreamEngine");
        Field field = engine.getDeclaredField("GLYPHLIST");
        field.setAccessible(true);
        GlyphList text = (GlyphList) field.get(null);
        GlyphList[] lists = {GlyphList.getAdobeGlyphList(), text, GlyphList.getZapfDingbats()};
        for (int i = 0; i < 3; i++) w.println("size " + i + " " + names(lists[i]).size());
        TreeSet<String> all = new TreeSet<>(names(text).keySet());
        all.addAll(names(lists[2]).keySet());
        for (String n : all) {
            w.println("all " + name(n) + " " + units(text.toUnicode(n)) + " " + units(lists[2].toUnicode(n)));
        }
        List<String> tricky = new ArrayList<>(List.of("", ".", ".notdef", "a.sc", "a..b", ".a", "A.", "uni0041",
            "uni004", "uni00410", "uniD7FF", "uniD800", "uniDFFF", "uniE000", "uniFFFF", "uni0000", "unifb01",
            "uni-041", "uni+041", "uni-FFF", "uni--41", "uni+-41", "u0041", "u+041", "u-041", "u00e9", "uD800",
            "u1F600", "uni1F600", "uniXYZW", "uni004G", "u004G", "uni٠٠٤١", "uni００４Ａ",
            "uｆｆｆｆ", "uni𝟎01", "uni00e9.alt", "uniD800.alt", "f_i", "ff",
            "a.b.c", "Euro.sc", "uni0041.sc.ss01", "u0041.", "uni004.1", "g123", "cid00123", "A_B", "é",
            "uni०१२३", "uniᵼE", "uni²000", "uni 041", "uni0 41", "uni\u0000041"));
        for (int i = 0; i < 300; i++) {
            StringBuilder b = new StringBuilder();
            String alphabet = "uni0123456789ABCDEFabcdef.+-_٠Ａ";
            int length = 1 + RANDOM.nextInt(9);
            if (RANDOM.nextBoolean()) b.append(RANDOM.nextBoolean() ? "uni" : "u");
            while (b.length() < length) b.append(alphabet.charAt(RANDOM.nextInt(alphabet.length())));
            tricky.add(b.toString());
        }
        for (String n : tricky) {
            w.println("name " + units(n) + " " + units(lists[0].toUnicode(n)) + " " + units(text.toUnicode(n)) + " "
                + units(lists[2].toUnicode(n)));
        }
    }

    // ---------------------------------------------------------------- encodings

    static void encoding(PrintWriter w, String label, Encoding encoding) {
        w.println("encoding " + label + " " + units(encoding.getEncodingName()));
        for (Map.Entry<Integer, String> e : new TreeMap<>(encoding.getCodeToNameMap()).entrySet()) {
            w.println("n " + e.getKey() + " " + e.getValue());
        }
        for (Map.Entry<String, Integer> e : new TreeMap<>(encoding.getNameToCodeMap()).entrySet()) {
            w.println("i " + e.getKey() + " " + e.getValue());
        }
        w.println("end");
    }

    /** A DictionaryEncoding case: "dict <constructor> <BaseEncoding or -> <Differences items or ->". */
    static final String[][] DICTIONARIES = {
        {"type3", "-", "-"}, {"type3", "WinAnsiEncoding", "-"}, {"type3", "Bogus", "65 /a /b"},
        {"type3", "-", "32 /space 65 /A /B /C 1000 /x -3 /y"},
        {"nonsymbolic", "-", "-"}, {"nonsymbolic", "MacRomanEncoding", "39 /quotesingle 96 /grave"},
        {"nonsymbolic", "SymbolEncoding", "65 /Alpha"}, {"nonsymbolic", "MacExpertEncoding", "65 /A 65 /B /A"},
        {"nonsymbolic", "StandardEncoding", "/x 65 /space /space (s) 66 null /y"},
        {"symbolic-Symbol", "-", "65 /A"}, {"symbolic-ZapfDingbats", "WinAnsiEncoding", "128 /Euro /a 300 /b"},
        {"symbolic-none", "-", "65 /A"}, {"nonsymbolic", "-", "2147483647 /a /b"},
        {"nonsymbolic", "WinAnsiEncoding", "32 /bullet 149 /space 160 /space"},
    };

    static void encodings(PrintWriter w) throws Exception {
        String[] names = {"StandardEncoding", "WinAnsiEncoding", "MacRomanEncoding", "MacOSRomanEncoding",
            "MacExpertEncoding", "SymbolEncoding", "ZapfDingbatsEncoding"};
        for (String n : names) {
            Class<?> type = Class.forName("org.apache.pdfbox.pdmodel.font.encoding." + n);
            encoding(w, n, (Encoding) type.getField("INSTANCE").get(null));
        }
        for (String font : new String[] {"Courier", "Helvetica-Bold", "Symbol", "Times-Roman", "ZapfDingbats"}) {
            try (java.io.InputStream in = org.apache.pdfbox.pdmodel.font.PDType1Font.class
                    .getResourceAsStream("/org/apache/pdfbox/resources/afm/" + font + ".afm")) {
                encoding(w, "Type1-" + font, new org.apache.pdfbox.pdmodel.font.encoding.Type1Encoding(
                    new org.apache.fontbox.afm.AFMParser(in).parse(true)));
            }
        }
        for (String[] spec : DICTIONARIES) {
            COSDictionary dictionary = new COSDictionary();
            if (!spec[1].equals("-")) dictionary.setItem(COSName.BASE_ENCODING, COSName.getPDFName(spec[1]));
            if (!spec[2].equals("-")) {
                COSArray array = new COSArray();
                for (String item : spec[2].split(" ")) {
                    if (item.startsWith("/")) array.add(COSName.getPDFName(item.substring(1)));
                    else if (item.startsWith("(")) array.add(new COSString(item.substring(1, item.length() - 1)));
                    else if (item.equals("null")) array.add(org.apache.pdfbox.cos.COSNull.NULL);
                    else array.add(COSInteger.get(Long.parseLong(item)));
                }
                dictionary.setItem(COSName.DIFFERENCES, array);
            }
            String label = "dict " + spec[0] + " " + spec[1] + " " + spec[2].replace(' ', ',');
            try {
                DictionaryEncoding encoding;
                if (spec[0].equals("type3")) encoding = new DictionaryEncoding(dictionary);
                else if (spec[0].equals("nonsymbolic")) encoding = new DictionaryEncoding(dictionary, true, null);
                else if (spec[0].equals("symbolic-none")) encoding = new DictionaryEncoding(dictionary, false, null);
                else {
                    Class<?> type = Class.forName("org.apache.pdfbox.pdmodel.font.encoding." + spec[0].substring(9) + "Encoding");
                    encoding = new DictionaryEncoding(dictionary, false, (Encoding) type.getField("INSTANCE").get(null));
                }
                encoding(w, label.replace(' ', '|'), encoding);
                w.println("differences " + new TreeMap<>(encoding.getDifferences()));
            } catch (Throwable e) {
                w.println("encoding " + label.replace(' ', '|') + " !" + e.getClass().getName());
                w.println("end");
            }
        }
    }

    // ---------------------------------------------------------------- unicode

    static void unicode(PrintWriter w) throws Exception {
        Class<?> props = Class.forName("jdk.internal.icu.impl.UBiDiProps");
        Object instance = props.getField("INSTANCE").get(null);
        Method getClass = props.getMethod("getClass", int.class);
        int[] icuToJava = {0, 1, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 15, 2, 16, 17, 18, 8, 9, 21, 19, 20, 22};
        TreeSet<Integer> points = new TreeSet<>();
        for (int c = 0; c < 0x800; c++) points.add(c);
        for (int c = 0xFB00; c <= 0xFF00; c++) points.add(c);
        for (int i = 0; i < 6000; i++) points.add(RANDOM.nextInt(0x110000));
        for (int i = 0; i < 4000; i++) points.add(RANDOM.nextInt(0x10000));
        for (int cp : points) {
            int digit = cp <= 0xFFFF ? Character.digit((char) cp, 16) : -1;
            int type = cp <= 0xFFFF ? Character.getType((char) cp) : -1;
            boolean diacritic = type == Character.NON_SPACING_MARK || type == Character.MODIFIER_SYMBOL
                || type == Character.MODIFIER_LETTER;
            String nfkc = cp <= 0xFFFF && !Character.isSurrogate((char) cp)
                ? units(java.text.Normalizer.normalize(String.valueOf((char) cp), java.text.Normalizer.Form.NFKC)) : "-";
            w.println(String.format("%X %d %d %d %b %s", cp, digit, Character.getDirectionality(cp),
                icuToJava[(Integer) getClass.invoke(instance, cp)], diacritic, nfkc));
        }
    }
}
