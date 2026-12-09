import java.io.*;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.text.Bidi;
import java.util.*;
import org.apache.pdfbox.text.PDFTextStripper;
import org.apache.pdfbox.text.TextPosition;
import org.apache.pdfbox.util.Matrix;

/**
 * The bidi data and vectors froe's port of java.text.Bidi (JDK 21's ICU-derived
 * BidiBase), PDFTextStripper.handleDirection and
 * TextPosition.getVisuallyOrderedUnicode is checked against, from the image's
 * JVM and PDFBox 2.0.35.
 *
 * Usage:
 *   java --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED -cp <pdfbox> \
 *       PdfBidiVectors.java tables <tables.rs>
 *   java -cp <pdfbox> PdfBidiVectors.java vectors <out>
 *
 * "tables" writes the Rust tables: UBiDiProps.getClass (ICU's
 * UCharacterDirection numbers), getPairedBracketType and getPairedBracket,
 * Character.isMirrored, and PDFBox's MIRRORING_CHAR_MAP (BidiMirroring.txt,
 * parsed as PDFTextStripper.parseBidiFile does).
 *
 * "vectors" writes "POOL <code points>" lines (the random alphabet, one pool
 * per line, hex), then one line per string:
 *   <set> <UTF-16 units> <base level> <mixed> <levels> <runs> <handleDirection> <visual>
 * units, levels (two hex digits each) and outputs as hex, runs as
 * start:limit:level joined by ",", "-" for an empty field. Set "R" holds
 * 50000 strings from java.util.Random(20261209): length 1 + nextInt(n) with
 * n = 40 when nextInt(10) == 0 else 10, each code point
 * pool[nextInt(pools)][nextInt(size)]. Set "C" holds every string of one to
 * three code points over the first code point of each pool and the crafted
 * list below, in order.
 */
public class PdfBidiVectors {
    static final int[][] POOLS = {
        {0x61, 0x5A, 0xE9, 0x4E2D, 0x1D400, 0x200E},                 // L
        {0x5D0, 0x5D1, 0x7C0, 0xFB1D, 0x10800, 0x200F},               // R
        {0x627, 0x644, 0xFE8D, 0x710, 0x61C},                         // AL
        {0x31, 0x32, 0xB2, 0x6F1},                                    // EN
        {0x2B, 0x2D},                                                 // ES
        {0x23, 0x24, 0x25, 0xB0},                                     // ET
        {0x661, 0x662, 0x66B, 0x600},                                 // AN
        {0x2C, 0x2E, 0x3A, 0x2F, 0xA0},                               // CS
        {0x300, 0x5B0, 0x64B},                                        // NSM
        {0xAD, 0x200B, 0xFEFF},                                       // BN
        {0x0A, 0x0D, 0x2029, 0x1C},                                   // B
        {0x09, 0x1F},                                                 // S
        {0x20, 0x2000, 0x0C},                                         // WS
        {0x21, 0x22, 0x26, 0x2A, 0x3C, 0x3E, 0xAB, 0xBB, 0x2211},     // ON
        {0x28, 0x29, 0x5B, 0x5D, 0x7B, 0x7D},                         // brackets
        {0x2329, 0x232A, 0x3008, 0x3009, 0xFF08, 0xFF09, 0xF3A, 0xF3B},
        {0x202A, 0x202B, 0x202C, 0x202D, 0x202E},                     // embeddings
        {0x2066, 0x2067, 0x2068, 0x2069},                             // isolates
        {0x28, 0x29, 0x5D0, 0x627, 0x31, 0x661, 0x20},                // dense mix
        {0xD800, 0xDC00},                                             // lone surrogates
    };

    /** Code points the crafted set adds to each pool's first one. */
    static final int[] CRAFTED = {0x29, 0x5B, 0x5D, 0x2329, 0x3009, 0x202B, 0x202C, 0x202E, 0x2067, 0x2068,
        0x2069, 0x627, 0x661, 0x66B, 0x2D, 0x24, 0x2C, 0x5B0, 0x0D, 0x3C, 0x10800};

    static String hexUnits(String s) {
        StringBuilder sb = new StringBuilder();
        for (char c : s.toCharArray()) sb.append(String.format("%04x", (int) c));
        return sb.length() == 0 ? "-" : sb.toString();
    }

