import java.io.ByteArrayOutputStream;
import java.io.FileOutputStream;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import java.util.TreeSet;

/**
 * The detection-chain vectors of crates/froe/src/tika_text (see README.md).
 *
 * <pre>
 *   java GenerateTextVectors.java cases  &lt;cases.tsv&gt; &lt;probe.tsv&gt;
 *   java GenerateTextVectors.java expect &lt;cases.tsv&gt; &lt;probe.out.tsv&gt; &lt;expected.tsv&gt;
 *   java GenerateTextVectors.java pow    &lt;pow.tsv&gt; &lt;pow-deltas.bin&gt;
 * </pre>
 *
 * <p>{@code cases} writes the case list (committed) and the probe's input
 * (each value's bytes in base64, for extract.jsp). A value is written as a
 * spec of {@code +}-joined parts the Rust test expands identically:
 *
 * <ul>
 * <li>{@code s<text>}: the text's bytes (ISO-8859-1), {@code %XX} escaping
 *     {@code % + , tab CR LF} and anything outside 0x20..0x7e;</li>
 * <li>{@code r<length>.<seed>}: random bytes ({@code random} of
 *     GenerateCharsetVectors.java);</li>
 * <li>{@code f<length>.<hex byte>}: one byte repeated;</li>
 * <li>{@code T<length>.<seed>.<style>.<encoding>}: generated text of
 *     {@code length} UTF-16 units in style {@code p} (prose), {@code c}
 *     (comma table), {@code t} (tab table) or {@code q} (quoted table),
 *     encoded {@code 8} (UTF-8, lone surrogates as three bytes),
 *     {@code l} (UTF-16LE) or {@code b} (UTF-16BE).</li>
 * </ul>
 *
 * <p>{@code expect} pairs the cases with what the image's Oak extracted:
 * per value its UTF-16 units in hex when at most 64, else
 * {@code #<units>:<first 16 hex digits of the SHA-256 of the UTF-16BE bytes>}.
 *
 * <p>{@code pow} writes, for n = 1..20000, how far {@code Math.pow(n, 0.3)}
 * and {@code Math.pow(n, 0.2)} — CSVSniffer's confidence — lie from
 * {@code ownPow} in units in the last place (one signed byte each,
 * src/tika_text/data/pow-deltas.bin), and the SHA-256 of Math.pow's bits
 * for the test (pow.tsv).
 */
public class GenerateTextVectors {

    static final class Random {
        long state;

        Random(long seed) {
            state = seed;
        }

        long next() {
            long z = (state += 0x9E3779B97F4A7C15L);
            z = (z ^ (z >>> 30)) * 0xBF58476D1CE4E5B9L;
            z = (z ^ (z >>> 27)) * 0x94D049BB133111EBL;
            return z ^ (z >>> 31);
        }

        int below(int n) {
            return (int) ((next() >>> 1) % n);
        }
    }

    // ---------------------------------------------------------------- specs

    static final String[] ESCAPES = {
        "(B", "(J", "(I", "$@", "$B", "$(D", "$A", "$)A", "$)G", "$*H", "$+I", "$)C", "N", "O"
    };

    static final int[][] MARKS = {
        {0xFE, 0xFF}, {0xFF, 0xFE}, {0xEF, 0xBB, 0xBF}, {0x00, 0x00, 0xFE, 0xFF}, {0xFF, 0xFE, 0x00, 0x00}
    };

