import java.io.*;
import java.nio.charset.Charset;
import java.nio.file.*;
import java.util.*;

/**
 * Writes the Mp3Parser corpus: ID3v2.2, v2.3 and v2.4 tags with every frame
 * Tika reads (title, artist, album artist, album, year, date, composer,
 * comment, track, disc, compilation, genre) in every text encoding
 * (ISO-8859-1, UTF-16 with either byte-order mark or a naked one,
 * UTF-16BE, UTF-8, and no encoding byte), comment descriptions with single
 * and double terminators, genre references, extended headers, unknown
 * versions, oversized and truncated tags and frames; ID3v1 and v1.1 tags;
 * Lyrics3 v2 blocks; bodies without an MPEG frame sync and bodies with
 * valid MPEG audio frames; garbage, and truncated or mutated copies — all
 * from fixed seeds.
 *
 * usage: java GenMp3 <out dir>
 */
public class GenMp3 {
    static Random rnd = new Random(20261212L);
    static Path out;
    static int count = 0;
    static List<byte[]> valid = new ArrayList<>();
    static final String[] WORDS = {"Song", "Title", "Ballad", "café", "naïve", "Ångström",
        "日本語", "АБВ", "🎵", "Rock", "Live", "Mix", "ÿþ", "Tab\tbed",
        "Line\nbreak", "(17)", "  spaced  "};

    public static void main(String[] args) throws Exception {
        out = Paths.get(args[0]);
        Files.createDirectories(out);
        for (int i = 0; i < 380; i++) emit(file(), true);
        garbage();
        List<byte[]> seeds = new ArrayList<>(valid);
        for (int i = 0; i < 320; i++) emit(Mutate.mutate(seeds.get(rnd.nextInt(seeds.size())), rnd), false);
        System.out.println("wrote " + count);
    }

    static void emit(byte[] data, boolean keep) throws IOException {
        if (data.length == 0) return;
        if (keep) valid.add(data);
        String name = String.format("%04d", count++);
        Files.write(out.resolve(name + ".bin"), data);
        Files.write(out.resolve(name + ".type"), "audio/mpeg".getBytes("US-ASCII"));
    }

    static String words() {
        StringBuilder sb = new StringBuilder();
        int n = rnd.nextInt(4);
        for (int i = 0; i < n; i++) {
            if (i > 0) sb.append(' ');
            sb.append(WORDS[rnd.nextInt(WORDS.length)]);
        }
        if (rnd.nextInt(6) == 0) sb.append(rnd.nextInt(3000));
        return sb.toString();
    }

    static byte[] enc(String s, int encoding, boolean le) {
        switch (encoding) {
            case 0: return s.getBytes(Charset.forName("ISO-8859-1"));
            case 1: {
                byte[] b = s.getBytes(Charset.forName(le ? "UTF-16LE" : "UTF-16BE"));
                byte[] bom = le ? new byte[]{(byte) 0xFF, (byte) 0xFE} : new byte[]{(byte) 0xFE, (byte) 0xFF};
                return cat(bom, b);
            }
            case 2: return s.getBytes(Charset.forName("UTF-16BE"));
            default: return s.getBytes(Charset.forName("UTF-8"));
        }
    }

    static byte[] cat(byte[]... parts) {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        for (byte[] p : parts) bos.write(p, 0, p.length);
        return bos.toByteArray();
    }

    static byte[] terminator(int encoding) {
        int n = rnd.nextInt(3);
        boolean wide = encoding == 1 || encoding == 2;
        return new byte[n * (wide ? 2 : 1)];
    }

    static byte[] textFrame(String value) {
        int kind = rnd.nextInt(12);
        if (kind == 0) return new byte[0];
        if (kind == 1) return new byte[]{0};
        if (kind == 2) return new byte[]{1, (byte) (rnd.nextBoolean() ? 0xFF : 0xFE), (byte) (rnd.nextBoolean() ? 0xFE : 0xFF)};
        if (kind == 3) return cat(enc(value, 0, false), new byte[rnd.nextInt(2)]); // no encoding byte
        int encoding = rnd.nextInt(4);
        if (encoding == 3 && rnd.nextInt(5) == 0) encoding = 0;
        return cat(new byte[]{(byte) encoding}, enc(value, encoding, rnd.nextBoolean()), terminator(encoding));
    }

    static byte[] commentFrame() {
        int encoding = rnd.nextInt(14) == 0 ? 7 : rnd.nextInt(4);
        boolean le = rnd.nextBoolean();
        int e = encoding > 3 ? 0 : encoding;
        String lang = new String[]{"eng", "deu", "\0\0\0", "XXX"}[rnd.nextInt(4)];
        byte[] desc = enc(rnd.nextInt(3) == 0 ? "" : words(), e, le);
        byte[] sep = (e == 1 || e == 2) ? new byte[rnd.nextInt(4) == 0 ? 3 : 2] : new byte[1];
        byte[] text = enc(words(), e, le);
        int shape = rnd.nextInt(10);
        if (shape == 0) return new byte[0];
        if (shape == 1) return new byte[]{(byte) e, 'e', 'n'};
        if (shape == 2) return cat(new byte[]{(byte) encoding}, lang.getBytes(), text);
        if (shape == 3) return cat(new byte[]{(byte) encoding}, lang.getBytes(), desc, new byte[]{0});
        return cat(new byte[]{(byte) encoding}, lang.getBytes(), desc, sep, text);
    }

