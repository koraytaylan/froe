import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.Charset;
import java.nio.charset.CharsetDecoder;
import java.nio.charset.CodingErrorAction;

import org.apache.tika.utils.CharsetUtils;

/**
 * Prints, for every charset name Tika 1.28.5's RTF TextExtractor asks for,
 * what CharsetUtils.forName resolves it to in the image's JDK ("-" when it
 * throws, so TextExtractor falls back to US-ASCII), and for the charsets
 * that decode every byte on its own (single-byte charsets) the UTF-16 unit
 * each byte decodes to under CodingErrorAction.REPLACE. Multi-byte
 * charsets are reported as such and get no table.
 *
 * Output lines: "name <requested> <canonical-or->" and
 * "table <canonical> <256 four-digit hex units>".
 */
public class CharsetTables {
    static final String[] NAMES = {"US-ASCII", "WINDOWS-1252", "MacRoman", "Shift_JIS", "windows-57011",
        "windows-57010", "windows-57009", "windows-57008", "windows-57007", "windows-57006", "windows-57005",
        "windows-57004", "windows-57003", "x-ISCII91", "x-MacCentralEurope", "MacCyrillic", "x-Johab", "CP1258",
        "CP1257", "CP1256", "CP1255", "CP1254", "CP1253", "CP1252", "CP1251", "CP1250", "CP950", "CP949", "MS936",
        "MS874", "CP866", "CP865", "CP864", "CP863", "CP862", "CP860", "CP852", "CP850", "CP819", "windows-720",
        "windows-711", "windows-710", "windows-709", "ISO-8859-6", "CP437", "cp850", "cp437", "ms874", "cp1257",
        "cp1256", "cp1255", "cp1258", "cp1254", "cp1253", "ms950", "ms936", "ms1361", "MS932", "cp1251", "cp1250",
        "MacThai", "MacTurkish", "MacGreek", "MacArabic", "MacHebrew", "johab", "Big5", "GB2312", "ms949"};

    public static void main(String[] args) throws Exception {
        java.util.TreeSet<String> canonical = new java.util.TreeSet<>();
        for (String name : NAMES) {
            String resolved;
            try {
                resolved = CharsetUtils.forName(name).name();
                canonical.add(resolved);
            } catch (IllegalArgumentException e) {
                resolved = "-";
            }
            System.out.println("name " + name + " " + resolved);
        }
        for (String name : canonical) {
            Charset charset = Charset.forName(name);
            StringBuilder table = new StringBuilder("table " + name);
            boolean single = true;
            for (int b = 0; b < 256 && single; b++) {
                CharsetDecoder decoder = charset.newDecoder();
                decoder.onMalformedInput(CodingErrorAction.REPLACE);
                decoder.onUnmappableCharacter(CodingErrorAction.REPLACE);
                CharBuffer out = decoder.decode(ByteBuffer.wrap(new byte[] {(byte) b}));
                if (out.length() != 1) {
                    single = false;
                }
                table.append(String.format(" %04x", (int) out.charAt(0)));
            }
            // A byte that decodes alone may still combine with its neighbour.
            for (int first = 0; first < 256 && single; first++) {
                for (int second = 0; second < 256 && single; second++) {
                    CharsetDecoder decoder = charset.newDecoder();
                    decoder.onMalformedInput(CodingErrorAction.REPLACE);
                    decoder.onUnmappableCharacter(CodingErrorAction.REPLACE);
                    CharBuffer pair = decoder.decode(ByteBuffer.wrap(new byte[] {(byte) first, (byte) second}));
                    String expected = table.substring(6 + name.length() + 5 * first + 1, 6 + name.length() + 5 * first + 5)
                        + table.substring(6 + name.length() + 5 * second + 1, 6 + name.length() + 5 * second + 5);
                    if (pair.length() != 2
                            || !String.format("%04x%04x", (int) pair.charAt(0), (int) pair.charAt(1)).equals(expected)) {
                        single = false;
                    }
                }
            }
            System.out.println(single ? table.toString() : "multibyte " + name);
        }
    }
}
