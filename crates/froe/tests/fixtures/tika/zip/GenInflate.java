import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.zip.*;

/**
 * Inflater vectors for froe's zlib/Inflater port: deflate streams the
 * image's java.util.zip.Deflater writes (raw and zlib-wrapped, every level
 * and strategy, flushes, preset dictionaries, trailing bytes), cases that
 * truncate or corrupt them, and for each case the trace of driving the
 * image's java.util.zip.Inflater with fixed input and output chunk sizes.
 *
 * usage: java GenInflate <outdir> <bases> ; java.util.Random(20261209).
 * Writes inflate-bases.bin (u32 BE length + bytes per base) and
 * inflate-cases.txt.
 */
public class GenInflate {
    static Random r = new Random(20261209L);
    static final String[] WORDS = {"the", "office", "text", "paragraph", "<text:p>", "</text:p>",
        "style", "été", "中文", "zip", "deflate", "  ", "\n", "&amp;", "a", "Lorem", "ipsum"};

    static byte[] data() {
        int kind = r.nextInt(7);
        int len = r.nextInt(6) == 0 ? r.nextInt(40000) : r.nextInt(3000);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        switch (kind) {
            case 0: // random bytes
                for (int i = 0; i < len; i++) out.write(r.nextInt(256));
                break;
            case 1: // words
                while (out.size() < len) {
                    byte[] w = WORDS[r.nextInt(WORDS.length)].getBytes(StandardCharsets.UTF_8);
                    out.write(w, 0, w.length);
                    out.write(' ');
                }
                break;
            case 2: // runs
                while (out.size() < len) {
                    int b = r.nextInt(256), n = 1 + r.nextInt(400);
                    for (int i = 0; i < n; i++) out.write(b);
                }
                break;
            case 3: // repeated pattern with long distances
                byte[] p = new byte[1 + r.nextInt(40000)];
                r.nextBytes(p);
                while (out.size() < len) out.write(p, 0, Math.min(p.length, len - out.size() + 1));
                break;
            case 4: // small alphabet
                for (int i = 0; i < len; i++) out.write('a' + r.nextInt(1 + r.nextInt(4)));
                break;
            case 5: // empty or tiny
                for (int i = 0, n = r.nextInt(4); i < n; i++) out.write(r.nextInt(256));
                break;
            default: // xml-ish
                out.write("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content>".getBytes(StandardCharsets.UTF_8), 0, 60);
                while (out.size() < len) {
                    byte[] w = ("<text:p text:style-name=\"P" + r.nextInt(30) + "\">" + WORDS[r.nextInt(WORDS.length)]
                        + r.nextInt(1000) + "</text:p>").getBytes(StandardCharsets.UTF_8);
                    out.write(w, 0, w.length);
                }
        }
        return out.toByteArray();
    }

    static byte[] compress(byte[] in, boolean nowrap, int level, int strategy, int flushes, byte[] dict) {
        Deflater d = new Deflater(level, nowrap);
        d.setStrategy(strategy);
        if (dict != null) d.setDictionary(dict);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[1000];
        int pos = 0;
        int step = flushes == 0 ? Math.max(in.length, 1) : Math.max(1, in.length / (flushes + 1));
        while (pos < in.length) {
            int n = Math.min(step, in.length - pos);
            d.setInput(in, pos, n);
            pos += n;
            int mode = flushes == 0 ? Deflater.NO_FLUSH : (r.nextBoolean() ? Deflater.SYNC_FLUSH : Deflater.FULL_FLUSH);
            if (r.nextInt(5) == 0 && flushes > 0) {
                // change level/strategy mid-stream
                d.setLevel(r.nextInt(10));
            }
            int c;
            do {
                c = d.deflate(buf, 0, buf.length, mode);
                out.write(buf, 0, c);
            } while (c == buf.length || (mode != Deflater.NO_FLUSH && c > 0 && !d.needsInput()));
        }
        d.finish();
        while (!d.finished()) {
            int c = d.deflate(buf);
            out.write(buf, 0, c);
        }
        d.end();
        return out.toByteArray();
    }