    /** GenerateCharsetVectors.random, unchanged. */
    static byte[] random(int length, long seed) {
        Random r = new Random(seed);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        while (out.size() < length) {
            switch (r.below(16)) {
                case 0: case 1: case 2: case 3: case 4: case 5:
                    out.write(r.below(256));
                    break;
                case 6:
                    out.write('a' + r.below(26));
                    break;
                case 7:
                    out.write(0x1B);
                    for (char c : ESCAPES[r.below(ESCAPES.length)].toCharArray()) out.write(c);
                    break;
                case 8:
                    out.write(r.below(2) == 0 ? 0x0E : 0x0F);
                    break;
                case 9:
                    out.write(r.below(2) == 0 ? 0x8E : 0x8F);
                    for (int i = 0; i < 3; i++) out.write(0xA1 + r.below(94));
                    break;
                case 10:
                    out.write(0x81 + r.below(126));
                    out.write(0x30 + r.below(10));
                    out.write(0x81 + r.below(126));
                    out.write(0x30 + r.below(10));
                    break;
                case 11:
                    out.write(0xA1 + r.below(94));
                    out.write(0xA1 + r.below(94));
                    break;
                case 12: {
                    int cp = r.below(0x110000);
                    utf8(out, cp);
                    break;
                }
                case 13: {
                    int n = 1 + r.below(3);
                    for (int i = 0; i < n; i++) out.write(0);
                    break;
                }
                case 14:
                    for (int b : MARKS[r.below(MARKS.length)]) out.write(b);
                    break;
                default:
                    out.write(0x80 + r.below(128));
                    out.write(0x40 + r.below(0xBF));
                    break;
            }
        }
        byte[] all = out.toByteArray();
        byte[] cut = new byte[length];
        System.arraycopy(all, 0, cut, 0, length);
        return cut;
    }

    static void utf8(ByteArrayOutputStream out, int cp) {
        if (cp < 0x80) {
            out.write(cp);
        } else if (cp < 0x800) {
            out.write(0xC0 | (cp >> 6));
            out.write(0x80 | (cp & 0x3F));
        } else if (cp < 0x10000) {
            out.write(0xE0 | (cp >> 12));
            out.write(0x80 | ((cp >> 6) & 0x3F));
            out.write(0x80 | (cp & 0x3F));
        } else {
            out.write(0xF0 | (cp >> 18));
            out.write(0x80 | ((cp >> 12) & 0x3F));
            out.write(0x80 | ((cp >> 6) & 0x3F));
            out.write(0x80 | (cp & 0x3F));
        }
    }

    /** A cell's worth of letters, digits and now and then a non-ASCII unit. */
    static void cell(Random r, StringBuilder out) {
        int n = 1 + r.below(8);
        for (int i = 0; i < n; i++) {
            int k = r.below(20);
            if (k == 0) out.append((char) (0x100 + r.below(0x2000)));
            else if (k < 10) out.append((char) ('a' + r.below(26)));
            else out.append((char) ('0' + r.below(10)));
        }
    }

    /** One unit or pair of prose, the shapes the filters and sniffer care about. */
    static void prose(Random r, StringBuilder out) {
        int k = r.below(100);
        if (k < 55) out.append((char) ('a' + r.below(26)));
        else if (k < 65) out.append(' ');
        else if (k < 68) out.append('\n');
        else if (k < 71) out.append(',');
        else if (k < 73) out.append('\t');
        else if (k < 75) out.append('"');
        else if (k < 76) out.append('\r');
        else if (k < 78) out.append((char) r.below(0x20));
        else if (k < 80) out.append((char) (0x7F + r.below(0x21)));
        else if (k < 89) out.append((char) (0xA0 + r.below(0xD700 - 0xA0)));
        else if (k < 94) out.appendCodePoint(0x10000 + r.below(0x100000));
        else if (k < 96) out.append(new char[] {'￾', '￿', '﻿', '�'}[r.below(4)]);
        else if (k < 98) out.append((char) (0xD800 + r.below(0x800)));
        else out.append((char) (0xE000 + r.below(0x1FFE)));
    }

    static String text(int length, long seed, char style) {
        Random r = new Random(seed);
        StringBuilder out = new StringBuilder();
        if (style == 'p') {
            while (out.length() < length) prose(r, out);
        } else {
            char delimiter = style == 't' ? '\t' : ',';
            int columns = 2 + r.below(4);
            while (out.length() < length) {
                int n = r.below(20) == 0 ? 1 + r.below(6) : columns;
                for (int c = 0; c < n; c++) {
                    if (c > 0) out.append(delimiter);
                    if (style == 'q') {
                        out.append('"');
                        cell(r, out);
                        if (r.below(10) == 0) out.append("\"\"");
                        cell(r, out);
                        out.append('"');
                        if (r.below(40) == 0) out.append('x');
                    } else {
                        cell(r, out);
                    }
                }
                out.append(r.below(10) == 0 ? "\r\n" : "\n");
            }
        }
        out.setLength(length);
        return out.toString();
    }