    static String genre() {
        return new String[]{"Rock", "(17)", "(17)Rock", "Pop (13)", "(255)", "(-1)", "(abc)", ")(", "(9999999999)",
            "(+5)", "( 5)", "(٣)", "Jazz)(", "(126)", "(125)", ""}[rnd.nextInt(16)];
    }

    static byte[] frame(int version, String id, byte[] data) {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        String name = id;
        if (version == 2) name = id.length() == 3 ? id : id.substring(0, 3);
        o.write(name.getBytes(), 0, name.length());
        int size = data.length;
        if (rnd.nextInt(40) == 0) size += 1000;
        if (rnd.nextInt(60) == 0) size = -5;
        if (version == 2) {
            o.write(size >> 16);
            o.write(size >> 8);
            o.write(size);
        } else {
            o.write(size >> 24);
            o.write(size >> 16);
            o.write(size >> 8);
            o.write(size);
            o.write(0);
            o.write(rnd.nextInt(10) == 0 ? 0x40 : 0);
        }
        o.write(data, 0, data.length);
        return o.toByteArray();
    }

    static byte[] id3v2(int version) {
        ByteArrayOutputStream body = new ByteArrayOutputStream();
        String[][] ids = version == 2
            ? new String[][]{{"TT2"}, {"TP1"}, {"TP2"}, {"TAL"}, {"TYE"}, {"TCM"}, {"COM"}, {"TRK"}, {"TPA"}, {"TCO"}, {"TXX"}, {"PIC"}}
            : new String[][]{{"TIT2"}, {"TPE1"}, {"TPE2"}, {"TALB"}, {"TYER"}, {"TDRC"}, {"TCOM"}, {"COMM"}, {"TRCK"}, {"TPOS"}, {"TCMP"}, {"TCON"}, {"TXXX"}, {"APIC"}, {"PRIV"}};
        int frames = rnd.nextInt(9);
        for (int f = 0; f < frames; f++) {
            String id = ids[rnd.nextInt(ids.length)][0];
            byte[] data;
            if (id.startsWith("COM")) {
                data = commentFrame();
            } else if (id.equals("TCON") || id.equals("TCO")) {
                data = textFrame(genre());
            } else if (id.equals("TRCK") || id.equals("TRK") || id.equals("TPOS") || id.equals("TPA")) {
                data = textFrame(rnd.nextInt(20) + (rnd.nextBoolean() ? "/" + rnd.nextInt(20) : ""));
            } else if (id.equals("TYER") || id.equals("TDRC") || id.equals("TYE")) {
                data = textFrame(rnd.nextBoolean() ? "" + (1950 + rnd.nextInt(70)) : "2004-05-06");
            } else if (id.startsWith("TCMP")) {
                data = textFrame(rnd.nextBoolean() ? "1" : "0");
            } else if (id.startsWith("APIC") || id.startsWith("PIC") || id.startsWith("PRIV")) {
                data = new byte[rnd.nextInt(30)];
                rnd.nextBytes(data);
            } else {
                data = textFrame(words());
            }
            byte[] fr = frame(version, id, data);
            body.write(fr, 0, fr.length);
        }
        int padding = rnd.nextInt(3) == 0 ? rnd.nextInt(40) : 0;
        body.write(new byte[padding], 0, padding);
        byte[] b = body.toByteArray();
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        o.write('I');
        o.write('D');
        o.write('3');
        o.write(version);
        o.write(0);
        int flags = rnd.nextInt(10) == 0 ? 0x02 : rnd.nextInt(10) == 0 ? 0x80 : 0;
        o.write(flags);
        int size = b.length;
        if (rnd.nextInt(25) == 0) size += 30;
        if (rnd.nextInt(40) == 0) size = 0x0FFFFFFF;
        o.write((size >> 21) & 0x7F);
        o.write((size >> 14) & 0x7F);
        o.write((size >> 7) & 0x7F);
        o.write(size & 0x7F);
        if ((flags & 0x02) != 0) {
            int ext = rnd.nextInt(8) == 0 ? -1 : rnd.nextInt(10);
            o.write(ext >> 24);
            o.write(ext >> 16);
            o.write(ext >> 8);
            o.write(ext);
            byte[] x = new byte[Math.max(0, ext)];
            o.write(x, 0, x.length);
        }
        o.write(b, 0, b.length);
        return o.toByteArray();
    }

