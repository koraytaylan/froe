import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.zip.*;

/**
 * ZipInputStream vectors for froe's port: archives the image's
 * ZipOutputStream writes and hand-built ones (sizes in the local header,
 * descriptors with and without signature, ZIP64 extra fields, encrypted
 * and unknown-method entries, STORED entries with descriptors, wrong CRCs
 * and sizes, malformed names, garbage), then cases that truncate or
 * corrupt them, each read with the image's java.util.zip.ZipInputStream
 * over a ByteArrayInputStream with a fixed read size.
 *
 * usage: java GenZip <outdir> <archives> ; java.util.Random(20261210).
 * Writes zip-archives.bin (u32 BE length + bytes) and zip-cases.txt.
 */
public class GenZip {
    static Random r = new Random(20261210L);
    static final String[] NAMES = {"mimetype", "content.xml", "styles.xml", "meta.xml", "META-INF/manifest.xml",
        "Pictures/1.png", "Thumbnails/thumbnail.png", "dir/", "a", "été.txt", "中文/x.xml", ""};

    static byte[] data() {
        int len = r.nextInt(8) == 0 ? r.nextInt(9000) : r.nextInt(1200);
        byte[] b = new byte[len];
        if (r.nextBoolean()) { r.nextBytes(b); return b; }
        for (int i = 0; i < len; i++) b[i] = (byte) ("<p>text </p>\n".charAt(r.nextInt(13)));
        return b;
    }

    static byte[] deflate(byte[] in, int level) {
        Deflater d = new Deflater(level, true);
        d.setInput(in);
        d.finish();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[4096];
        while (!d.finished()) out.write(buf, 0, d.deflate(buf));
        d.end();
        return out.toByteArray();
    }

    static void le16(ByteArrayOutputStream o, int v) { o.write(v); o.write(v >>> 8); }
    static void le32(ByteArrayOutputStream o, long v) { le16(o, (int) v & 0xffff); le16(o, (int) (v >>> 16) & 0xffff); }
    static void le64(ByteArrayOutputStream o, long v) { le32(o, v & 0xffffffffL); le32(o, v >>> 32); }

    static long crc(byte[] b) { CRC32 c = new CRC32(); c.update(b); return c.getValue(); }

    /** One hand-built local entry. */
    static void local(ByteArrayOutputStream o, byte[] name, byte[] content, int quirk) {
        int method = r.nextInt(3) == 0 ? 0 : 8;
        int flag = 0;
        byte[] payload = method == 8 ? deflate(content, r.nextInt(10)) : content;
        long crc = crc(content), csize = payload.length, size = content.length;
        boolean descriptor = false, sigDescriptor = r.nextBoolean(), zip64 = false;
        switch (quirk) {
            case 1: if (method == 8) { flag |= 8; descriptor = true; } break;
            case 2: flag |= 1; break;                       // encrypted
            case 3: method = 1 + r.nextInt(20); if (method == 8) method = 12; break; // unknown method
            case 4: flag |= 8; descriptor = true; method = 0; payload = content; csize = size; break; // STORED + descriptor
            case 5: crc ^= 1 + r.nextInt(1000); break;         // wrong CRC
            case 6: size += r.nextInt(5) - 2; break;           // wrong size
            case 7: csize += r.nextInt(5) - 2; break;          // wrong compressed size
            case 8: zip64 = true; break;                       // ZIP64 sizes in the extra field
            case 9: flag |= 0x800; break;                      // UTF-8 flag
            case 10: if (method == 8) { flag |= 8; descriptor = true; crc ^= 7; } break;
            default:
        }
        le32(o, 0x04034b50L);
        le16(o, 20);
        le16(o, flag);
        le16(o, method);
        le32(o, r.nextInt());
        ByteArrayOutputStream extra = new ByteArrayOutputStream();
        if (zip64) {
            le16(extra, 1); le16(extra, 16); le64(extra, size); le64(extra, csize);
        }
        if (r.nextInt(4) == 0) { // extended timestamp / unknown extra
            le16(extra, r.nextBoolean() ? 0x5455 : 0xcafe);
            int n = r.nextInt(9);
            le16(extra, n);
            for (int i = 0; i < n; i++) extra.write(r.nextInt(256));
        }
        if (descriptor) { le32(o, 0); le32(o, 0); le32(o, 0); }
        else if (zip64) { le32(o, crc); le32(o, 0xffffffffL); le32(o, 0xffffffffL); }
        else { le32(o, crc); le32(o, csize); le32(o, size); }
        le16(o, name.length);
        le16(o, extra.size());
        o.write(name, 0, name.length);
        o.write(extra.toByteArray(), 0, extra.size());
        o.write(payload, 0, payload.length);
        if (descriptor) {
            if (sigDescriptor) le32(o, 0x08074b50L);
            le32(o, crc); le32(o, csize); le32(o, size);
        }
    }

