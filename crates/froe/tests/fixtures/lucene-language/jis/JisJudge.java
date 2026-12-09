// Reads x-JISAutoDetect streams as Lucene 4.7.2's HunspellDictionary does
// — `new BufferedReader(new InputStreamReader(stream, decoder))`, line by
// line, after `skip` bytes read one at a time (the affix file's SET line)
// — over the streams Oak opens for a definition's resource. See README.md.
//
// Usage: java JisJudge <cases.tsv> > vectors.tsv
//
// A case line: case \t <skip> \t <segments>, the segments comma-separated:
// a<count> is <count> filler bytes (see filler()), x<hex> literal bytes.
// Each case is read through four streams, which must agree:
//   bytes    ByteArrayInputStream (a data store record up to the cache
//            size), available() = bytes left;
//   file     FileInputStream (a data store record), available() = left;
//   buffered BufferedInputStream over a FileInputStream;
//   blocks   reads in full, available() = 0 (a block segment value).
// Output: the case line, then `lines \t <hex>|<hex>|...` (or, when that
// is 300 characters or more, `sha256 \t <digest of the part after the
// tab>`) or `error \t <class>`; `mismatch` if the streams disagree.

import java.io.*;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

public class JisJudge {
    public static void main(String[] args) throws Exception {
        Path tmp = Files.createTempFile("jis", ".bin");
        for (String line : Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8)) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] f = line.split("\t", -1);
            int skip = Integer.parseInt(f[1]);
            byte[] data = build(f[2]);
            Files.write(tmp, data);
            String bytes = read(new ByteArrayInputStream(data), skip);
            String file, buffered;
            try (InputStream in = new FileInputStream(tmp.toFile())) { file = read(in, skip); }
            try (InputStream in = new BufferedInputStream(new FileInputStream(tmp.toFile()))) { buffered = read(in, skip); }
            String blocks = read(new Blocks(data), skip);
            System.out.println(line);
            if (!bytes.equals(file) || !bytes.equals(buffered) || !bytes.equals(blocks)) {
                System.out.println("mismatch");
            }
            System.out.println(digest(bytes));
        }
        Files.delete(tmp);
    }

    /** Long line lists by their SHA-256, as hex of the UTF-8 text. */
    static String digest(String outcome) throws Exception {
        if (!outcome.startsWith("lines\t") || outcome.length() < 300) return outcome;
        byte[] d = java.security.MessageDigest.getInstance("SHA-256")
                .digest(outcome.substring(6).getBytes(StandardCharsets.UTF_8));
        StringBuilder b = new StringBuilder("sha256\t");
        for (byte x : d) b.append(String.format("%02x", x & 0xff));
        return b.toString();
    }

    static String read(InputStream in, int skip) {
        try {
            for (int i = 0; i < skip; i++) in.read();
            BufferedReader r = new BufferedReader(new InputStreamReader(in,
                    Charset.forName("x-JISAutoDetect").newDecoder()));
            StringBuilder out = new StringBuilder("lines\t");
            String l;
            boolean first = true;
            while ((l = r.readLine()) != null) {
                if (!first) out.append('|');
                first = false;
                for (int i = 0; i < l.length(); i++) out.append(String.format("%04x", (int) l.charAt(i)));
            }
            return out.toString();
        } catch (Throwable t) {
            Throwable c = t;
            return "error\t" + c.getClass().getName();
        }
    }

    /** Filler: printable ASCII, a newline every 61st byte. */
    static byte filler(int i) {
        return (byte) (i % 61 == 60 ? '\n' : 'a' + i % 26);
    }

    static byte[] build(String segments) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (String s : segments.split(",")) {
            if (s.isEmpty()) continue;
            if (s.charAt(0) == 'a') {
                int n = Integer.parseInt(s.substring(1));
                for (int i = 0; i < n; i++) out.write(filler(i));
            } else {
                for (int i = 1; i < s.length(); i += 2) out.write(Integer.parseInt(s.substring(i, i + 2), 16));
            }
        }
        return out.toByteArray();
    }

    /** Full reads, and available() = 0, as SegmentStream over blocks. */
    static final class Blocks extends InputStream {
        final byte[] data;
        int at;
        Blocks(byte[] data) { this.data = data; }
        @Override public int read() { return at < data.length ? data[at++] & 0xff : -1; }
        @Override public int read(byte[] b, int off, int len) {
            if (len == 0) return 0;
            if (at == data.length) return -1;
            int n = Math.min(len, data.length - at);
            System.arraycopy(data, at, b, off, n);
            at += n;
            return n;
        }
        @Override public int available() { return 0; }
    }
}