    static Method handleDirection;
    static PDFTextStripper stripper;

    static String line(String set, String s) throws Exception {
        Bidi bidi = new Bidi(s, Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT);
        StringBuilder levels = new StringBuilder();
        for (int i = 0; i < s.length(); i++) levels.append(String.format("%02x", bidi.getLevelAt(i)));
        StringBuilder runs = new StringBuilder();
        for (int i = 0; i < bidi.getRunCount(); i++) {
            if (i > 0) runs.append(',');
            runs.append(bidi.getRunStart(i)).append(':').append(bidi.getRunLimit(i)).append(':')
                .append(bidi.getRunLevel(i));
        }
        String handled = (String) handleDirection.invoke(stripper, s);
        TextPosition position = new TextPosition(0, 0, 0, new Matrix(), 0, 0, 0, 0, 0, s, new int[] {0}, null, 0, 0);
        String visual = position.getVisuallyOrderedUnicode();
        return set + " " + hexUnits(s) + " " + bidi.getBaseLevel() + " " + (bidi.isMixed() ? 1 : 0) + " "
            + (levels.length() == 0 ? "-" : levels) + " " + (runs.length() == 0 ? "-" : runs) + " "
            + hexUnits(handled) + " " + hexUnits(visual);
    }

    static void vectors(String out) throws Exception {
        handleDirection = PDFTextStripper.class.getDeclaredMethod("handleDirection", String.class);
        handleDirection.setAccessible(true);
        stripper = new PDFTextStripper();
        StringBuilder sb = new StringBuilder();
        for (int[] pool : POOLS) {
            sb.append("POOL");
            for (int cp : pool) sb.append(' ').append(Integer.toHexString(cp));
            sb.append('\n');
        }
        Random random = new Random(20261209L);
        for (int n = 0; n < 50000; n++) {
            int bound = random.nextInt(10) == 0 ? 40 : 10;
            int length = 1 + random.nextInt(bound);
            StringBuilder s = new StringBuilder();
            for (int j = 0; j < length; j++) {
                int[] pool = POOLS[random.nextInt(POOLS.length)];
                s.appendCodePoint(pool[random.nextInt(pool.length)]);
            }
            sb.append(line("R", s.toString())).append('\n');
        }
        List<Integer> alphabet = new ArrayList<>();
        for (int[] pool : POOLS) alphabet.add(pool[0]);
        for (int cp : CRAFTED) alphabet.add(cp);
        int size = alphabet.size();
        for (int length = 1; length <= 3; length++) {
            int total = (int) Math.pow(size, length);
            for (int n = 0; n < total; n++) {
                StringBuilder s = new StringBuilder();
                int rest = n;
                int[] digits = new int[length];
                for (int j = length - 1; j >= 0; j--) { digits[j] = rest % size; rest /= size; }
                for (int j = 0; j < length; j++) s.appendCodePoint(alphabet.get(digits[j]));
                sb.append(line("C", s.toString())).append('\n');
            }
        }
        Files.write(Paths.get(out), sb.toString().getBytes(StandardCharsets.UTF_8));
    }

    /** A code point as a Rust literal: five hex digits, with a separator
     * before the low four past U+FFFFF (clippy's unreadable_literal). */
    static String hex(int cp) {
        String digits = String.format("%05X", cp);
        return cp > 0xFFFFF ? "0x" + digits.substring(0, 2) + "_" + digits.substring(2) : "0x" + digits;
    }

    interface Value { int at(int cp); }

    static void runs(StringBuilder out, String name, String doc, String type, Value value, int skip) {
        out.append("/// ").append(doc).append("\n#[rustfmt::skip]\npub(super) const ").append(name)
            .append(": &[(u32, u32, ").append(type).append(")] = &[\n");
        int count = 0;
        int start = 0;
        int current = value.at(0);
        for (int cp = 1; cp <= 0x110000; cp++) {
            int next = cp == 0x110000 ? Integer.MIN_VALUE : value.at(cp);
            if (next != current) {
                if (current != skip) {
                    out.append(count % 3 == 0 ? "    " : " ")
                        .append(String.format("(%s, %s, %d),", hex(start), hex(cp - 1), current));
                    if (++count % 3 == 0) out.append('\n');
                }
                start = cp;
                current = next;
            }
        }
        if (count % 3 != 0) out.append('\n');
        out.append("];\n");
    }