    static byte[] handBuilt() {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        if (r.nextInt(15) == 0) { for (int i = r.nextInt(40); i > 0; i--) o.write(r.nextInt(256)); }
        int entries = r.nextInt(6);
        for (int e = 0; e < entries; e++) {
            byte[] name;
            if (r.nextInt(12) == 0) { // not UTF-8 (cp437/latin-1 style) or random
                name = new byte[1 + r.nextInt(10)];
                r.nextBytes(name);
            } else {
                name = NAMES[r.nextInt(NAMES.length)].getBytes(StandardCharsets.UTF_8);
            }
            int quirk = r.nextInt(3) == 0 ? 0 : r.nextInt(11);
            local(o, name, data(), quirk);
        }
        if (r.nextBoolean()) {
            le32(o, 0x02014b50L);
            for (int i = 0; i < 42; i++) o.write(0);
        }
        le32(o, 0x06054b50L);
        for (int i = 0; i < 18; i++) o.write(0);
        return o.toByteArray();
    }

    static byte[] written() throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        ZipOutputStream z = new ZipOutputStream(bytes);
        int entries = r.nextInt(7);
        Set<String> seen = new HashSet<>();
        for (int e = 0; e < entries; e++) {
            String name = NAMES[r.nextInt(NAMES.length - 1)];
            if (!seen.add(name)) continue;
            byte[] content = name.endsWith("/") ? new byte[0] : data();
            ZipEntry entry = new ZipEntry(name);
            if (r.nextInt(3) == 0) {
                entry.setMethod(ZipEntry.STORED);
                entry.setSize(content.length);
                entry.setCompressedSize(content.length);
                entry.setCrc(crc(content));
            } else {
                z.setLevel(r.nextInt(10));
            }
            if (r.nextInt(5) == 0) entry.setComment("c");
            z.putNextEntry(entry);
            z.write(content);
            z.closeEntry();
        }
        z.finish();
        return bytes.toByteArray();
    }

    static String hex(String s) {
        StringBuilder b = new StringBuilder();
        for (byte x : s.getBytes(StandardCharsets.UTF_8)) b.append(String.format("%02x", x & 0xff));
        return b.toString();
    }

    static String read(byte[] data, int chunk) {
        StringBuilder result = new StringBuilder();
        ZipInputStream zip = new ZipInputStream(new ByteArrayInputStream(data));
        byte[] buffer = new byte[chunk];
        while (true) {
            ZipEntry entry;
            try {
                entry = zip.getNextEntry();
            } catch (Exception e) {
                return result.append('!').append(e.getClass().getName()).toString();
            }
            if (entry == null) return result.append("END").toString();
            result.append('[').append(hex(entry.getName())).append('|').append(entry.getMethod());
            CRC32 crc = new CRC32();
            long total = 0, reads = 0;
            while (true) {
                int n;
                try {
                    n = zip.read(buffer, 0, chunk);
                } catch (Exception e) {
                    return result.append('|').append(total).append('|').append(Long.toHexString(crc.getValue()))
                        .append('|').append(reads).append('!').append(e.getClass().getName()).append(']').toString();
                }
                if (n == -1) break;
                crc.update(buffer, 0, n);
                total += n;
                reads++;
            }
            result.append('|').append(total).append('|').append(Long.toHexString(crc.getValue())).append('|').append(reads).append(']');
        }
    }

    public static void main(String[] args) throws Exception {
        File dir = new File(args[0]);
        dir.mkdirs();
        int count = Integer.parseInt(args[1]);
        List<byte[]> archives = new ArrayList<>();
        for (int i = 0; i < count; i++) archives.add(r.nextInt(3) == 0 ? written() : handBuilt());
        try (DataOutputStream out = new DataOutputStream(new FileOutputStream(new File(dir, "zip-archives.bin")))) {
            for (byte[] a : archives) { out.writeInt(a.length); out.write(a); }
        }
        int[] chunks = {1, 5, 100, 512, 513, 8192, 65536};
        try (PrintWriter w = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "zip-cases.txt")), StandardCharsets.US_ASCII))) {
            int id = 0;
            for (int a = 0; a < archives.size(); a++) {
                byte[] base = archives.get(a);
                for (int v = 0, n = 2 + r.nextInt(5); v < n; v++) {
                    byte[] in = base.clone();
                    StringBuilder mut = new StringBuilder();
                    int kind = v == 0 ? 0 : r.nextInt(3);
                    if (kind == 1 && in.length > 0) {
                        int k = r.nextInt(in.length);
                        in = Arrays.copyOf(in, k);
                        mut.append('t').append(k);
                    } else if (kind == 2 && in.length > 0) {
                        for (int m = 0, mm = 1 + r.nextInt(3); m < mm; m++) {
                            int i = r.nextInt(in.length), x = 1 + r.nextInt(255);
                            in[i] ^= (byte) x;
                            if (mut.length() > 0) mut.append('+');
                            mut.append('x').append(i).append(':').append(x);
                        }
                    }
                    if (mut.length() == 0) mut.append('-');
                    int chunk = chunks[r.nextInt(chunks.length)];
                    w.println(id++ + " " + a + " " + chunk + " " + mut + " | " + read(in, chunk));
                }
            }
        }
    }
}
