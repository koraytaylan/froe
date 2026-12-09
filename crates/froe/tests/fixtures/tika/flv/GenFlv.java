import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * Writes the FLVParser corpus: FLV files with audio, video and script-data
 * tags whose AMF0 metadata holds every value type FLVParser reads (number,
 * boolean, string, object, ECMA array, strict array, date, undefined) and
 * those it does not (null, reference, long string, unknown markers), keys
 * that collide with Tika's own metadata names, repeated metadata tags,
 * wrong previous-tag sizes, header variants, garbage, and truncated or
 * mutated copies, all from fixed seeds.
 *
 * usage: java GenFlv <out dir>
 */
public class GenFlv {
    static Random rnd = new Random(20261211L);
    static Path out;
    static int count = 0;
    static List<byte[]> valid = new ArrayList<>();
    static final String[] KEYS = {"duration", "width", "height", "videodatarate", "framerate",
        "videocodecid", "audiosamplerate", "audiosamplesize", "stereo", "audiocodecid", "filesize",
        "hasVideo", "hasAudio", "hasMetadata", "metadatacreator", "keyframes", "filepositions", "times",
        "creationdate", "title", "Content-Type", "X-Parsed-By", "dc:title", "", "café", "日本",
        "encoder", "lastkeyframetimestamp", "canSeekToEnd", "cuePoints"};

    public static void main(String[] args) throws Exception {
        out = Paths.get(args[0]);
        Files.createDirectories(out);
        for (int i = 0; i < 230; i++) emit(file(), true);
        garbage();
        List<byte[]> seeds = new ArrayList<>(valid);
        for (int i = 0; i < 230; i++) emit(Mutate.mutate(seeds.get(rnd.nextInt(seeds.size())), rnd), false);
        System.out.println("wrote " + count);
    }

    static void emit(byte[] data, boolean keep) throws IOException {
        if (data.length == 0) return;
        if (keep) valid.add(data);
        String name = String.format("%04d", count++);
        Files.write(out.resolve(name + ".bin"), data);
        Files.write(out.resolve(name + ".type"), "video/x-flv".getBytes("US-ASCII"));
    }

    static void string(DataOutputStream d, String s) throws IOException {
        byte[] b = s.getBytes(StandardCharsets.UTF_8);
        d.writeShort(b.length);
        d.write(b);
    }

    static String key() {
        if (rnd.nextInt(12) == 0) {
            StringBuilder sb = new StringBuilder();
            for (int i = 0; i < 1 + rnd.nextInt(6); i++) sb.append((char) ('a' + rnd.nextInt(26)));
            return sb.toString();
        }
        return KEYS[rnd.nextInt(KEYS.length)];
    }

    static void value(DataOutputStream d, int depth, boolean titleSafe) throws IOException {
        int type = depth > 2 ? new int[]{0, 1, 2, 13}[rnd.nextInt(4)] : new int[]{0, 0, 1, 2, 2, 3, 8, 10, 11, 13, 5, 6, 7, 12, 4, 9}[rnd.nextInt(16)];
        if (titleSafe) type = new int[]{1, 2, 13, 5}[rnd.nextInt(4)];
        d.write(type);
        switch (type) {
            case 0: d.writeDouble(new double[]{0, 1, -1, 0.5, 1e7, 123.456, Double.NaN, 1e-5, 29.97, rnd.nextDouble() * 1e6}[rnd.nextInt(10)]); break;
            case 1: d.write(rnd.nextInt(3)); break;
            case 2: string(d, rnd.nextInt(5) == 0 ? "" : "v" + rnd.nextInt(1000) + (rnd.nextBoolean() ? " é€" : "")); break;
            case 3: {
                int n = rnd.nextInt(4);
                for (int i = 0; i < n; i++) {
                    string(d, key());
                    value(d, depth + 1, false);
                }
                string(d, "");
                d.write(9);
                break;
            }
            case 8: {
                int n = rnd.nextInt(6);
                d.writeInt(rnd.nextInt(10) == 0 ? n + 1 : n);
                for (int i = 0; i < n; i++) {
                    String k = key();
                    string(d, k);
                    value(d, depth + 1, k.equals("dc:title"));
                }
                if (rnd.nextBoolean()) {
                    string(d, "");
                    d.write(9);
                }
                break;
            }
            case 10: {
                int n = rnd.nextInt(4);
                d.writeInt(n);
                for (int i = 0; i < n; i++) value(d, depth + 1, false);
                break;
            }
            case 11:
                d.writeDouble(rnd.nextInt(2000000) * 1e6);
                d.writeShort(rnd.nextInt(100));
                break;
            case 7: d.writeShort(rnd.nextInt(5)); break;
            case 12: d.writeInt(3); d.writeBytes("abc"); break;
            default:
        }
    }

    static byte[] script() throws IOException {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        DataOutputStream d = new DataOutputStream(o);
        if (rnd.nextInt(8) == 0) {
            value(d, 0, false);
        } else {
            d.write(2);
            string(d, "onMetaData");
        }
        int kind = rnd.nextInt(10);
        if (kind < 6) {
            d.write(8);
            int n = rnd.nextInt(12);
            d.writeInt(n);
            for (int i = 0; i < n; i++) {
                String k = key();
                string(d, k);
                value(d, 1, k.equals("dc:title"));
            }
            string(d, "");
            d.write(9);
        } else if (kind < 8) {
            d.write(3);
            int n = rnd.nextInt(8);
            for (int i = 0; i < n; i++) {
                String k = key();
                string(d, k);
                value(d, 1, k.equals("dc:title"));
            }
            string(d, "");
            d.write(9);
        } else {
            value(d, 0, false);
        }
        return o.toByteArray();
    }

    static byte[] file() throws IOException {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        DataOutputStream d = new DataOutputStream(o);
        d.writeBytes(rnd.nextInt(30) == 0 ? "FLW" : "FLV");
        d.write(rnd.nextInt(30) == 0 ? 2 : 1);
        d.write(new int[]{0, 1, 4, 5, 0xFF}[rnd.nextInt(5)]);
        d.writeInt(rnd.nextInt(30) == 0 ? 10 : 9);
        d.writeInt(rnd.nextInt(30) == 0 ? 7 : 0);
        int tags = rnd.nextInt(5);
        for (int t = 0; t < tags; t++) {
            int type = new int[]{0x12, 0x12, 8, 9, 0x12, 0x55}[rnd.nextInt(6)];
            byte[] body;
            if (type == 0x12) {
                body = script();
            } else {
                body = new byte[rnd.nextInt(40)];
                rnd.nextBytes(body);
            }
            int len = body.length;
            if (rnd.nextInt(15) == 0) len += 5;
            d.write(type);
            d.write(len >> 16);
            d.write(len >> 8);
            d.write(len);
            d.writeInt(rnd.nextInt(100000));
            d.write(0);
            d.write(0);
            d.write(0);
            d.write(body);
            int prev = rnd.nextInt(12) == 0 ? len + 7 : len + 11;
            if (rnd.nextInt(20) != 0) d.writeInt(prev);
        }
        return o.toByteArray();
    }

    static void garbage() throws IOException {
        emit("hello garbage\n".getBytes(), false);
        byte[] head = {'F', 'L', 'V', 1, 5, 0, 0, 0, 9, 0, 0, 0, 0};
        for (int len = 1; len <= head.length; len++) emit(Arrays.copyOf(head, len), false);
    }
}