    static void tables(String out) throws Exception {
        Class<?> props = Class.forName("jdk.internal.icu.impl.UBiDiProps");
        Object instance = props.getField("INSTANCE").get(null);
        Method getClass = props.getMethod("getClass", int.class);
        Method bracketType = props.getMethod("getPairedBracketType", int.class);
        Method bracket = props.getMethod("getPairedBracket", int.class);
        int[] classes = new int[0x110000];
        int[] types = new int[0x110000];
        for (int cp = 0; cp < 0x110000; cp++) {
            classes[cp] = (Integer) getClass.invoke(instance, cp);
            types[cp] = (Integer) bracketType.invoke(instance, cp);
        }
        StringBuilder sb = new StringBuilder();
        sb.append("//! The bidi data `java.text.Bidi` and `PDFTextStripper.handleDirection` read.\n//!\n")
          .append("//! Generated by `tests/fixtures/tika/generator/PdfBidiVectors.java` in the image's JVM (")
          .append(System.getProperty("java.vm.version")).append(", `PDFBox` 2.0.35); do not edit.\n\n");
        runs(sb, "CLASSES", "`UBiDiProps.getClass` runs `(first, last, UCharacterDirection)`; absent is L (0).",
            "u8", cp -> classes[cp], 0);
        sb.append("\n/// `UBiDiProps.getPairedBracketType` (1 open, 2 close) and `getPairedBracket`, by code point.\n")
          .append("#[rustfmt::skip]\npub(super) const BRACKETS: &[(u32, u8, u32)] = &[\n");
        for (int cp = 0; cp < 0x110000; cp++) {
            if (types[cp] != 0) {
                sb.append(String.format("    (%s, %d, %s),\n", hex(cp), types[cp], hex((Integer) bracket.invoke(instance, cp))));
            }
        }
        sb.append("];\n\n");
        runs(sb, "MIRRORED", "`Character.isMirrored` runs `(first, last, 1)`.", "u8",
            cp -> Character.isMirrored(cp) ? 1 : 0, 0);
        Map<Character, Character> map = new LinkedHashMap<>();
        try (InputStream in = PDFTextStripper.class.getResourceAsStream("/org/apache/pdfbox/resources/text/BidiMirroring.txt")) {
            LineNumberReader rd = new LineNumberReader(new InputStreamReader(in, "US-ASCII"));
            for (String s = rd.readLine(); s != null; s = rd.readLine()) {
                int comment = s.indexOf('#');
                if (comment != -1) s = s.substring(0, comment);
                if (s.length() < 2) continue;
                StringTokenizer st = new StringTokenizer(s, ";");
                int n = st.countTokens();
                Character[] fields = new Character[n];
                for (int i = 0; i < n; i++) fields[i] = (char) Integer.parseInt(st.nextToken().trim(), 16);
                if (fields.length == 2) map.put(fields[0], fields[1]);
            }
        }
        TreeMap<Character, Character> sorted = new TreeMap<>(map);
        sb.append("\n/// `PDFTextStripper.MIRRORING_CHAR_MAP` `(from, to)`, sorted.\n#[rustfmt::skip]\n")
          .append("pub(super) const MIRRORING: &[(u16, u16)] = &[\n");
        int count = 0;
        for (Map.Entry<Character, Character> e : sorted.entrySet()) {
            sb.append(count % 6 == 0 ? "    " : " ")
              .append(String.format("(0x%04X, 0x%04X),", (int) e.getKey(), (int) e.getValue()));
            if (++count % 6 == 0) sb.append('\n');
        }
        if (count % 6 != 0) sb.append('\n');
        sb.append("];\n");
        Files.write(Paths.get(out), sb.toString().getBytes(StandardCharsets.UTF_8));
    }

    public static void main(String[] args) throws Exception {
        if (args[0].equals("tables")) tables(args[1]); else vectors(args[1]);
    }
}
