import java.io.*;
import java.lang.reflect.Field;
import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.*;
import java.util.*;

/**
 * Extracts, from the image's JVM, what the hyphenation grammar reader needs of java.nio.charset and of the
 * JDK's internal Xerces:
 *
 * <ul>
 *   <li>{@code charsets.txt}: every charset {@code Charset.availableCharsets()} lists, one per line:
 *       canonical name, its aliases (comma separated) and how the port decodes it ({@code single:N} for the
 *       N-th single-byte table, the name of a Unicode decoder, or {@code multibyte}).</li>
 *   <li>{@code single-byte-charsets.bin}: the single-byte tables, 256 little-endian UTF-16 units each, what
 *       {@code InputStreamReader} yields for each byte (U+FFFD where the byte is unmappable).</li>
 *   <li>{@code xerces-encoding-map.txt}: {@code EncodingMap}'s IANA to Java name map.</li>
 *   <li>{@code xml-chars.txt}: {@code XMLChar.CHARS} and {@code XML11Char.XML11CHARS} as runs: table, first
 *       unit of the run, flag byte in hexadecimal.</li>
 *   <li>{@code decoder-vectors.txt}: seeded byte strings decoded by {@code InputStreamReader} in the
 *       Unicode charsets and a sample of single-byte ones: charset, input hex, output UTF-16 hex.</li>
 * </ul>
 *
 * usage: JdkCharsets outputDirectory
 */
public class JdkCharsets {
  static final String[] UNICODE = {"UTF-8", "CESU-8", "UTF-16", "UTF-16BE", "UTF-16LE", "x-UTF-16LE-BOM",
      "UTF-32", "UTF-32BE", "UTF-32LE", "X-UTF-32BE-BOM", "X-UTF-32LE-BOM"};

  static String hex(byte[] bytes) {
    StringBuilder b = new StringBuilder();
    for (byte x : bytes) b.append(String.format("%02x", x & 0xff));
    return b.toString();
  }

  static String units(String s) {
    StringBuilder b = new StringBuilder();
    for (char c : s.toCharArray()) b.append(String.format("%04x", (int) c));
    return b.toString();
  }

  static String readAll(Charset cs, byte[] bytes) throws IOException {
    Reader r = new InputStreamReader(new ByteArrayInputStream(bytes), cs);
    StringBuilder b = new StringBuilder();
    char[] buf = new char[1024];
    for (int n; (n = r.read(buf)) != -1; ) b.append(buf, 0, n);
    return b.toString();
  }

  /** The single-byte table, or null when the charset is not a stateless one-byte-one-char decoder. */
  static char[] singleByte(Charset cs) throws IOException {
    if (!cs.canEncode() && cs.name().startsWith("x-")) {
      // decode-only charsets are still probed below
    }
    char[] table = new char[256];
    for (int b = 0; b < 256; b++) {
      String s = readAll(cs, new byte[] {(byte) b});
      if (s.length() != 1) return null;
      table[b] = s.charAt(0);
    }
    Random random = new Random(cs.name().hashCode());
    for (int round = 0; round < 40; round++) {
      byte[] bytes = new byte[1 + random.nextInt(600)];
      random.nextBytes(bytes);
      String s = readAll(cs, bytes);
      if (s.length() != bytes.length) return null;
      for (int i = 0; i < bytes.length; i++) if (s.charAt(i) != table[bytes[i] & 0xff]) return null;
    }
    return table;
  }

  static byte[] tricky(Random random, String charset) {
    int length = random.nextInt(14);
    ByteArrayOutputStream out = new ByteArrayOutputStream();
    int[] interesting = {0x00, 0x3c, 0x41, 0x7f, 0x80, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xed, 0xef, 0xf0, 0xf4, 0xf5,
        0xff, 0xfe, 0xd8, 0xdb, 0xdc, 0xdf, 0xa0, 0x9f, 0x10, 0x11, 0xbb, 0x8f, 0x90};
    for (int i = 0; i < length; i++) {
      int pick = random.nextInt(10);
      if (pick < 5) out.write(interesting[random.nextInt(interesting.length)]);
      else if (pick < 7) out.write(random.nextInt(256));
      else {
        // a well-formed or nearly well-formed sequence of a random code point
        int cp = random.nextInt(4) == 0 ? 0xd800 + random.nextInt(0x800) : random.nextInt(0x110000);
        String s;
        if (Character.isValidCodePoint(cp) && !(cp >= 0xd800 && cp < 0xe000)) s = new String(Character.toChars(cp));
        else s = String.valueOf((char) cp);
        byte[] enc;
        try {
          Charset target = Charset.forName(charset);
          enc = target.canEncode() ? s.getBytes(target) : s.getBytes(StandardCharsets.UTF_8);
        } catch (Exception e) {
          enc = s.getBytes(StandardCharsets.UTF_8);
        }
        int cut = random.nextInt(3) == 0 && enc.length > 1 ? 1 + random.nextInt(enc.length - 1) : enc.length;
        out.write(enc, 0, cut);
      }
    }
    return out.toByteArray();
  }