    static byte[] id3v1() {
        byte[] t = new byte[128];
        t[0] = 'T';
        t[1] = 'A';
        t[2] = 'G';
        put(t, 3, 30, words());
        put(t, 33, 30, words());
        put(t, 63, 30, words());
        put(t, 93, 4, rnd.nextBoolean() ? "" + (1950 + rnd.nextInt(70)) : "");
        put(t, 97, rnd.nextBoolean() ? 28 : 30, words());
        if (rnd.nextBoolean()) {
            t[125] = 0;
            t[126] = (byte) rnd.nextInt(256);
        }
        if (rnd.nextInt(5) == 0) t[3 + rnd.nextInt(30)] = (byte) (0x80 + rnd.nextInt(128));
        t[127] = (byte) (rnd.nextInt(4) == 0 ? 126 + rnd.nextInt(130) : rnd.nextInt(126));
        return t;
    }

    static void put(byte[] t, int at, int len, String s) {
        byte[] b = s.getBytes(Charset.forName("ISO-8859-1"));
        int pad = rnd.nextInt(3) == 0 ? rnd.nextInt(3) : 0;
        for (int i = 0; i < len; i++) {
            int j = i - pad;
            t[at + i] = j >= 0 && j < b.length ? b[j] : (pad > 0 && i < pad ? (byte) ' ' : 0);
        }
    }

    static byte[] lyrics3() {
        StringBuilder fields = new StringBuilder();
        int n = 1 + rnd.nextInt(3);
        for (int i = 0; i < n; i++) {
            String id = new String[]{"IND", "LYR", "INF", "EAL", "EAR", "ETT", "LYR"}[rnd.nextInt(7)];
            String value = id.equals("IND") ? "10" : id.equals("LYR") ? (rnd.nextBoolean() ? "[00:01]Hello\r\n[00:02]World" : "Line one\r\nLine two\u0001") : words().replaceAll("[^\\x20-\\x7e]", "x");
            int len = value.length();
            if (rnd.nextInt(15) == 0) len = 99999;
            if (rnd.nextInt(20) == 0) len = 0;
            fields.append(id).append(String.format(rnd.nextInt(20) == 0 ? "%5s" : "%05d", len)).append(value);
        }
        String body = "LYRICSBEGIN" + fields;
        int size = body.length();
        if (rnd.nextInt(12) == 0) size = rnd.nextInt(30000);
        String sizeStr = rnd.nextInt(20) == 0 ? "00x123" : String.format("%06d", size);
        return (body + sizeStr + "LYRICS200").getBytes(Charset.forName("ISO-8859-1"));
    }

    static byte[] audioBody() {
        int kind = rnd.nextInt(10);
        int n = rnd.nextInt(kind == 0 ? 12000 : 300);
        byte[] b = new byte[n];
        rnd.nextBytes(b);
        for (int i = 0; i < n; i++) if (b[i] == (byte) 0xFF) b[i] = (byte) (rnd.nextInt(4) == 0 ? 0xFF : 0x7F);
        // make the remaining syncs invalid unless this body is meant to hold audio
        for (int i = 0; i + 1 < n; i++) {
            if (b[i] == (byte) 0xFF && kind > 1) b[i + 1] = (byte) (b[i + 1] & 0x1F);
        }
        if (kind == 1) {
            // a valid MPEG-1 layer III frame header (128 kbit/s, 44.1 kHz)
            byte[] header = {(byte) 0xFF, (byte) 0xFB, (byte) 0x90, (byte) (rnd.nextBoolean() ? 0x64 : 0xC4)};
            int at = n == 0 ? 0 : rnd.nextInt(n);
            byte[] o = new byte[n + 4 + 413];
            System.arraycopy(b, 0, o, 0, at);
            System.arraycopy(header, 0, o, at, 4);
            System.arraycopy(b, at, o, at + 4 + 413, n - at);
            return o;
        }
        return b;
    }

    static byte[] file() {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        int tags = rnd.nextInt(10) == 0 ? 2 + rnd.nextInt(2) : rnd.nextInt(5) == 0 ? 0 : 1;
        for (int t = 0; t < tags; t++) {
            int version = rnd.nextInt(15) == 0 ? new int[]{0, 1, 5, 0xFF}[rnd.nextInt(4)] : 2 + rnd.nextInt(3);
            byte[] tag = id3v2(version);
            o.write(tag, 0, tag.length);
        }
        byte[] body = audioBody();
        o.write(body, 0, body.length);
        if (rnd.nextInt(4) == 0) {
            byte[] l = lyrics3();
            o.write(l, 0, l.length);
        }
        if (rnd.nextInt(2) == 0) {
            byte[] v1 = id3v1();
            o.write(v1, 0, v1.length);
        }
        return o.toByteArray();
    }

    static void garbage() throws IOException {
        emit("hello garbage\n".getBytes(), false);
        byte[] head = {'I', 'D', '3', 3, 0, 0, 0, 0, 0, 20, 'T', 'I', 'T', '2', 0, 0, 0, 3, 0, 0, 0, 'h', 'i'};
        for (int len = 1; len <= head.length; len++) emit(Arrays.copyOf(head, len), false);
        emit(new byte[]{(byte) 0xFF}, false);
        emit(new byte[]{'a', (byte) 0xFF}, false);
        emit(new byte[]{(byte) 0xFF, (byte) 0xFB}, false);
        emit(new byte[]{(byte) 0xFF, (byte) 0xFB, (byte) 0x90, 0x64}, false);
    }
}