    static byte[] encode(String text, char encoding) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        int i = 0;
        while (i < text.length()) {
            char c = text.charAt(i);
            if (encoding == 'l') {
                out.write(c & 0xFF);
                out.write(c >> 8);
                i++;
            } else if (encoding == 'b') {
                out.write(c >> 8);
                out.write(c & 0xFF);
                i++;
            } else if (Character.isHighSurrogate(c) && i + 1 < text.length()
                    && Character.isLowSurrogate(text.charAt(i + 1))) {
                utf8(out, Character.toCodePoint(c, text.charAt(i + 1)));
                i += 2;
            } else {
                utf8(out, c);
                i++;
            }
        }
        return out.toByteArray();
    }

    static byte[] expand(String spec) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        if (spec.isEmpty()) return out.toByteArray();
        for (String part : spec.split("\\+", -1)) {
            char kind = part.charAt(0);
            String rest = part.substring(1);
            if (kind == 's') {
                for (int i = 0; i < rest.length(); i++) {
                    char c = rest.charAt(i);
                    if (c == '%') {
                        out.write(Integer.parseInt(rest.substring(i + 1, i + 3), 16));
                        i += 2;
                    } else {
                        out.write(c);
                    }
                }
            } else if (kind == 'r') {
                String[] f = rest.split("\\.");
                out.writeBytes(random(Integer.parseInt(f[0]), Long.parseLong(f[1])));
            } else if (kind == 'f') {
                String[] f = rest.split("\\.");
                int n = Integer.parseInt(f[0]);
                int b = Integer.parseInt(f[1], 16);
                for (int i = 0; i < n; i++) out.write(b);
            } else if (kind == 'T') {
                String[] f = rest.split("\\.");
                out.writeBytes(encode(text(Integer.parseInt(f[0]), Long.parseLong(f[1]), f[2].charAt(0)), f[3].charAt(0)));
            } else {
                throw new IllegalArgumentException(spec);
            }
        }
        return out.toByteArray();
    }

    static String s(String text) {
        StringBuilder out = new StringBuilder("s");
        for (byte b : text.getBytes(StandardCharsets.ISO_8859_1)) {
            int c = b & 0xFF;
            if (c < 0x20 || c > 0x7E || c == '%' || c == '+' || c == ',') out.append(String.format("%%%02X", c));
            else out.append((char) c);
        }
        return out.toString();
    }

    // ---------------------------------------------------------------- cases

    static final class Case {
        final String id, mime, encoding, limit, property, availability;
        final List<String> values = new ArrayList<>();

        Case(String id, String mime, String encoding, String limit, String property, String availability) {
            this.id = id;
            this.mime = mime;
            this.encoding = encoding;
            this.limit = limit;
            this.property = property;
            this.availability = availability;
        }

        Case value(String spec) {
            values.add(spec);
            return this;
        }
    }

    static final List<Case> CASES = new ArrayList<>();

    static Case add(String id, String mime, String encoding, String limit, String property, String availability) {
        Case c = new Case(id, mime, encoding, limit, property, availability);
        CASES.add(c);
        return c;
    }

    static Case plain(String id) {
        return add(id, "text/plain", "~", "-", "jcr:data", "R");
    }

    static final String[] EXTRA_LABELS = {
        "cp-1252", "cp-1251", "cp-437", "win1251", "win-1250", "win-9999", "windows", "koi8r", "iso-8851-1",
        "latin-8859-5", "x8859-7", "8859-15", "iso-8859-99", "x-user-defined", "X-User-Defined", "none", "no",
        "utf-8:", "-utf-8", ".utf-8", "_utf-8", "utf--8", "UTF-8.", "unknown", "x-jisautodetect", "jis", "ms932",
        "csShiftJIS", "sjis", "eucjis", "gbk", "gb2312", "cp936", "big5-hkscs", "ibm037", "ebcdic-cp-us",
        "utf-16", "utf-16le", "utf-16be", "utf-32", "utf-32le", "utf-32be", "x-utf-32le-bom", "unicodefffe",
        "x-utf-16le-bom", "cesu-8", "iscii91", "x-iscii91", "iso-2022-jp-2", "csiso2022cn", "iso2022kr",
        "x-ibm29626c", "x-ibm964", "x-ibm33722", "x-sjis_0213", "x-ms932_0213", "x-mswin-936", "1", "a",
        "utf-8utf-8"
    };

    static final String[] META_FORMS = {
        "<meta charset=%s>", "<meta charset=\"%s\">", "<meta charset='%s'>", "<META CHARSET=%s>",
        "<meta/charset=%s>", "< meta  charset = \" %s \" >", "<meta\tcharset=%s>", "<meta\ncharset=%s>",
        "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=%s\">",
        "<meta content='text/html;charset=%s' http-equiv=content-type/>", "<meta name=x charset=%s>",
        "<meta xcharset=%s>", "<meta x-charset=%s>", "<meta _charset=%s>", "<metacharset=%s>", "<meta>charset=%s",
        "<meta charset=%s", "<meta charset=<%s>", "<meta  >charset=%s", "<meta /charset=%s>", "<meta//charset=%s>",
        "<meta charset=\"\"%s\">", "<meta charset=\" ' %s\">", "<meta charset=%s charset=utf-8>",
        "<meta charset=utf8 charset=%s>", "<meta charset=%s><meta charset=utf-8>", "<meta charset=%s,utf-8>",
        "<meta charset = %s >", "<meta charset=%s;>", "<meta\fcharset=%s>", "<meta\u000bcharset=%s>"
    };

    static void cases() {
        // Every name and alias of every charset, and odd labels, before random bytes.
        TreeSet<String> labels = new TreeSet<>();
        for (Charset charset : Charset.availableCharsets().values()) {
            labels.add(charset.name());
            labels.addAll(charset.aliases());
        }
        for (String l : EXTRA_LABELS) labels.add(l);
        int n = 0;
        for (String label : labels) {
            plain("label-" + n).value(s("<meta charset=" + label + ">") + "+r300." + (5000 + n));
            n++;
        }
        // Every canonical charset, decoding generated text bytes and large random input, both stream kinds.
        n = 0;
        for (Charset charset : Charset.availableCharsets().values()) {
            String meta = s("<meta charset=\"" + charset.name() + "\">\n");
            plain("charset-text-" + n).value(meta + "+T600." + (7000 + n) + ".p.8");
            add("charset-big-" + n, "text/plain", "~", "-", "jcr:data", n % 2 == 0 ? "R" : "Z")
                .value(meta + "+r" + (9000 + 37 * n) + "." + (8000 + n));
            n++;
        }
        // Meta syntax.
        String[] probes = {"utf-8", "Shift_JIS", "koi8-r", "utf8", "x-user-defined", "ISO-8859-2", "nonsense"};
        n = 0;
        for (String form : META_FORMS) {
            for (String label : probes) {
                plain("form-" + n++).value(s(String.format(form, label) + " héllo"));
            }
        }
        // Comments.
        String[] comments = {
            "<!-- <meta charset=koi8-r> --><meta charset=big5>", "<!-- <meta charset=koi8-r>\n x",
            "<!-- <meta charset=koi8-r>\n", "<!-- <meta charset=koi8-r>\r\n", "<!-- <meta charset=koi8-r>\r",
            "<!-- <meta charset=koi8-r>\n\n", "<!-- x --><!-- <meta charset=koi8-r>", "<!--<!-- -->-->",
            "<!-- a\n<meta charset=koi8-r> -->", "<!---->", "<!-- <meta charset=gbk> - -> <meta charset=big5>",
            "<!-- <meta charset=gbk>\n--> <meta charset=big5>", "<!-<meta charset=gbk>", "<!--é<meta charset=gbk>"
        };
        n = 0;
        for (String c : comments) {
            plain("comment-" + n++).value(s(c + " téxtÿ"));
        }
        // Where the 8 KiB head ends.
        int[] fills = {8150, 8170, 8171, 8172, 8173, 8174, 8175, 8176, 8180, 8185, 8191, 8192, 8193, 9000};
        n = 0;
        for (int fill : fills) {
            plain("head-" + n++).value("f" + fill + ".20+" + s("<meta charset=koi8-r>") + "+r200.77");
            plain("head-" + n++).value("f" + fill + ".80+" + s("<meta charset=koi8-r>") + "+r200.78");
            plain("head-" + n++).value("f" + fill + ".20+" + s("<meta charset=koi8-r") + "+r200.79");
        }
        // Byte-order marks.
        String[][] boms = {
            {"%EF%BB%BF", "utf-8"}, {"%FE%FF", "utf-16"}, {"%FF%FE", "utf-16"}, {"%FE%FF", "utf-16be"},
            {"%FF%FE", "utf-16le"}, {"%FF%FE", "x-utf-16le-bom"}, {"%00%00%FE%FF", "utf-32"},
            {"%FF%FE%00%00", "utf-32"}, {"%FF%FE%00%00", "x-utf-32le-bom"}, {"%EF%BB%BF", "iso-8859-1"},
            {"%EF%BB%BF%EF%BB%BF", "utf-8"}, {"%FE%FF", "utf-8"}
        };
        n = 0;
        for (String[] bom : boms) {
            plain("bom-" + n++).value("s" + bom[0] + "+" + s("<meta charset=" + bom[1] + "> text") + "+r100." + n);
            plain("bom-" + n++).value("s" + bom[0] + "+" + s("<meta charset=" + bom[1] + ">"));
        }
        // Tables, for the sniffer, under each declared text type.
        String[] mimes = {"text/plain", "text/csv", "text/tsv"};
        int[] lengths = {20, 60, 120, 200, 400, 1000, 5000, 19990, 20010, 25000};
        n = 0;
        for (char style : new char[] {'c', 't', 'q', 'p'}) {
            for (int length : lengths) {
                for (int seed = 0; seed < 4; seed++) {
                    String mime = mimes[(n + seed) % 3];
                    String header = seed % 2 == 0 ? "<meta charset=utf-8>\n" : "<meta charset=utf-8>";
                    add("table-" + n, mime, "~", "-", "jcr:data", seed == 3 ? "Z" : "R")
                        .value(s(header) + "+T" + length + "." + (100 * n + seed) + "." + style + ".8");
                    n++;
                }
            }
        }
        // Text around the 4096-unit chunks, the 8192-byte reads and the 20000-unit mark, in UTF-8 and UTF-16.
        n = 0;
        for (char encoding : new char[] {'8', 'l', 'b'}) {
            String label = encoding == '8' ? "utf-8" : encoding == 'l' ? "utf-16le" : "utf-16be";
            for (int length : new int[] {4000, 4096, 4097, 8191, 8193, 12000, 20000, 33000, 70000}) {
                for (String availability : new String[] {"R", "Z"}) {
                    add("chunk-" + n, "text/plain", "~", "-", "jcr:data", availability)
                        .value(s("<meta charset=" + label + ">") + "+T" + length + "." + (300 + n) + ".p." + encoding);
                    n++;
                }
            }
        }
        // Write limits (tika/maxExtractLength).
        String[] limits = {"0", "1", "5", "9", "10", "11", "12", "13", "50", "4096", "4097", "-1", "-2", "100000", "200000"};
        n = 0;
        for (String limit : limits) {
            add("limit-" + n++, "text/plain", "~", limit, "jcr:data", "R").value(s("<meta charset=utf-8>") + "+T150.9.p.8");
            add("limit-" + n++, "text/plain", "UTF-8", limit, "jcr:data", "R").value(s("<meta charset=utf-8>") + "+T30000.10.p.8");
            add("limit-" + n++, "text/plain", "~", limit, "jcr:data", "Z").value(s("<meta charset=utf-16be>") + "+T130000.11.p.b");
        }
        // Multi-valued properties sharing one Metadata.
        String[][] sequences = {
            {"s<meta charset=utf-8> one", "stwo", "sthree"},
            {"sno meta", "s<meta charset=koi8-r> two%E9", "sthree%E9"},
            {"", "s<meta charset=utf-8> two", ""},
            {"s<meta charset=utf-8>%0A+T400.1.c.8", "safter%E9"},
            {"s<meta charset=utf-16le>+T40.2.p.l", "T40.3.p.l", "s<meta charset=shift_jis>%82%A0", "s%82%A0"},
            {"sx", "sy", "s<meta charset=big5>z", "sw"},
            {"s<meta charset=x-JISAutoDetect>%1B$B$\"%1B(B", "s%A4%A2", "s%82%A0"},
            {"s<meta charset=ibm037>", "s%C1%C2", "s<meta charset=utf-8>%E2%82%AC"},
            {"s<meta charset=utf-8>%0A+T400.4.t.8", "s<meta charset=utf-8>%0A+T400.5.c.8", "sz"},
        };
        n = 0;
        for (String[] sequence : sequences) {
            for (int variant = 0; variant < 4; variant++) {
                String encoding = variant % 2 == 0 ? "~" : "ISO-8859-1";
                String property = variant < 2 ? "jcr:data" : "data";
                Case c = add("multi-" + n++, "text/plain", encoding, variant == 3 ? "3" : "-", property, "R");
                for (String v : sequence) c.value(v);
            }
        }
        // Declared types.
        String[] declared = {"text/plain", "text/csv", "text/tsv", "Text/Plain", " text/plain ", "TEXT/CSV",
            "text/plain;charset=utf-8", "text/html", "application/octet-stream", "text/x-java-source", "text", "~"};
        n = 0;
        for (String mime : declared) {
            add("mime-" + n, mime, "~", "-", "jcr:data", "R").value(s("<meta charset=utf-8> declared"));
            add("mime-" + n + "-no", mime, "~", "-", "jcr:data", "R").value(s("no meta"));
            n++;
        }
        // Random bytes after random labels: whatever the detector makes of them.
        Random r = new Random(4242);
        String[] all = labels.toArray(new String[0]);
        for (int i = 0; i < 600; i++) {
            String label = all[r.below(all.length)];
            String form = META_FORMS[r.below(META_FORMS.length)];
            add("fuzz-" + i, mimes[r.below(3)], r.below(3) == 0 ? "UTF-8" : "~", "-", "jcr:data", r.below(2) == 0 ? "R" : "Z")
                .value(s(String.format(form, label)) + "+r" + (1 + r.below(3000)) + "." + (90000 + i));
        }
    }

    // ---------------------------------------------------------------- main

    static String hex(String s) {
        StringBuilder out = new StringBuilder();
        for (byte b : s.getBytes(StandardCharsets.UTF_8)) out.append(String.format("%02x", b & 0xFF));
        return out.toString();
    }

    public static void main(String[] args) throws Exception {
        if (args[0].equals("cases")) {
            cases();
            try (PrintWriter list = writer(args[1]); PrintWriter probe = writer(args[2])) {
                for (Case c : CASES) {
                    list.println(String.join("\t", c.id, c.mime, c.encoding, c.limit, c.property, c.availability,
                        String.join(",", c.values)));
                    List<String> data = new ArrayList<>();
                    for (String v : c.values) data.add(Base64.getEncoder().encodeToString(expand(v)));
                    probe.println(String.join("\t", c.id, c.mime.equals("~") ? "~" : hex(c.mime),
                        c.encoding.equals("~") ? "~" : hex(c.encoding), c.limit, c.property, c.availability,
                        String.join(",", data)));
                }
            }
        } else if (args[0].equals("expect")) {
            List<String> cases = Files.readAllLines(Paths.get(args[1]), StandardCharsets.UTF_8);
            List<String> results = Files.readAllLines(Paths.get(args[2]), StandardCharsets.UTF_8);
            try (PrintWriter out = writer(args[3])) {
                for (int i = 0; i < cases.size(); i++) {
                    String id = cases.get(i).split("\t", -1)[0];
                    String[] f = results.get(i).split("\t", -1);
                    if (!f[0].equals(id) || !f[1].equals("ok")) throw new IllegalStateException(results.get(i));
                    StringBuilder line = new StringBuilder(id).append('\t').append(f[2]);
                    for (int v = 3; v < f.length; v++) {
                        byte[] units = Base64.getDecoder().decode(f[v]);
                        line.append('\t');
                        if (units.length <= 128) {
                            for (byte b : units) line.append(String.format("%02x", b & 0xFF));
                            if (units.length == 0) line.append('-');
                        } else {
                            byte[] d = MessageDigest.getInstance("SHA-256").digest(units);
                            line.append('#').append(units.length / 2).append(':');
                            for (int k = 0; k < 8; k++) line.append(String.format("%02x", d[k] & 0xFF));
                        }
                    }
                    out.println(line);
                }
            }
        } else if (args[0].equals("pow")) {
            MessageDigest d = MessageDigest.getInstance("SHA-256");
            ByteArrayOutputStream deltas = new ByteArrayOutputStream();
            for (int n = 1; n <= POW_MAX; n++) {
                for (double e : new double[] {0.3, 0.2}) {
                    long bits = Double.doubleToRawLongBits(Math.pow(n, e));
                    for (int k = 7; k >= 0; k--) d.update((byte) (bits >>> (8 * k)));
                    long delta = bits - Double.doubleToRawLongBits(ownPow(n, e));
                    if (delta < Byte.MIN_VALUE || delta > Byte.MAX_VALUE) throw new IllegalStateException(n + " " + e);
                    deltas.write((int) delta);
                }
            }
            StringBuilder out = new StringBuilder();
            for (byte b : d.digest()) out.append(String.format("%02x", b & 0xFF));
            try (PrintWriter w = writer(args[1])) {
                w.println(out);
            }
            Files.write(Paths.get(args[2]), deltas.toByteArray());
        }
    }

    // ------------------------------------------------------------- Math.pow

    /** The arguments CSVSniffer can pass: row and cell counts within its 20000-character window. */
    static final int POW_MAX = 20000;

    static final double LN2_HI = 6.93147180369123816490e-01;
    static final double LN2_LO = 1.90821492927058770002e-10;
    static final double SQRT2 = 1.4142135623730951;

    /**
     * pow from IEEE basic operations only, so Java and Rust compute it bit
     * for bit alike; Math.pow is HotSpot's intrinsic, which no portable
     * formula reproduces, so the table stores Math.pow's distance from this.
     */
    static double ownPow(int n, double e) {
        return ownExp(e * ownLn(n));
    }

    static double ownLn(int n) {
        long bits = Double.doubleToRawLongBits(n);
        int k = (int) ((bits >>> 52) & 0x7FF) - 1023;
        double m = Double.longBitsToDouble((bits & 0x000FFFFFFFFFFFFFL) | 0x3FF0000000000000L);
        if (m > SQRT2) {
            m = m / 2.0;
            k++;
        }
        double s = (m - 1.0) / (m + 1.0);
        double s2 = s * s;
        double sum = 0.0;
        for (int i = 30; i >= 0; i--) sum = sum * s2 + 1.0 / (2 * i + 1);
        return 2.0 * s * sum + k * LN2_LO + k * LN2_HI;
    }

    static double ownExp(double t) {
        int k = (int) Math.floor(t / (LN2_HI + LN2_LO) + 0.5);
        double r = (t - k * LN2_HI) - k * LN2_LO;
        double sum = 0.0;
        for (int i = 25; i >= 1; i--) sum = 1.0 + sum * r / i;
        return sum * Double.longBitsToDouble((long) (k + 1023) << 52);
    }

    static PrintWriter writer(String path) throws Exception {
        return new PrintWriter(new OutputStreamWriter(new FileOutputStream(path), StandardCharsets.UTF_8));
    }
}