    public static void main(String[] args) throws Exception {
        File dir = new File(args[0]);
        dir.mkdirs();
        int bases = Integer.parseInt(args[1]);
        List<byte[]> streams = new ArrayList<>();
        List<Boolean> wraps = new ArrayList<>();
        List<byte[]> dicts = new ArrayList<>();
        int[] strategies = {Deflater.DEFAULT_STRATEGY, Deflater.FILTERED, Deflater.HUFFMAN_ONLY};
        for (int i = 0; i < bases; i++) {
            byte[] in = data();
            boolean nowrap = r.nextInt(3) != 0;
            byte[] dict = null;
            if (!nowrap && r.nextInt(6) == 0) {
                dict = new byte[1 + r.nextInt(300)];
                r.nextBytes(dict);
            }
            byte[] c = compress(in, nowrap, r.nextInt(11) - 1, strategies[r.nextInt(3)],
                r.nextInt(3) == 0 ? 1 + r.nextInt(6) : 0, dict);
            if (r.nextInt(4) == 0) { // trailing bytes after the stream
                byte[] t = new byte[r.nextInt(700)];
                r.nextBytes(t);
                byte[] all = Arrays.copyOf(c, c.length + t.length);
                System.arraycopy(t, 0, all, c.length, t.length);
                c = all;
            }
            if (r.nextInt(40) == 0) { // pure garbage
                c = new byte[r.nextInt(600)];
                r.nextBytes(c);
            }
            streams.add(c);
            wraps.add(nowrap);
            dicts.add(dict);
        }
        // A fixed edge case after the seeded bases (whose draws it leaves as
        // they were): a zlib header with a valid check naming method 7.
        streams.add(new byte[] {0x77, 0x09, 0x63, 0x00, 0x00, 0x00, 0x00, 0x01});
        wraps.add(false);
        dicts.add(null);
        try (DataOutputStream out = new DataOutputStream(new FileOutputStream(new File(dir, "inflate-bases.bin")))) {
            for (byte[] s : streams) { out.writeInt(s.length); out.write(s); }
        }
        int[] inChunks = {1, 2, 7, 64, 512, 4096, Integer.MAX_VALUE};
        int[] outChunks = {1, 3, 257, 258, 512, 1000, 8192, 65536};
        try (PrintWriter w = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "inflate-cases.txt")), StandardCharsets.US_ASCII))) {
            int id = 0;
            for (int b = 0; b < streams.size(); b++) {
                byte[] base = streams.get(b);
                int variants = 3 + r.nextInt(8);
                for (int v = 0; v < variants; v++) {
                    StringBuilder mut = new StringBuilder();
                    byte[] in = base.clone();
                    int kind = v == 0 ? 0 : r.nextInt(4);
                    if (kind == 1 && in.length > 0) { // truncate
                        int k = r.nextInt(in.length);
                        in = Arrays.copyOf(in, k);
                        mut.append("t").append(k);
                    } else if (kind >= 2 && in.length > 0) { // corrupt bytes
                        int n = 1 + r.nextInt(kind == 2 ? 1 : 4);
                        for (int m = 0; m < n; m++) {
                            int i = r.nextInt(in.length), x = 1 + r.nextInt(255);
                            if (r.nextBoolean()) i = r.nextInt(Math.min(in.length, 12));
                            in[i] ^= (byte) x;
                            if (mut.length() > 0) mut.append('+');
                            mut.append("x").append(i).append(':').append(x);
                        }
                    }
                    if (mut.length() == 0) mut.append("-");
                    int ic = inChunks[r.nextInt(inChunks.length)];
                    int oc = outChunks[r.nextInt(outChunks.length)];
                    if ((long) in.length * 2 > 200000 && ic < 64) ic = 512;
                    w.println(id + " " + b + " " + (wraps.get(b) ? 1 : 0) + " " + ic + " " + oc + " " + mut + " | " + run(in, wraps.get(b), ic, oc));
                    id++;
                }
            }
        }
    }

    static String run(byte[] in, boolean nowrap, int inChunk, int outChunk) {
        Inflater inf = new Inflater(nowrap);
        byte[] out = new byte[outChunk];
        CRC32 traceCrc = new CRC32(), outCrc = new CRC32();
        StringBuilder t = new StringBuilder();
        int pos = 0;
        long calls = 0, total = 0;
        String end = "";
        while (true) {
            if (inf.needsInput()) {
                if (pos >= in.length) { end = "E"; break; }
                int c = Math.min(inChunk, in.length - pos);
                inf.setInput(in, pos, c);
                pos += c;
                t.append('I').append(c).append(';');
            }
            int n;
            calls++;
            try {
                n = inf.inflate(out, 0, outChunk);
            } catch (DataFormatException e) {
                t.append('X').append(inf.getBytesRead()).append(',').append(inf.getBytesWritten()).append(',').append(inf.getRemaining()).append(';');
                end = "X";
                break;
            }
            outCrc.update(out, 0, n);
            total += n;
            t.append(n).append(',').append(inf.getRemaining());
            if (inf.finished()) t.append('F');
            if (inf.needsDictionary()) t.append('D');
            t.append(';');
            if (t.length() > 4096) {
                traceCrc.update(t.toString().getBytes(StandardCharsets.US_ASCII));
                t.setLength(0);
            }
            if (inf.finished()) { end = "F"; break; }
            if (inf.needsDictionary()) { end = "D"; break; }
            if (calls > 3000000) { end = "L"; break; }
        }
        traceCrc.update(t.toString().getBytes(StandardCharsets.US_ASCII));
        String result = calls + " " + Long.toHexString(traceCrc.getValue()) + " " + total + " "
            + Long.toHexString(outCrc.getValue()) + " " + inf.getBytesRead() + " " + inf.getBytesWritten() + " "
            + inf.getRemaining() + " " + end + " " + (end.equals("D") ? Integer.toHexString(inf.getAdler()) : "-");
        inf.end();
        return result;
    }
}