  public static void main(String[] args) throws Exception {
    File dir = new File(args[0]);
    dir.mkdirs();
    SortedMap<String, Charset> all = Charset.availableCharsets();
    List<char[]> tables = new ArrayList<>();
    List<String> sampleSingle = new ArrayList<>();
    try (PrintWriter list = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "charsets.txt")), "UTF-8"))) {
      list.println("# Charset.availableCharsets() of the image's JDK 21: name, aliases, decoder. Generated by JdkCharsets.java.");
      for (Charset cs : all.values()) {
        String kind;
        if (!cs.canEncode() && false) kind = "multibyte";
        if (Arrays.asList(UNICODE).contains(cs.name())) {
          kind = cs.name();
        } else {
          char[] table = singleByte(cs);
          if (table != null) {
            kind = "single:" + tables.size();
            tables.add(table);
            sampleSingle.add(cs.name());
          } else {
            kind = "multibyte";
          }
        }
        List<String> aliases = new ArrayList<>(cs.aliases());
        Collections.sort(aliases);
        list.println(cs.name() + "\t" + String.join(",", aliases) + "\t" + kind);
      }
    }
    try (OutputStream out = new FileOutputStream(new File(dir, "single-byte-charsets.bin"))) {
      for (char[] table : tables) {
        for (char c : table) {
          out.write(c & 0xff);
          out.write(c >> 8);
        }
      }
    }
    Class<?> map = Class.forName("com.sun.org.apache.xerces.internal.util.EncodingMap");
    Field field = map.getDeclaredField("fIANA2JavaMap");
    field.setAccessible(true);
    @SuppressWarnings("unchecked")
    Map<String, String> iana = new TreeMap<>((Map<String, String>) field.get(null));
    try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "xerces-encoding-map.txt")), "UTF-8"))) {
      out.println("# com.sun.org.apache.xerces.internal.util.EncodingMap IANA to Java names, JDK 21. Generated by JdkCharsets.java.");
      for (Map.Entry<String, String> e : iana.entrySet()) out.println(e.getKey() + "\t" + e.getValue());
    }
    try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "decoder-vectors.txt")), "UTF-8"))) {
      out.println("# InputStreamReader over seeded byte strings: charset, input hex, output UTF-16 hex. Generated by JdkCharsets.java.");
      Random random = new Random(7401);
      for (String name : UNICODE) {
        Charset cs = Charset.forName(name);
        for (int i = 0; i < 160; i++) {
          byte[] bytes = tricky(random, name);
          out.println(name + "\t" + hex(bytes) + "\t" + units(readAll(cs, bytes)));
        }
      }
      for (String name : sampleSingle) {
        byte[] bytes = new byte[32];
        random.nextBytes(bytes);
        out.println(name + "\t" + hex(bytes) + "\t" + units(readAll(Charset.forName(name), bytes)));
      }
    }
    try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "xml-chars.txt")), "UTF-8"))) {
      out.println("# XMLChar.CHARS (xml10) and XML11Char.XML11CHARS (xml11) of JDK 21 as runs: table, first unit, flags. Generated by JdkCharsets.java.");
      String[][] xmlTables = {{"xml10", "com.sun.org.apache.xerces.internal.util.XMLChar", "CHARS"},
          {"xml11", "com.sun.org.apache.xerces.internal.util.XML11Char", "XML11CHARS"}};
      for (String[] t : xmlTables) {
        Field f = Class.forName(t[1]).getDeclaredField(t[2]);
        f.setAccessible(true);
        byte[] flags = (byte[]) f.get(null);
        int previous = -1;
        for (int c = 0; c < flags.length; c++) {
          int v = flags[c] & 0xff;
          if (v != previous) out.println(t[0] + "\t" + Integer.toHexString(c) + "\t" + Integer.toHexString(v));
          previous = v;
        }
      }
    }
    System.out.println(all.size() + " charsets, " + tables.size() + " single-byte, " + iana.size() + " IANA names");
  }
}
