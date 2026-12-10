import java.awt.color.*;
import java.awt.image.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.Consumer;
import javax.imageio.*;
import javax.imageio.metadata.*;
import javax.imageio.plugins.jpeg.*;
import javax.imageio.stream.*;
import org.apache.pdfbox.cos.*;
import org.apache.pdfbox.filter.*;
import org.w3c.dom.*;

/**
 * DCTDecode vectors from the image's PDFBox 2.0.35 / JDK libjpeg.
 * java GenPdfDct <dir>: writes dir/vectors.txt, dir/info.txt, dir/probe.txt, dir/bases/*.jpg.
 * Lines: B|id|hex  and  V|input|result, input = hex or @id;edits
 * (;tN truncate, ;xP,V xor, ;pHEX prefix, ;aHEX append), result =
 * OK:len:md5 | IO:message | RT:Throwable.toString() | TO (timeout).
 */
public class GenPdfDct {
    static final Random R = new Random(20261210L);
    static PrintWriter out, info, probe;
    static File dir;
    static final Map<String, byte[]> bases = new LinkedHashMap<>();
    static final Map<String, Integer> counts = new TreeMap<>();
    static final Map<String, Integer> msgs = new HashMap<>();
    static ExecutorService ex = newEx();
    static int derivedCounter = 0;
    static int vectors = 0;

    static ExecutorService newEx() {
        return Executors.newSingleThreadExecutor(r -> {
            Thread t = new Thread(r);
            t.setDaemon(true);
            return t;
        });
    }

    // ---------------------------------------------------------------- utils

    static String hex(byte[] b) {
        StringBuilder s = new StringBuilder(b.length * 2);
        for (byte x : b) {
            s.append(Character.forDigit((x >> 4) & 15, 16)).append(Character.forDigit(x & 15, 16));
        }
        return s.toString();
    }

    static byte[] h(String hex) {
        hex = hex.replace(" ", "");
        byte[] b = new byte[hex.length() / 2];
        for (int i = 0; i < b.length; i++) {
            b[i] = (byte) Integer.parseInt(hex.substring(2 * i, 2 * i + 2), 16);
        }
        return b;
    }

    static byte[] md5(byte[] b) throws Exception {
        return MessageDigest.getInstance("MD5").digest(b);
    }

    static String esc(String s) {
        return s.replace("\n", "\\n").replace("|", "\\x7c");
    }

    static byte[] cat(byte[]... parts) {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        for (byte[] p : parts) {
            o.write(p, 0, p.length);
        }
        return o.toByteArray();
    }

    static byte[] ins(byte[] b, int pos, byte[] seg) {
        return cat(Arrays.copyOfRange(b, 0, pos), seg, Arrays.copyOfRange(b, pos, b.length));
    }

    static byte[] seg(int marker, byte[] payload) {
        int len = payload.length + 2;
        return cat(new byte[] {(byte) 0xFF, (byte) marker, (byte) (len >> 8), (byte) len}, payload);
    }

    static byte[] ascii(String s) {
        return s.getBytes(StandardCharsets.ISO_8859_1);
    }

    static byte[] rnd(int n) {
        byte[] b = new byte[n];
        R.nextBytes(b);
        return b;
    }

    static byte[] fill(int n, int v) {
        byte[] b = new byte[n];
        Arrays.fill(b, (byte) v);
        return b;
    }

    /** Header segments up to and including SOS: {pos, marker, totalLength}. */
    static List<int[]> segs(byte[] b) {
        List<int[]> l = new ArrayList<>();
        int p = 2;
        while (p + 4 <= b.length) {
            if ((b[p] & 255) != 0xFF) {
                break;
            }
            int m = b[p + 1] & 255;
            int len = ((b[p + 2] & 255) << 8) | (b[p + 3] & 255);
            l.add(new int[] {p, m, len + 2});
            if (m == 0xDA) {
                break;
            }
            p += 2 + len;
        }
        return l;
    }

    static int find(byte[] b, int marker) {
        for (int[] s : segs(b)) {
            if (s[1] == marker) {
                return s[0];
            }
        }
        return -1;
    }

    static int sofPos(byte[] b) {
        for (int[] s : segs(b)) {
            int m = s[1];
            if (m >= 0xC0 && m <= 0xCF && m != 0xC4 && m != 0xC8 && m != 0xCC) {
                return s[0];
            }
        }
        return -1;
    }

    /** Position just after the leading APP0 (if any), else after SOI. */
    static int afterApp0(byte[] b) {
        List<int[]> l = segs(b);
        if (!l.isEmpty() && l.get(0)[1] == 0xE0) {
            return l.get(0)[0] + l.get(0)[2];
        }
        return 2;
    }

    // ------------------------------------------------------------- running

    static String decodeRes(byte[] in) {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        try {
            FilterFactory.INSTANCE.getFilter(COSName.DCT_DECODE)
                .decode(new ByteArrayInputStream(in), o, new COSDictionary(), 0);
            return "OK:" + o.size() + ":" + hex(md5(o.toByteArray()));
        } catch (IOException e) {
            return "IO:" + esc(String.valueOf(e.getMessage()));
        } catch (Throwable t) {
            return "RT:" + esc(t.toString());
        }
    }

    static byte[] decodeRaw(byte[] in) throws IOException {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        FilterFactory.INSTANCE.getFilter(COSName.DCT_DECODE)
            .decode(new ByteArrayInputStream(in), o, new COSDictionary(), 0);
        return o.toByteArray();
    }

    static String result(byte[] in) {
        Future<String> f = ex.submit(() -> decodeRes(in));
        try {
            return f.get(300, TimeUnit.SECONDS);
        } catch (TimeoutException e) {
            f.cancel(true);
            ex = newEx();
            return "TO";
        } catch (Exception e) {
            return "ERR:" + esc(e.toString());
        }
    }

    static void vec(String spec, byte[] data) {
        String r = result(data);
        out.println("V|" + spec + "|" + r);
        vectors++;
        String kind = r.startsWith("OK") ? "OK" : r.startsWith("IO") ? "IO" : r.startsWith("RT") ? "RT" : r;
        counts.merge(kind, 1, Integer::sum);
        if (!r.startsWith("OK")) {
            msgs.merge(r, 1, Integer::sum);
        }
        if (vectors % 100 == 0) {
            out.flush();
            System.out.println(vectors + " vectors");
        }
    }

    static String base(String id, byte[] b, String desc) throws IOException {
        if (bases.containsKey(id)) {
            id = id + "_" + (++derivedCounter);
        }
        bases.put(id, b);
        out.println("B|" + id + "|" + hex(b));
        try (FileOutputStream f = new FileOutputStream(new File(dir, "bases/" + id + ".jpg"))) {
            f.write(b);
        }
        info.println(id + "\t" + b.length + "\t" + desc);
        return id;
    }

    /** Base plus its intact vector. */
    static String baseVec(String id, byte[] b, String desc) throws IOException {
        id = base(id, b, desc);
        vec("@" + id, b);
        return id;
    }

    /** The spec of d relative to base id, or a new base. */
    static String derived(String id, byte[] d, String desc) throws IOException {
        byte[] b = bases.get(id);
        if (d.length == b.length) {
            StringBuilder s = new StringBuilder("@" + id);
            int n = 0;
            for (int i = 0; i < b.length; i++) {
                if (b[i] != d[i]) {
                    s.append(";x").append(i).append(',').append(Integer.toHexString((b[i] ^ d[i]) & 255));
                    n++;
                }
            }
            if (n <= 64) {
                return s.toString();
            }
        } else if (d.length < b.length && Arrays.equals(Arrays.copyOf(b, d.length), d)) {
            return "@" + id + ";t" + d.length;
        } else if (d.length > b.length) {
            if (Arrays.equals(Arrays.copyOf(d, b.length), b)) {
                return "@" + id + ";a" + hex(Arrays.copyOfRange(d, b.length, d.length));
            }
            if (Arrays.equals(Arrays.copyOfRange(d, d.length - b.length, d.length), b)) {
                return "@" + id + ";p" + hex(Arrays.copyOf(d, d.length - b.length));
            }
        }
        return "@" + base(id + "_d", d, desc);
    }

    static void dvec(String id, byte[] d, String desc) throws IOException {
        vec(derived(id, d, desc), d);
    }

    // ------------------------------------------------------------ encoder

    static final int[] ZZ = {0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33,
        40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23,
        30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63};
    static final double[][] COS = new double[8][8];

    static {
        for (int x = 0; x < 8; x++) {
            for (int u = 0; u < 8; u++) {
                COS[x][u] = Math.cos((2 * x + 1) * u * Math.PI / 16);
            }
        }
    }

    static class Huff {
        short[] bits, vals;
        int[] code = new int[256], len = new int[256];

        Huff(JPEGHuffmanTable t) {
            bits = t.getLengths();
            vals = t.getValues();
            int c = 0, k = 0;
            for (int l = 1; l <= 16; l++) {
                for (int i = 0; i < bits[l - 1]; i++) {
                    code[vals[k]] = c;
                    len[vals[k]] = l;
                    k++;
                    c++;
                }
                c <<= 1;
            }
        }

        byte[] dht(int cls, int id) {
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            o.write((cls << 4) | id);
            for (short s : bits) {
                o.write(s);
            }
            for (short s : vals) {
                o.write(s);
            }
            return o.toByteArray();
        }
    }

    static final Huff DC0 = new Huff(JPEGHuffmanTable.StdDCLuminance);
    static final Huff DC1 = new Huff(JPEGHuffmanTable.StdDCChrominance);
    static final Huff AC0 = new Huff(JPEGHuffmanTable.StdACLuminance);
    static final Huff AC1 = new Huff(JPEGHuffmanTable.StdACChrominance);

    static class BW {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        int acc = 0, n = 0;

        void put(int code, int len) {
            for (int i = len - 1; i >= 0; i--) {
                acc = (acc << 1) | ((code >> i) & 1);
                n++;
                if (n == 8) {
                    o.write(acc);
                    if (acc == 0xFF) {
                        o.write(0);
                    }
                    acc = 0;
                    n = 0;
                }
            }
        }

        void flush() {
            while (n != 0) {
                put(1, 1);
            }
        }
    }

    static class Spec {
        int w, h, q = 75, adobe = -1, dri = 0, prec = 8;
        int[] ids, hs, vs;
        boolean jfif = true, sepScans = false, dnl = false;
        int[][][] planes;

        Spec(int w, int h, int[][] hv) {
            this.w = w;
            this.h = h;
            int n = hv.length;
            ids = new int[n];
            hs = new int[n];
            vs = new int[n];
            for (int i = 0; i < n; i++) {
                ids[i] = i + 1;
                hs[i] = hv[i][0];
                vs[i] = hv[i][1];
            }
            jfif = n == 1 || n == 3;
            planes = planes(n, w, h);
        }

        String desc() {
            return "enc " + w + "x" + h + " q" + q + " ids" + Arrays.toString(ids) + " h" + Arrays.toString(hs)
                + " v" + Arrays.toString(vs) + " jfif=" + jfif + " adobe=" + adobe + " dri=" + dri
                + " sep=" + sepScans + " dnl=" + dnl;
        }
    }

    static int clamp(int v, int lo, int hi) {
        return v < lo ? lo : v > hi ? hi : v;
    }

    static int[][][] planes(int n, int w, int h) {
        int[][][] p = new int[n][h][w];
        for (int c = 0; c < n; c++) {
            for (int y = 0; y < h; y++) {
                for (int x = 0; x < w; x++) {
                    int v = x * (97 + 31 * c) / Math.max(w, 1) + y * (61 + 17 * c) / Math.max(h, 1) + 40 * c
                        + R.nextInt(61) - 30;
                    if ((x / 3 + y / 5 + c) % 7 == 0) {
                        v = 255 - v;
                    }
                    p[c][y][x] = clamp(v, 0, 255);
                }
            }
        }
        return p;
    }

    static int[] qtable(JPEGQTable base, int quality) {
        int scale = quality < 50 ? 5000 / quality : 200 - quality * 2;
        int[] t = base.getTable();
        int[] r = new int[64];
        for (int i = 0; i < 64; i++) {
            r[i] = clamp((t[i] * scale + 50) / 100, 1, 255);
        }
        return r;
    }

    static int category(int v) {
        v = Math.abs(v);
        int c = 0;
        while (v != 0) {
            c++;
            v >>= 1;
        }
        return c;
    }

    static int vbits(int v, int cat) {
        return v >= 0 ? v : v + (1 << cat) - 1;
    }

    static byte[] enc(Spec s) {
        int n = s.ids.length;
        int maxH = 0, maxV = 0;
        for (int i = 0; i < n; i++) {
            maxH = Math.max(maxH, s.hs[i]);
            maxV = Math.max(maxV, s.vs[i]);
        }
        int[][] q = {qtable(JPEGQTable.K1Luminance, s.q), qtable(JPEGQTable.K2Chrominance, s.q)};
        // downsampled planes
        int[] cw = new int[n], ch = new int[n];
        int[][][] dp = new int[n][][];
        for (int c = 0; c < n; c++) {
            cw[c] = Math.max(1, (s.w * s.hs[c] + maxH - 1) / maxH);
            ch[c] = Math.max(1, (s.h * s.vs[c] + maxV - 1) / maxV);
            dp[c] = new int[ch[c]][cw[c]];
            for (int y = 0; y < ch[c]; y++) {
                for (int x = 0; x < cw[c]; x++) {
                    dp[c][y][x] = s.planes[c][Math.min(s.h - 1, y * maxV / s.vs[c])][Math.min(s.w - 1, x * maxH / s.hs[c])];
                }
            }
        }
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        o.write(0xFF);
        o.write(0xD8);
        if (s.jfif) {
            o.writeBytes(seg(0xE0, h("4A46494600 0101 00 0001 0001 00 00")));
        }
        if (s.adobe >= 0) {
            o.writeBytes(seg(0xEE, cat(ascii("Adobe"), h("0064 0000 0000"), new byte[] {(byte) s.adobe})));
        }
        ByteArrayOutputStream dqt = new ByteArrayOutputStream();
        for (int t = 0; t < (n == 1 ? 1 : 2); t++) {
            dqt.write(t);
            for (int k = 0; k < 64; k++) {
                dqt.write(q[t][ZZ[k]]);
            }
        }
        o.writeBytes(seg(0xDB, dqt.toByteArray()));
        ByteArrayOutputStream sof = new ByteArrayOutputStream();
        sof.write(s.prec);
        int hh = s.dnl ? 0 : s.h;
        sof.write(hh >> 8);
        sof.write(hh);
        sof.write(s.w >> 8);
        sof.write(s.w);
        sof.write(n);
        for (int c = 0; c < n; c++) {
            sof.write(s.ids[c]);
            sof.write((s.hs[c] << 4) | s.vs[c]);
            sof.write(c == 0 ? 0 : (n == 1 ? 0 : 1));
        }
        o.writeBytes(seg(0xC0, sof.toByteArray()));
        o.writeBytes(seg(0xC4, cat(DC0.dht(0, 0), AC0.dht(1, 0), DC1.dht(0, 1), AC1.dht(1, 1))));
        if (s.dri > 0) {
            o.writeBytes(seg(0xDD, new byte[] {(byte) (s.dri >> 8), (byte) s.dri}));
        }
        boolean interleaved = n > 1 && !s.sepScans;
        List<int[]> scans = new ArrayList<>();
        if (interleaved) {
            int[] all = new int[n];
            for (int c = 0; c < n; c++) {
                all[c] = c;
            }
            scans.add(all);
        } else {
            for (int c = 0; c < n; c++) {
                scans.add(new int[] {c});
            }
        }
        boolean first = true;
        for (int[] sc : scans) {
            ByteArrayOutputStream sos = new ByteArrayOutputStream();
            sos.write(sc.length);
            for (int c : sc) {
                sos.write(s.ids[c]);
                sos.write(c == 0 ? 0x00 : 0x11);
            }
            sos.write(0);
            sos.write(63);
            sos.write(0);
            o.writeBytes(seg(0xDA, sos.toByteArray()));
            BW bw = new BW();
            int[] pred = new int[n];
            int rst = 0;
            if (sc.length > 1) {
                int mx = (s.w + 8 * maxH - 1) / (8 * maxH), my = (s.h + 8 * maxV - 1) / (8 * maxV);
                int total = mx * my, i = 0;
                for (int y = 0; y < my; y++) {
                    for (int x = 0; x < mx; x++) {
                        for (int c : sc) {
                            for (int v = 0; v < s.vs[c]; v++) {
                                for (int u = 0; u < s.hs[c]; u++) {
                                    block(bw, dp[c], cw[c], ch[c], x * s.hs[c] + u, y * s.vs[c] + v, q[c == 0 ? 0 : 1], pred, c);
                                }
                            }
                        }
                        i++;
                        if (s.dri > 0 && i % s.dri == 0 && i < total) {
                            bw.flush();
                            bw.o.write(0xFF);
                            bw.o.write(0xD0 + (rst++ & 7));
                            Arrays.fill(pred, 0);
                        }
                    }
                }
            } else {
                int c = sc[0];
                int bx = (cw[c] + 7) / 8, by = (ch[c] + 7) / 8;
                int total = bx * by, i = 0;
                for (int y = 0; y < by; y++) {
                    for (int x = 0; x < bx; x++) {
                        block(bw, dp[c], cw[c], ch[c], x, y, q[c == 0 ? 0 : 1], pred, c);
                        i++;
                        if (s.dri > 0 && i % s.dri == 0 && i < total) {
                            bw.flush();
                            bw.o.write(0xFF);
                            bw.o.write(0xD0 + (rst++ & 7));
                            Arrays.fill(pred, 0);
                        }
                    }
                }
            }
            bw.flush();
            o.writeBytes(bw.o.toByteArray());
            if (first && s.dnl) {
                o.writeBytes(seg(0xDC, new byte[] {(byte) (s.h >> 8), (byte) s.h}));
            }
            first = false;
        }
        o.write(0xFF);
        o.write(0xD9);
        return o.toByteArray();
    }

    static void block(BW bw, int[][] plane, int cw, int ch, int bx, int by, int[] q, int[] pred, int c) {
        double[] f = new double[64];
        for (int y = 0; y < 8; y++) {
            for (int x = 0; x < 8; x++) {
                f[y * 8 + x] = plane[Math.min(ch - 1, by * 8 + y)][Math.min(cw - 1, bx * 8 + x)] - 128;
            }
        }
        int[] coef = new int[64];
        for (int v = 0; v < 8; v++) {
            for (int u = 0; u < 8; u++) {
                double sum = 0;
                for (int y = 0; y < 8; y++) {
                    for (int x = 0; x < 8; x++) {
                        sum += f[y * 8 + x] * COS[x][u] * COS[y][v];
                    }
                }
                sum *= 0.25 * (u == 0 ? Math.sqrt(0.5) : 1) * (v == 0 ? Math.sqrt(0.5) : 1);
                coef[v * 8 + u] = (int) Math.round(sum / q[v * 8 + u]);
            }
        }
        Huff dc = c == 0 ? DC0 : DC1, ac = c == 0 ? AC0 : AC1;
        int d = clamp(coef[0] - pred[c], -2047, 2047);
        pred[c] += d;
        int cat = category(d);
        bw.put(dc.code[cat], dc.len[cat]);
        if (cat > 0) {
            bw.put(vbits(d, cat), cat);
        }
        int run = 0;
        for (int k = 1; k < 64; k++) {
            int v = clamp(coef[ZZ[k]], -1023, 1023);
            if (v == 0) {
                run++;
                continue;
            }
            while (run > 15) {
                bw.put(ac.code[0xF0], ac.len[0xF0]);
                run -= 16;
            }
            int cv = category(v);
            int sym = (run << 4) | cv;
            bw.put(ac.code[sym], ac.len[sym]);
            bw.put(vbits(v, cv), cv);
            run = 0;
        }
        if (run > 0) {
            bw.put(ac.code[0], ac.len[0]);
        }
    }

    // ------------------------------------------------------------ ImageIO writer

    static final String F = "javax_imageio_jpeg_image_1.0";

    static BufferedImage image(int w, int h, boolean gray) {
        BufferedImage img = new BufferedImage(w, h, gray ? BufferedImage.TYPE_BYTE_GRAY : BufferedImage.TYPE_3BYTE_BGR);
        int[][][] p = planes(3, w, h);
        WritableRaster r = img.getRaster();
        for (int y = 0; y < h; y++) {
            for (int x = 0; x < w; x++) {
                if (gray) {
                    r.setSample(x, y, 0, p[0][y][x]);
                } else {
                    for (int b = 0; b < 3; b++) {
                        r.setSample(x, y, b, p[b][y][x]);
                    }
                }
            }
        }
        return img;
    }

    static byte[] iio(BufferedImage img, Raster raster, int quality, boolean prog, boolean opt, Consumer<IIOMetadataNode> mod)
        throws Exception {
        ImageWriter w = ImageIO.getImageWritersByFormatName("jpeg").next();
        JPEGImageWriteParam p = (JPEGImageWriteParam) w.getDefaultWriteParam();
        p.setCompressionMode(ImageWriteParam.MODE_EXPLICIT);
        p.setCompressionQuality(quality / 100f);
        if (prog) {
            p.setProgressiveMode(ImageWriteParam.MODE_DEFAULT);
        }
        if (opt) {
            p.setOptimizeHuffmanTables(true);
        }
        IIOMetadata md = img != null ? w.getDefaultImageMetadata(new ImageTypeSpecifier(img), p) : null;
        if (md != null && mod != null) {
            IIOMetadataNode root = (IIOMetadataNode) md.getAsTree(F);
            mod.accept(root);
            md.setFromTree(F, root);
        }
        ByteArrayOutputStream bo = new ByteArrayOutputStream();
        ImageOutputStream ios = ImageIO.createImageOutputStream(bo);
        w.setOutput(ios);
        if (img != null) {
            w.write(null, new IIOImage(img, null, md), p);
        } else {
            w.write(null, new IIOImage(raster, null, null), p);
        }
        ios.close();
        w.dispose();
        return bo.toByteArray();
    }

    static IIOMetadataNode node(IIOMetadataNode root, String name) {
        return (IIOMetadataNode) root.getElementsByTagName(name).item(0);
    }

    static Consumer<IIOMetadataNode> sampling(int[][] hv) {
        return root -> {
            NodeList cs = root.getElementsByTagName("componentSpec");
            for (int i = 0; i < cs.getLength() && i < hv.length; i++) {
                Element e = (Element) cs.item(i);
                e.setAttribute("HsamplingFactor", "" + hv[i][0]);
                e.setAttribute("VsamplingFactor", "" + hv[i][1]);
            }
        };
    }

    static Consumer<IIOMetadataNode> dri(int n) {
        return root -> {
            IIOMetadataNode ms = node(root, "markerSequence");
            IIOMetadataNode d = new IIOMetadataNode("dri");
            d.setAttribute("interval", "" + n);
            ms.insertBefore(d, ms.getFirstChild());
        };
    }

    static Consumer<IIOMetadataNode> icc(ICC_Profile prof) {
        return root -> {
            IIOMetadataNode j = node(root, "app0JFIF");
            IIOMetadataNode i = new IIOMetadataNode("app2ICC");
            i.setUserObject(prof);
            j.appendChild(i);
        };
    }

    // ------------------------------------------------------------ ICC helpers

    static byte[] app2(int seq, int count, byte[] data, int off, int len) {
        return seg(0xE2, cat(ascii("ICC_PROFILE"), new byte[] {0, (byte) seq, (byte) count},
            Arrays.copyOfRange(data, off, off + len)));
    }

    static byte[] profile(int cs) {
        return ICC_Profile.getInstance(cs).getData();
    }

    // ------------------------------------------------------------ main

    interface Gen {
        void run() throws Exception;
    }

    static void tryGen(String what, Gen g) {
        try {
            g.run();
        } catch (Throwable t) {
            System.out.println("SKIP " + what + ": " + t);
            info.println("# SKIP " + what + ": " + t);
        }
    }

    public static void main(String[] a) throws Exception {
        dir = new File(a[0]);
        new File(dir, "bases").mkdirs();
        out = new PrintWriter(new BufferedWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "vectors.txt")), "UTF-8")));
        info = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "info.txt")), "UTF-8"), true);
        probe = new PrintWriter(new OutputStreamWriter(new FileOutputStream(new File(dir, "probe.txt")), "UTF-8"), true);
        List<String> mutable = new ArrayList<>();

        // 1. own encoder: sampling x sizes
        int[][] sizes = {{1, 1}, {2, 2}, {3, 5}, {7, 5}, {8, 8}, {9, 9}, {16, 16}, {17, 13}, {33, 9}, {1, 40}, {40, 1},
            {64, 48}, {100, 75}, {301, 199}};
        int[] qs = {5, 50, 75, 100};
        String[] sn = {"gray", "444", "422", "420", "411", "440", "31", "c21", "mix", "cmyk", "ycck", "2c", "2c21", "5c"};
        int[][][] samp = {{{1, 1}}, {{1, 1}, {1, 1}, {1, 1}}, {{2, 1}, {1, 1}, {1, 1}}, {{2, 2}, {1, 1}, {1, 1}},
            {{4, 1}, {1, 1}, {1, 1}}, {{1, 2}, {1, 1}, {1, 1}}, {{3, 1}, {1, 1}, {1, 1}}, {{1, 1}, {2, 1}, {2, 1}},
            {{2, 2}, {2, 1}, {1, 2}}, {{1, 1}, {1, 1}, {1, 1}, {1, 1}}, {{2, 2}, {1, 1}, {1, 1}, {2, 2}},
            {{1, 1}, {1, 1}}, {{2, 1}, {1, 1}}, {{1, 1}, {1, 1}, {1, 1}, {1, 1}, {1, 1}}};
        Map<String, String> named = new HashMap<>();
        for (int si = 0; si < samp.length; si++) {
            for (int zi = 0; zi < sizes.length; zi++) {
                final int fsi = si, fzi = zi;
                tryGen("enc " + sn[si], () -> {
                    int w = sizes[fzi][0], hh = sizes[fzi][1];
                    Spec s = new Spec(w, hh, samp[fsi]);
                    s.q = w == 301 ? 50 : qs[(fsi + fzi) % 4];
                    if (s.ids.length == 4) {
                        s.adobe = fsi == 9 ? 0 : 2;
                    }
                    String id = baseVec("e" + sn[fsi] + "_" + w + "x" + hh + "_q" + s.q, enc(s), s.desc());
                    named.put("e" + sn[fsi] + "_" + w + "x" + hh, id);
                    if (fzi % 3 == 1) {
                        mutable.add(id);
                    }
                });
            }
        }
        for (String n : new String[] {"gray", "420", "444"}) {
            int si = Arrays.asList(sn).indexOf(n);
            for (int q : qs) {
                tryGen("q " + n, () -> {
                    Spec s = new Spec(64, 48, samp[si]);
                    s.q = q;
                    baseVec("eq" + n + "_64x48_q" + q, enc(s), s.desc());
                });
            }
        }

        // 2. colour space variants
        int[][] idSets = {{1, 2, 3}, {'R', 'G', 'B'}, {0, 1, 2}, {'Y', 'C', 'c'}};
        for (int si : new int[] {1, 3}) {
            for (boolean jfif : new boolean[] {true, false}) {
                for (int[] ids : idSets) {
                    tryGen("ids", () -> {
                        Spec s = new Spec(17, 13, samp[si]);
                        s.jfif = jfif;
                        s.ids = ids.clone();
                        String id = baseVec("eid" + sn[si] + (jfif ? "j" : "n") + ids[0], enc(s), s.desc());
                        if (si == 3 && !jfif) {
                            mutable.add(id);
                        }
                    });
                }
            }
        }
        for (int t : new int[] {0, 1, 2, 3, 5}) {
            for (int si : new int[] {1, 3, 9, 10}) {
                tryGen("adobe", () -> {
                    Spec s = new Spec(19, 11, samp[si]);
                    s.jfif = false;
                    s.adobe = t;
                    baseVec("eadobe" + t + "_" + sn[si], enc(s), s.desc());
                });
            }
        }
        for (int si : new int[] {9, 10}) {
            tryGen("4ch no adobe", () -> {
                Spec s = new Spec(19, 11, samp[si]);
                s.adobe = -1;
                baseVec("enoadobe_" + sn[si], enc(s), s.desc());
            });
            tryGen("4ch jfif+adobe", () -> {
                Spec s = new Spec(19, 11, samp[si]);
                s.jfif = true;
                s.adobe = 2;
                baseVec("ejfifadobe_" + sn[si], enc(s), s.desc());
            });
            tryGen("4ch two adobe", () -> {
                Spec s = new Spec(19, 11, samp[si]);
                s.adobe = 0;
                byte[] b = enc(s);
                byte[] ad = seg(0xEE, cat(ascii("Adobe"), h("0064 0000 0000 02")));
                baseVec("etwoadobe_" + sn[si], ins(b, 2, ad), s.desc() + " +second adobe(2) first");
                baseVec("etwoadobeb_" + sn[si], ins(b, find(b, 0xDB), ad), s.desc() + " +second adobe(2) after");
            });
        }
        tryGen("exif", () -> {
            for (int[] ids : idSets) {
                Spec s = new Spec(17, 13, samp[1]);
                s.jfif = false;
                s.ids = ids.clone();
                byte[] b = enc(s);
                byte[] exif = seg(0xE1, cat(ascii("Exif"), h("0000 4D4D002A 00000008 0000")));
                baseVec("eexif" + ids[0], ins(b, 2, exif), s.desc() + " +APP1 exif");
                baseVec("eexifb" + ids[0], ins(b, find(b, 0xDB), exif), s.desc() + " +APP1 exif after dqt");
            }
        });

        // 3. restarts and multi-scan sequential
        for (int dri : new int[] {1, 2, 7}) {
            for (int si : new int[] {0, 1, 3, 9}) {
                tryGen("dri", () -> {
                    Spec s = new Spec(41, 27, samp[si]);
                    s.dri = dri;
                    String id = baseVec("edri" + dri + "_" + sn[si], enc(s), s.desc());
                    if (dri == 2) {
                        mutable.add(id);
                    }
                });
            }
        }
        for (int si : new int[] {1, 3, 8, 10}) {
            for (int dri : new int[] {0, 3}) {
                tryGen("sep", () -> {
                    Spec s = new Spec(37, 21, samp[si]);
                    s.sepScans = true;
                    s.dri = dri;
                    String id = baseVec("esep" + dri + "_" + sn[si], enc(s), s.desc());
                    if (dri == 0) {
                        mutable.add(id);
                    }
                });
            }
        }

        // 4. ImageIO writer: progressive, optimized, restarts, 4 bands
        int[][] psizes = {{8, 8}, {17, 13}, {64, 48}, {100, 75}};
        int[][][] psamp = {null, {{1, 1}, {1, 1}, {1, 1}}, {{2, 1}, {1, 1}, {1, 1}}};
        for (int[] sz : psizes) {
            tryGen("prog gray", () -> {
                String id = baseVec("pgray_" + sz[0] + "x" + sz[1], iio(image(sz[0], sz[1], true), null, 75, true, false, null), "iio progressive gray");
                if (sz[0] == 17 || sz[0] == 64) {
                    mutable.add(id);
                }
            });
            for (int pi = 0; pi < psamp.length; pi++) {
                final int fpi = pi;
                tryGen("prog color", () -> {
                    String id = baseVec("pcol" + fpi + "_" + sz[0] + "x" + sz[1],
                        iio(image(sz[0], sz[1], false), null, 75, true, false, psamp[fpi] == null ? null : sampling(psamp[fpi])),
                        "iio progressive colour sampling " + fpi);
                    if (sz[0] == 17 || sz[0] == 64) {
                        mutable.add(id);
                    }
                });
            }
        }
        for (int q : new int[] {5, 100}) {
            tryGen("prog q", () -> {
                baseVec("pq" + q + "col_33x21", iio(image(33, 21, false), null, q, true, false, null), "iio progressive q" + q);
                baseVec("pq" + q + "gray_33x21", iio(image(33, 21, true), null, q, true, false, null), "iio progressive gray q" + q);
            });
        }
        tryGen("opt", () -> {
            baseVec("ioptcol_45x31", iio(image(45, 31, false), null, 80, false, true, null), "iio optimized baseline colour");
            baseVec("ioptgray_45x31", iio(image(45, 31, true), null, 80, false, true, null), "iio optimized baseline gray");
            mutable.add(baseVec("poptcol_45x31", iio(image(45, 31, false), null, 80, true, true, null), "iio optimized progressive colour"));
        });
        for (int d : new int[] {1, 2, 7}) {
            tryGen("iio dri", () -> {
                baseVec("pdri" + d + "col_45x31", iio(image(45, 31, false), null, 75, true, false, dri(d)), "iio progressive dri " + d);
                baseVec("pdri" + d + "gray_45x31", iio(image(45, 31, true), null, 75, true, false, dri(d)), "iio progressive gray dri " + d);
                baseVec("idri" + d + "col_45x31", iio(image(45, 31, false), null, 75, false, false, dri(d)), "iio baseline dri " + d);
            });
        }
        tryGen("iio noJFIF", () -> {
            baseVec("pnojfif_23x17", iio(image(23, 17, false), null, 75, true, false, root -> {
                IIOMetadataNode j = node(root, "app0JFIF");
                j.getParentNode().removeChild(j);
            }), "iio progressive no JFIF");
        });
        for (boolean prog : new boolean[] {false, true}) {
            tryGen("iio raster4", () -> {
                WritableRaster r = Raster.createInterleavedRaster(DataBuffer.TYPE_BYTE, 29, 19, 4, null);
                int[][][] p = planes(4, 29, 19);
                for (int y = 0; y < 19; y++) {
                    for (int x = 0; x < 29; x++) {
                        for (int b = 0; b < 4; b++) {
                            r.setSample(x, y, b, p[b][y][x]);
                        }
                    }
                }
                String id = baseVec("iraster4" + (prog ? "p" : "b"), iio(null, r, 75, prog, false, null), "iio 4-band raster prog=" + prog);
                mutable.add(id);
            });
            tryGen("iio raster3", () -> {
                WritableRaster r = Raster.createInterleavedRaster(DataBuffer.TYPE_BYTE, 29, 19, 3, null);
                int[][][] p = planes(3, 29, 19);
                for (int y = 0; y < 19; y++) {
                    for (int x = 0; x < 29; x++) {
                        for (int b = 0; b < 3; b++) {
                            r.setSample(x, y, b, p[b][y][x]);
                        }
                    }
                }
                baseVec("iraster3" + (prog ? "p" : "b"), iio(null, r, 75, prog, false, null), "iio 3-band raster prog=" + prog);
            });
        }

        // 5. ICC profiles
        int[] css = {ColorSpace.CS_sRGB, ColorSpace.CS_LINEAR_RGB, ColorSpace.CS_GRAY, ColorSpace.CS_CIEXYZ, ColorSpace.CS_PYCC};
        String[] csn = {"srgb", "lin", "gray", "xyz", "pycc"};
        for (int ci = 0; ci < css.length; ci++) {
            final int fci = ci;
            tryGen("iio icc col " + csn[ci], () -> baseVec("iicc" + csn[fci] + "col",
                iio(image(21, 15, false), null, 75, false, false, icc(ICC_Profile.getInstance(css[fci]))), "iio colour + ICC " + csn[fci]));
            if (ci < 3) {
                tryGen("iio icc gray " + csn[ci], () -> baseVec("iicc" + csn[fci] + "gray",
                    iio(image(21, 15, true), null, 75, false, false, icc(ICC_Profile.getInstance(css[fci]))), "iio gray + ICC " + csn[fci]));
            }
        }
        tryGen("iio icc prog", () -> baseVec("piccsrgbcol",
            iio(image(21, 15, false), null, 75, true, false, icc(ICC_Profile.getInstance(ColorSpace.CS_sRGB))), "iio progressive colour + sRGB"));
        byte[] srgb = profile(ColorSpace.CS_sRGB);
        byte[] lin = profile(ColorSpace.CS_LINEAR_RGB);
        byte[] grayP = profile(ColorSpace.CS_GRAY);
        byte[] xyz = profile(ColorSpace.CS_CIEXYZ);
        Spec[] iccTargets = new Spec[4];
        String[] itn = {"gray", "ycc", "rgb", "cmyk"};
        iccTargets[0] = new Spec(13, 11, samp[0]);
        iccTargets[1] = new Spec(13, 11, samp[3]);
        iccTargets[2] = new Spec(13, 11, samp[1]);
        iccTargets[2].jfif = false;
        iccTargets[2].adobe = 0;
        iccTargets[3] = new Spec(13, 11, samp[9]);
        iccTargets[3].adobe = 0;
        for (int ti = 0; ti < 4; ti++) {
            final int fti = ti;
            tryGen("icc hand " + itn[ti], () -> {
                byte[] b = enc(iccTargets[fti]);
                String id = baseVec("eicc0_" + itn[fti], b, iccTargets[fti].desc());
                int at = afterApp0(b);
                byte[][] profs = {srgb, lin, grayP, xyz};
                String[] pn = {"srgb", "lin", "gray", "xyz"};
                for (int k = 0; k < profs.length; k++) {
                    byte[] p = profs[k];
                    dvec(id, ins(b, at, app2(1, 1, p, 0, p.length)), "icc " + pn[k]);
                }
                if (fti != 1) {
                    return;
                }
                byte[] p = srgb;
                int half = p.length / 2, third = p.length / 3;
                dvec(id, ins(b, at, cat(app2(1, 2, p, 0, half), app2(2, 2, p, half, p.length - half))), "icc split 2");
                dvec(id, ins(b, at, cat(app2(1, 3, p, 0, third), app2(2, 3, p, third, third), app2(3, 3, p, 2 * third, p.length - 2 * third))), "icc split 3");
                dvec(id, ins(b, at, cat(app2(2, 2, p, half, p.length - half), app2(1, 2, p, 0, half))), "icc out of order");
                dvec(id, ins(b, at, cat(app2(0, 2, p, 0, half), app2(1, 2, p, half, p.length - half))), "icc seq from 0");
                dvec(id, ins(b, at, cat(app2(1, 2, p, 0, half), app2(1, 2, p, half, p.length - half))), "icc duplicate seq");
                dvec(id, ins(b, at, cat(app2(1, 3, p, 0, half), app2(2, 3, p, half, p.length - half))), "icc wrong count");
                dvec(id, ins(b, at, cat(app2(1, 2, p, 0, half), app2(2, 3, p, half, p.length - half))), "icc inconsistent count");
                dvec(id, ins(b, at, cat(app2(1, 2, p, 0, half), app2(3, 2, p, half, p.length - half))), "icc seq beyond count");
                dvec(id, ins(b, at, app2(1, 1, p, 0, 0)), "icc empty");
                dvec(id, ins(b, at, cat(app2(1, 2, p, 0, 0), app2(2, 2, p, 0, 0))), "icc two empty");
                dvec(id, ins(b, at, app2(1, 0, p, 0, p.length)), "icc count 0");
                byte[] junk = rnd(200);
                dvec(id, ins(b, at, app2(1, 1, junk, 0, junk.length)), "icc junk");
                dvec(id, ins(b, at, app2(1, 1, p, 0, 128)), "icc header only");
                dvec(id, ins(b, at, app2(1, 1, p, 0, 300)), "icc truncated 300");
                for (int off : new int[] {0, 3, 8, 12, 16, 20, 36, 37, 64, 128, 131, 140}) {
                    byte[] pp = p.clone();
                    pp[off] ^= (byte) (1 + R.nextInt(255));
                    dvec(id, ins(b, at, app2(1, 1, pp, 0, pp.length)), "icc corrupt at " + off);
                }
                byte[] seg13 = seg(0xE2, cat(ascii("ICC_PROFILE"), new byte[] {0, 1}));
                dvec(id, ins(b, at, seg13), "icc 13-byte marker");
                dvec(id, ins(b, 2, app2(1, 1, p, 0, p.length)), "icc before JFIF");
                dvec(id, ins(b, find(b, 0xDA), app2(1, 1, p, 0, p.length)), "icc before SOS");
            });
        }
        tryGen("pycc hand", () -> {
            byte[] p = profile(ColorSpace.CS_PYCC);
            byte[] b = enc(iccTargets[1]);
            int at = afterApp0(b);
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            int chunk = 65519, count = (p.length + chunk - 1) / chunk;
            for (int i = 0; i < count; i++) {
                int off = i * chunk;
                o.writeBytes(app2(i + 1, count, p, off, Math.min(chunk, p.length - off)));
            }
            baseVec("eiccpycc_ycc", ins(b, at, o.toByteArray()), "ycc + PYCC split " + count);
        });

        // 6. patches on a few bases
        String b420 = named.get("e420_17x13");
        String bgray = named.get("egray_17x13");
        String b444 = named.get("e444_17x13");
        String bcmyk = named.get("ecmyk_17x13");
        String pcol = bases.containsKey("pcol0_17x13") ? "pcol0_17x13" : b420;
        for (String id : new String[] {b420, bgray, pcol, bcmyk}) {
            tryGen("patch " + id, () -> {
                byte[] b = bases.get(id);
                int sof = sofPos(b);
                for (int prec : new int[] {12, 16, 0, 7, 9}) {
                    byte[] d = b.clone();
                    d[sof + 4] = (byte) prec;
                    dvec(id, d, "precision " + prec);
                }
                for (int m : new int[] {0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF}) {
                    if (m == (b[sof + 1] & 255)) {
                        continue;
                    }
                    byte[] d = b.clone();
                    d[sof + 1] = (byte) m;
                    dvec(id, d, "sof type");
                }
                int[][] dims = {{0, -1}, {-1, 0}, {0, 0}, {1, -1}, {-1, 1}, {1, 1}, {8, 8}, {200, 200}, {65500, 3}, {3, 65500}, {65501, 3}};
                for (int[] dm : dims) {
                    byte[] d = b.clone();
                    if (dm[1] >= 0) {
                        d[sof + 5] = (byte) (dm[1] >> 8);
                        d[sof + 6] = (byte) dm[1];
                    }
                    if (dm[0] >= 0) {
                        d[sof + 7] = (byte) (dm[0] >> 8);
                        d[sof + 8] = (byte) dm[0];
                    }
                    dvec(id, d, "dims");
                }
                int n = b[sof + 9] & 255;
                byte[] d = b.clone();
                d[sof + 10] = (byte) 9;
                dvec(id, d, "SOF id only changed");
                for (int c = 0; c < n; c++) {
                    for (int hv : new int[] {0x00, 0x05, 0x50, 0x44, 0x11, 0x22, 0x13}) {
                        byte[] e = b.clone();
                        e[sof + 11 + 3 * c] = (byte) hv;
                        dvec(id, e, "sampling c" + c);
                    }
                    byte[] e = b.clone();
                    e[sof + 12 + 3 * c] = (byte) 3;
                    dvec(id, e, "tq 3 c" + c);
                    e = b.clone();
                    e[sof + 12 + 3 * c] = (byte) 4;
                    dvec(id, e, "tq 4 c" + c);
                }
                for (int nc : new int[] {0, n + 1, 11}) {
                    byte[] e = b.clone();
                    e[sof + 9] = (byte) nc;
                    dvec(id, e, "ncomp " + nc);
                }
                int sos = find(b, 0xDA);
                int ns = b[sos + 4] & 255;
                int ssPos = sos + 5 + 2 * ns;
                for (int[] pe : new int[][] {{0, 1}, {1, 0}, {2, 0x10}, {2, 0x01}, {0, 64}, {1, 62}}) {
                    byte[] e = b.clone();
                    e[ssPos + pe[0]] = (byte) pe[1];
                    dvec(id, e, "sos params");
                }
                for (int c = 0; c < ns; c++) {
                    byte[] e = b.clone();
                    e[sos + 6 + 2 * c] = (byte) 0x33;
                    dvec(id, e, "sos tables 33");
                    e = b.clone();
                    e[sos + 5 + 2 * c] = (byte) 77;
                    dvec(id, e, "sos id 77");
                }
            });
        }
        tryGen("ids both", () -> {
            byte[] b = bases.get(b444);
            int sof = sofPos(b), sos = find(b, 0xDA);
            for (int[] ids : new int[][] {{'R', 'G', 'B'}, {0, 1, 2}, {5, 5, 6}, {3, 2, 1}}) {
                byte[] d = b.clone();
                for (int c = 0; c < 3; c++) {
                    d[sof + 10 + 3 * c] = (byte) ids[c];
                    d[sos + 5 + 2 * c] = (byte) ids[c];
                }
                dvec(b444, d, "ids both " + Arrays.toString(ids));
            }
        });
        tryGen("dnl", () -> {
            for (int si : new int[] {0, 3}) {
                Spec s = new Spec(17, 13, samp[si]);
                s.dnl = true;
                baseVec("ednl_" + sn[si], enc(s), s.desc());
            }
        });
        tryGen("tables only", () -> {
            for (String id : new String[] {b420, bgray}) {
                byte[] b = bases.get(id);
                ByteArrayOutputStream tables = new ByteArrayOutputStream(), rest = new ByteArrayOutputStream();
                tables.writeBytes(h("FFD8"));
                rest.writeBytes(h("FFD8"));
                int end = 2;
                for (int[] sg : segs(b)) {
                    byte[] part = Arrays.copyOfRange(b, sg[0], sg[0] + sg[2]);
                    if (sg[1] == 0xDB || sg[1] == 0xC4) {
                        tables.writeBytes(part);
                    } else if (sg[1] != 0xDA) {
                        rest.writeBytes(part);
                    }
                    end = sg[0];
                }
                rest.writeBytes(Arrays.copyOfRange(b, end, b.length));
                tables.writeBytes(h("FFD9"));
                byte[] t = tables.toByteArray(), r = rest.toByteArray();
                baseVec("tabonly_" + id, cat(t, r), "tables-only then abbreviated image");
                baseVec("tabonlyalone_" + id, t, "tables-only stream alone");
                baseVec("abbrevalone_" + id, r, "abbreviated image alone");
                baseVec("tabonlyfull_" + id, cat(t, b), "tables-only then full image");
            }
        });
        tryGen("concat", () -> {
            byte[] a1 = bases.get(bgray), a2 = bases.get(b420);
            baseVec("concat_gray_420", cat(a1, a2), "two images");
            baseVec("concat_420_gray", cat(a2, a1), "two images");
            dvec(b420, cat(a2, rnd(50)), "garbage after EOI");
            dvec(b420, cat(a2, h("FFD8FFD9")), "SOI EOI after EOI");
        });
        tryGen("garbage", () -> {
            for (String id : new String[] {b420, bgray, pcol}) {
                byte[] b = bases.get(id);
                int sof = sofPos(b), sos = find(b, 0xDA), dqt = find(b, 0xDB);
                String[] junk = {"FF01", "FF4F", "FFC8 0004 0000", "FFF0 0004 0000", "FFF7 0004 0000", "FFFD 0004 0000",
                    "112233", "FFFF", "FFFFFF", "00", "FFD8", "FFD9", "FFD0", "FF00", "FFDE 0004 0000", "FFDF 0004 0000",
                    "FFFE 0007 68656C6C6F", "FFFE 0002", "FFFE 0000", "FFFE 0001", "FFE0 0000", "FFE0 0002",
                    "FFEE 0002", "FFEE 0009 41646F6265 00 01", "FFE0 000E 4A46494600 0102 00", "FFDB 0002", "FFDB 0043 04",
                    "FFC4 0001", "FFC4 0013 05 0000000000000000 0000000000000000 00", "FFC4 0013 00 FFFF000000000000 0000000000000000 00",
                    "FFDD 0004 0001", "FFDD 0002", "FFDD 0005 0001 00", "FFDC 0004 0010", "FFC0 0002", "FFDA 0002", "FFF8 0004 0000"};
                for (String j : junk) {
                    byte[] jb = h(j);
                    dvec(id, ins(b, sof, jb), "junk before SOF: " + j);
                    if (j.length() <= 8) {
                        dvec(id, ins(b, sos, jb), "junk before SOS: " + j);
                        dvec(id, ins(b, b.length - 2, jb), "junk before EOI: " + j);
                    }
                }
                dvec(id, ins(b, dqt, h("FFDB 0084 10") ), "16-bit dqt short");
                byte[] q16 = new byte[1 + 128];
                q16[0] = 0x10;
                for (int i = 0; i < 64; i++) {
                    q16[2 + 2 * i] = (byte) (1 + i);
                }
                dvec(id, ins(b, sof, seg(0xDB, q16)), "16-bit dqt table 0 override");
                byte[] q0 = new byte[65];
                dvec(id, ins(b, sof, seg(0xDB, q0)), "zero dqt table 0 override");
                byte[] big = new byte[5000];
                Arrays.fill(big, (byte) 'c');
                dvec(id, ins(b, sof, seg(0xFE, big)), "5000-byte COM");
                dvec(id, ins(b, sof, cat(seg(0xFE, big), h("FF4F"))), "5000-byte COM then bad marker");
                byte[] big2 = new byte[9000];
                dvec(id, ins(b, sof, cat(seg(0xE5, big2), h("FF4F"))), "9000-byte APP5 then bad marker");
                dvec(id, ins(b, sof, cat(seg(0xE2, big2), h("FF4F"))), "9000-byte APP2 then bad marker");
                dvec(id, ins(b, 2, cat(seg(0xFE, big), h("FFD8"))), "COM then SOI");
            }
        });

        // 7. prefixes and short streams
        for (String id : new String[] {b420, bgray, bcmyk, pcol}) {
            byte[] b = bases.get(id);
            String[] pre = {"0A", "0A0A", "0D0A", "0D", "78", "7878", "787878", "0A7878", "FF", "00", "0AFF", "FFFF"};
            for (String p : pre) {
                dvec(id, cat(h(p), b), "prefix " + p);
            }
            for (int n : new int[] {4094, 4095, 4096, 4097, 4098, 8192}) {
                dvec(id, cat(fill(n, 'x'), b), "prefix x*" + n);
            }
            dvec(id, cat(h("0A"), fill(4096, 'x'), b), "LF + x*4096");
            dvec(id, cat(rnd(4096), b), "random 4096");
            dvec(id, cat(fill(4096, 0xFF), b), "FF*4096");
            dvec(id, cat(h("7878"), b, fill(5000, 'y')), "SOI at 2, long tail");
            dvec(id, cat(b, fill(5000, 'y')), "long tail");
            dvec(id, cat(fill(4096, 'x'), b, b), "x*4096 then two images");
        }
        String[] shorts = {"", "0A", "FF", "FFD8", "FFD8FF", "FFD9", "0AFFD8", "FFD8FFD9", "FFD8FFD8", "FFD8FFC0",
            "FFD8FF00", "FFD8FFFF", "FFD80000", "D8FF", "FFD8FFDA00080100010000FF00", "FFD8FFE000104A464946"};
        for (String s : shorts) {
            vec(s.isEmpty() ? "" : s, h(s));
        }
        for (int i = 0; i < 8; i++) {
            byte[] d = cat(h("FFD8"), rnd(20 + i * 30));
            vec(hex(d), d);
            byte[] e = cat(h("FFD8"), rnd(4200));
            vec(hex(e), e);
        }

        // 8. mutations
        for (String id : mutable) {
            byte[] b = bases.get(id);
            if (b == null) {
                continue;
            }
            int sos = find(b, 0xDA);
            int hdrEnd = sos < 0 ? Math.min(b.length, 200) : sos + 14;
            Set<Integer> cuts = new TreeSet<>(Arrays.asList(2, 4, Math.max(2, sofPos(b) + 5), sos, sos + 8,
                hdrEnd + (b.length - hdrEnd) / 3, hdrEnd + 2 * (b.length - hdrEnd) / 3, b.length - 3, b.length - 2, b.length - 1));
            for (int c : cuts) {
                if (c > 0 && c < b.length) {
                    vec("@" + id + ";t" + c, Arrays.copyOf(b, c));
                }
            }
            for (int i = 0; i < 15; i++) {
                int pos = i < 8 ? R.nextInt(b.length) : R.nextInt(Math.max(1, Math.min(hdrEnd, b.length)));
                int v = 1 + R.nextInt(255);
                byte[] d = b.clone();
                d[pos] ^= (byte) v;
                vec("@" + id + ";x" + pos + "," + Integer.toHexString(v), d);
            }
        }

        // probes
        probes(named);

        // 9. huge dimensions last
        for (String id : new String[] {bgray, b420}) {
            byte[] b = bases.get(id);
            int sof = sofPos(b);
            for (int[] dm : new int[][] {{65500, 65500}, {65535, 65535}, {30000, 30000}, {65500, 1}, {1, 65500}}) {
                byte[] d = b.clone();
                d[sof + 5] = (byte) (dm[1] >> 8);
                d[sof + 6] = (byte) dm[1];
                d[sof + 7] = (byte) (dm[0] >> 8);
                d[sof + 8] = (byte) dm[0];
                dvec(id, d, "huge dims");
            }
        }

        // 10. crafted ICC profiles that reach LittleCMS (own seed, so the
        // sections above are unchanged)
        crafted();
        // 11. the real profiles the image holds, beyond the JDK's own five
        realProfiles();
        out.flush();
        System.out.println("TOTAL " + vectors + " " + counts);
        List<Map.Entry<String, Integer>> l = new ArrayList<>(msgs.entrySet());
        l.sort((x, y) -> y.getValue() - x.getValue());
        PrintWriter top = new PrintWriter(new File(dir, "top-errors.txt"), "UTF-8");
        for (Map.Entry<String, Integer> e : l) {
            top.println(e.getValue() + "\t" + e.getKey());
        }
        top.close();
        out.close();
        info.close();
        probe.close();
        System.exit(0);
    }

    // ------------------------------------------------------------ crafted ICC profiles

    /** Section 10's own seed. */
    static final Random RI = new Random(20261211L);

    static final int V2 = 0x02100000, V4 = 0x04300000;
    static final double[] ID = {1, 0, 0, 0, 1, 0, 0, 0, 1};
    static final double[][] SRGB_D50 = {{0.4361, 0.2225, 0.0139}, {0.3851, 0.7169, 0.0971}, {0.1431, 0.0606, 0.7141}};

    static int sig(String s) {
        return ((s.charAt(0) & 255) << 24) | ((s.charAt(1) & 255) << 16) | ((s.charAt(2) & 255) << 8) | (s.charAt(3) & 255);
    }

    static byte[] be32(int v) {
        return new byte[] {(byte) (v >>> 24), (byte) (v >>> 16), (byte) (v >>> 8), (byte) v};
    }

    /** A big-endian writer for profile data. */
    static final class W {
        final ByteArrayOutputStream o = new ByteArrayOutputStream();

        W sig(String s) {
            return u32(GenPdfDct.sig(s));
        }

        W u32(int v) {
            o.writeBytes(be32(v));
            return this;
        }

        W u16(int v) {
            o.write(v >>> 8);
            o.write(v);
            return this;
        }

        W u8(int v) {
            o.write(v);
            return this;
        }

        W s15(double v) {
            return u32((int) Math.round(v * 65536.0));
        }

        W f32(double v) {
            return u32(Float.floatToIntBits((float) v));
        }

        W bytes(byte[] b) {
            o.writeBytes(b);
            return this;
        }

        W align() {
            while (o.size() % 4 != 0) {
                o.write(0);
            }
            return this;
        }

        int size() {
            return o.size();
        }

        byte[] get() {
            return o.toByteArray();
        }
    }

    /** A profile from its header fields and (signature, payload) pairs; a payload given twice is one linked tag. */
    static byte[] prof(String cls, String cs, String pcs, int version, Object... tags) {
        int n = tags.length / 2, start = 132 + 12 * n;
        W body = new W();
        int[] off = new int[n], size = new int[n];
        IdentityHashMap<byte[], Integer> seen = new IdentityHashMap<>();
        for (int i = 0; i < n; i++) {
            byte[] d = (byte[]) tags[2 * i + 1];
            Integer at = seen.get(d);
            if (at == null) {
                body.align();
                at = start + body.size();
                seen.put(d, at);
                body.bytes(d);
            }
            off[i] = at;
            size[i] = d.length;
        }
        body.align();
        W w = new W().u32(start + body.size()).sig("lcms").u32(version).sig(cls).sig(cs).sig(pcs);
        w.u16(2026).u16(12).u16(11).u16(10).u16(9).u16(8).sig("acsp").sig("APPL").u32(0).u32(0).u32(0).u32(0).u32(0);
        w.u32(0).s15(0.9642).s15(1.0).s15(0.8249).sig("lcms");
        while (w.size() < 128) {
            w.u8(0);
        }
        w.u32(n);
        for (int i = 0; i < n; i++) {
            w.sig((String) tags[2 * i]).u32(off[i]).u32(size[i]);
        }
        return w.bytes(body.get()).get();
    }

    /** p with the 32-bit value at pos replaced. */
    static byte[] patch(byte[] p, int pos, int v) {
        byte[] q = p.clone();
        System.arraycopy(be32(v), 0, q, pos, 4);
        return q;
    }

    static Object[] plus(Object[] a, Object... b) {
        Object[] r = Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, r, a.length, b.length);
        return r;
    }

    /** The pairs with tag's payload replaced (null drops it). */
    static Object[] with(Object[] a, String tag, byte[] d) {
        List<Object> r = new ArrayList<>();
        for (int i = 0; i < a.length; i += 2) {
            if (!a[i].equals(tag)) {
                r.add(a[i]);
                r.add(a[i + 1]);
            } else if (d != null) {
                r.add(a[i]);
                r.add(d);
            }
        }
        return r.toArray();
    }

    static byte[] xyz(double x, double y, double z) {
        return new W().sig("XYZ ").u32(0).s15(x).s15(y).s15(z).get();
    }

    static byte[] gamma(double g) {
        return new W().sig("curv").u32(0).u32(1).u16((int) Math.round(g * 256)).get();
    }

    static byte[] curv(int[] t) {
        W w = new W().sig("curv").u32(0).u32(t.length);
        for (int v : t) {
            w.u16(v);
        }
        return w.get();
    }

    static byte[] para(int type, double... p) {
        W w = new W().sig("para").u32(0).u16(type).u16(0);
        for (double v : p) {
            w.s15(v);
        }
        return w.get();
    }

    static double[] paraParams(int t) {
        switch (t) {
            case 0:
                return new double[] {2.2};
            case 1:
                return new double[] {2.4, 1.05, -0.05};
            case 2:
                return new double[] {1.8, 0.95, 0.05, 0.02};
            case 3:
                return new double[] {2.4, 1 / 1.055, 0.055 / 1.055, 1 / 12.92, 0.04045};
            default:
                return new double[] {2.6, 0.9, 0.1, 0.08, 0.05, 0.01, 0.02};
        }
    }

    static byte[] sf32(double... v) {
        W w = new W().sig("sf32").u32(0);
        for (double x : v) {
            w.s15(x);
        }
        return w.get();
    }

    static byte[] clrt(int count, int entries) {
        W w = new W().sig("clrt").u32(0).u32(count);
        for (int i = 0; i < entries; i++) {
            w.bytes(Arrays.copyOf(ascii("colorant " + i), 32)).u16(20000 + 1000 * i).u16(32768).u16(30000);
        }
        return w.get();
    }

    static int[] ramp(int n, double g) {
        int[] t = new int[n];
        for (int i = 0; i < n; i++) {
            t[i] = n < 2 ? 0 : (int) Math.round(65535 * Math.pow(i / (double) (n - 1), g));
        }
        return t;
    }

    static int[] same(int in, int n) {
        int[] p = new int[in];
        Arrays.fill(p, n);
        return p;
    }

    /** Smooth grid values in [0, max], the first input slowest. */
    static int[] grid(int in, int out, int[] pts, int max) {
        double[][] w = new double[out][in + 1];
        for (double[] r : w) {
            for (int k = 0; k <= in; k++) {
                r[k] = RI.nextDouble() * 1.2 - 0.3;
            }
        }
        int total = 1;
        for (int k = 0; k < in; k++) {
            total *= pts[k];
        }
        int[] v = new int[total * out];
        double[] x = new double[in];
        for (int i = 0; i < total; i++) {
            int rem = i;
            for (int k = in - 1; k >= 0; k--) {
                x[k] = pts[k] < 2 ? 0 : (rem % pts[k]) / (double) (pts[k] - 1);
                rem /= pts[k];
            }
            for (int o = 0; o < out; o++) {
                double s = w[o][in] * 0.5;
                for (int k = 0; k < in; k++) {
                    s += w[o][k] * x[k] / in + 0.2 * w[o][k] * x[k] * x[(k + 1) % in];
                }
                v[i * out + o] = (int) Math.round(Math.max(0, Math.min(1, s)) * max);
            }
        }
        return v;
    }

    static byte[] lut16(int in, int out, int g, double[] m, int nIn, int nOut) {
        W w = new W().sig("mft2").u32(0).u8(in).u8(out).u8(g).u8(0);
        for (double v : m) {
            w.s15(v);
        }
        w.u16(nIn).u16(nOut);
        for (int c = 0; c < in; c++) {
            for (int v : ramp(nIn, 1 / (1.1 + 0.1 * c))) {
                w.u16(v);
            }
        }
        for (int v : grid(in, out, same(in, g), 65535)) {
            w.u16(v);
        }
        for (int c = 0; c < out; c++) {
            for (int v : ramp(nOut, 1.1 + 0.05 * c)) {
                w.u16(v);
            }
        }
        return w.get();
    }

    static byte[] lut8(int in, int out, int g, double[] m) {
        W w = new W().sig("mft1").u32(0).u8(in).u8(out).u8(g).u8(0);
        for (double v : m) {
            w.s15(v);
        }
        for (int c = 0; c < in; c++) {
            for (int v : ramp(256, 1 / 1.2)) {
                w.u8(v >> 8);
            }
        }
        for (int v : grid(in, out, same(in, g), 255)) {
            w.u8(v);
        }
        for (int c = 0; c < out; c++) {
            for (int v : ramp(256, 1.2)) {
                w.u8(v >> 8);
            }
        }
        return w.get();
    }

    /** An mAB/mBA curve set: curv gammas (0), para (1) or curv tables (2). */
    static byte[] curveSet(int n, int kind) {
        W w = new W();
        for (int c = 0; c < n; c++) {
            if (kind == 0) {
                w.bytes(gamma(1.0 + 0.3 * c));
            } else if (kind == 1) {
                w.bytes(para(c % 5, paraParams(c % 5)));
            } else {
                w.bytes(curv(ramp(17 + 2 * c, 0.8 + 0.2 * c)));
            }
            w.align();
        }
        return w.get();
    }

    static byte[] clutElem(int in, int out, int[] pts, int prec) {
        W w = new W();
        for (int k = 0; k < 16; k++) {
            w.u8(k < in ? pts[k] : 0);
        }
        w.u8(prec).u8(0).u8(0).u8(0);
        for (int v : grid(in, out, pts, prec == 1 ? 255 : 65535)) {
            if (prec == 1) {
                w.u8(v);
            } else {
                w.u16(v);
            }
        }
        return w.align().get();
    }

    static byte[] matElem(double[] m, double... off) {
        W w = new W();
        for (double v : m) {
            w.s15(v);
        }
        for (double v : off) {
            w.s15(v);
        }
        return w.get();
    }

    /** mAB (a2b) or mBA from its elements (null when absent), laid out in processing order. */
    static byte[] mab(boolean a2b, int in, int out, byte[] a, byte[] clut, byte[] m, byte[] mat, byte[] b) {
        byte[][] order = a2b ? new byte[][] {a, clut, m, mat, b} : new byte[][] {b, mat, m, clut, a};
        int[] at = new int[5];
        W body = new W();
        for (int i = 0; i < 5; i++) {
            if (order[i] != null) {
                at[i] = 32 + body.size();
                body.bytes(order[i]).align();
            }
        }
        int offA = a2b ? at[0] : at[4], offClut = a2b ? at[1] : at[3], offM = at[2];
        int offMat = a2b ? at[3] : at[1], offB = a2b ? at[4] : at[0];
        return new W().sig(a2b ? "mAB " : "mBA ").u32(0).u8(in).u8(out).u16(0)
            .u32(offB).u32(offMat).u32(offM).u32(offClut).u32(offA).bytes(body.get()).get();
    }

    /** Elements behind a position table whose offsets count from the start. */
    static W positioned(W head, int fixed, byte[]... elems) {
        int start = fixed + 8 * elems.length;
        W table = new W(), body = new W();
        for (byte[] e : elems) {
            table.u32(start + body.size()).u32(e.length);
            body.bytes(e).align();
        }
        return head.bytes(table.get()).bytes(body.get());
    }

    static byte[] mpet(int in, int out, byte[]... elems) {
        return positioned(new W().sig("mpet").u32(0).u16(in).u16(out).u32(elems.length), 16, elems).get();
    }

    static byte[] matf(int in, int out) {
        W w = new W().sig("matf").u32(0).u16(in).u16(out);
        for (int i = 0; i < in * out; i++) {
            w.f32((i % (in + 1) == 0 ? 0.8 : 0.1) + RI.nextDouble() * 0.05);
        }
        for (int o = 0; o < out; o++) {
            w.f32(RI.nextDouble() * 0.02);
        }
        return w.get();
    }

    static byte[] clutf(int in, int out, int g) {
        W w = new W().sig("clut").u32(0).u16(in).u16(out);
        for (int k = 0; k < 16; k++) {
            w.u8(k < in ? g : 0);
        }
        for (int v : grid(in, out, same(in, g), 65535)) {
            w.f32(v / 65535.0);
        }
        return w.get();
    }

    static byte[] curf(int kind, int c) {
        W w = new W().sig("curf").u32(0);
        if (kind == 0) {
            w.u16(1).u16(0).sig("parf").u32(0).u16(0).u16(0).f32(1.0 + 0.2 * c).f32(1).f32(0).f32(0);
        } else if (kind == 1) {
            w.u16(3).u16(0).f32(0).f32(1);
            w.sig("parf").u32(0).u16(0).u16(0).f32(1).f32(1).f32(0).f32(0);
            w.sig("samf").u32(0).u32(8);
            for (int i = 1; i <= 8; i++) {
                w.f32(Math.pow(i / 8.0, 1.5 + 0.1 * c));
            }
            w.sig("parf").u32(0).u16(1).u16(0).f32(1).f32(1).f32(1).f32(0).f32(0);
        } else {
            w.u16(1).u16(0).sig("parf").u32(0).u16(2).u16(0).f32(2.0).f32(0.9).f32(0.1).f32(0.05).f32(0.01);
        }
        return w.get();
    }

    static byte[] cvst(int n, int kind) {
        byte[][] curves = new byte[n][];
        for (int c = 0; c < n; c++) {
            curves[c] = curf(kind, c);
        }
        return positioned(new W().sig("cvst").u32(0).u16(n).u16(n), 12, curves).get();
    }

    static byte[] element(String sig, int in, int out) {
        return new W().sig(sig).u32(0).u16(in).u16(out).get();
    }

    static Object[] mtxTags(byte[] r, byte[] g, byte[] b, double[][] c) {
        return new Object[] {"wtpt", xyz(0.9642, 1.0, 0.8249), "rXYZ", xyz(c[0][0], c[0][1], c[0][2]),
            "gXYZ", xyz(c[1][0], c[1][1], c[1][2]), "bXYZ", xyz(c[2][0], c[2][1], c[2][2]), "rTRC", r, "gTRC", g, "bTRC", b};
    }

    static byte[] wtpt() {
        return xyz(0.9642, 1.0, 0.8249);
    }

    /** RGB profiles with A2B0/B2A0 of a kind, Lab PCS unless XYZ. */
    static Object[] lutTags(int in, int out, int g, boolean eight, double[] m) {
        return new Object[] {"wtpt", wtpt(), "A2B0", eight ? lut8(in, out, g, m) : lut16(in, out, g, m, 256, 256),
            "B2A0", eight ? lut8(out, in, g, m) : lut16(out, in, g, m, 256, 256)};
    }

    static void craftedProfiles(Map<String, byte[]> ps) {
        double[] mat = {0.9, 0.05, 0.05, 0.1, 0.8, 0.1, 0.02, 0.08, 0.9};
        Object[] base = mtxTags(gamma(2.2), gamma(1.8), gamma(2.4), SRGB_D50);
        byte[] mtx = prof("mntr", "RGB ", "XYZ ", V2, base);
        ps.put("mtx_gamma_v2", mtx);
        ps.put("mtx_para_v4", prof("mntr", "RGB ", "XYZ ", V4, plus(mtxTags(para(0, paraParams(0)), para(3, paraParams(3)),
            para(4, paraParams(4)), SRGB_D50), "chad", sf32(1.0479, 0.0229, -0.0502, 0.0296, 0.9904, -0.0171, -0.0092, 0.0151, 0.7519))));
        ps.put("mtx_para12", prof("mntr", "RGB ", "XYZ ", V4, mtxTags(para(1, paraParams(1)), para(2, paraParams(2)),
            para(1, 1.0, 1.0, 0.0), SRGB_D50)));
        byte[] shared = curv(ramp(256, 2.0));
        ps.put("mtx_table_linked", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(shared, shared, shared, SRGB_D50)));
        ps.put("mtx_table_1024", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(curv(ramp(1024, 1.7)), curv(ramp(2, 1)),
            curv(ramp(4096, 2.6)), SRGB_D50)));
        ps.put("mtx_identity_curves", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(curv(new int[0]), curv(new int[0]),
            curv(new int[0]), SRGB_D50)));
        ps.put("mtx_gamma_1", prof("mntr", "RGB ", "XYZ ", V4, mtxTags(gamma(1), gamma(1), gamma(1), SRGB_D50)));
        ps.put("mtx_gamma_0", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(gamma(0), gamma(0.5), gamma(8), SRGB_D50)));
        int[] wild = new int[64];
        for (int i = 0; i < wild.length; i++) {
            wild[i] = RI.nextInt(65536);
        }
        int[] down = ramp(256, 2.2);
        for (int i = 0; i < down.length / 2; i++) {
            int t = down[i];
            down[i] = down[down.length - 1 - i];
            down[down.length - 1 - i] = t;
        }
        ps.put("mtx_nonmono", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(curv(wild), gamma(2.2), curv(wild), SRGB_D50)));
        ps.put("mtx_descending", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(curv(down), curv(down), curv(down), SRGB_D50)));
        double[][] sing = {SRGB_D50[0], SRGB_D50[0], SRGB_D50[2]};
        ps.put("mtx_singular", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(gamma(2.2), gamma(2.2), gamma(2.2), sing)));
        ps.put("mtx_zero", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(gamma(2.2), gamma(2.2), gamma(2.2), new double[3][3])));
        ps.put("mtx_negative", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(gamma(2.2), gamma(2.2), gamma(2.2),
            new double[][] {{0.6, 0.3, -0.05}, {0.3, 0.75, 0.1}, {-0.1, -0.05, 0.8}})));
        ps.put("mtx_big", prof("mntr", "RGB ", "XYZ ", V2, mtxTags(gamma(2.2), gamma(2.2), gamma(2.2),
            new double[][] {{3.5, 2.0, 0.1}, {1.5, 4.0, 0.3}, {0.2, 0.1, 6.0}})));
        ps.put("mtx_lab_pcs", prof("mntr", "RGB ", "Lab ", V2, base));
        ps.put("mtx_clrt", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "clrt", clrt(3, 3))));
        ps.put("mtx_prtr", prof("prtr", "RGB ", "XYZ ", V2, base));
        ps.put("mtx_scnr", prof("scnr", "RGB ", "XYZ ", V4, base));
        ps.put("mtx_spac", prof("spac", "RGB ", "XYZ ", V2, base));
        ps.put("mtx_no_btrc", prof("mntr", "RGB ", "XYZ ", V2, with(base, "bTRC", null)));
        ps.put("mtx_no_wtpt", prof("mntr", "RGB ", "XYZ ", V2, with(base, "wtpt", null)));
        ps.put("mtx_text", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "cprt", new W().sig("text").u32(0).bytes(ascii("No rights\0")).get())));
        for (int intent = 1; intent <= 4; intent++) {
            ps.put("mtx_intent" + intent, patch(mtx, 64, intent));
        }
        for (int v : new int[] {0, 0x02000000, 0x04400000, 0x05000000, 0x05100000, 0x7f000000}) {
            ps.put("mtx_version_" + Integer.toHexString(v), patch(mtx, 8, v));
        }
        ps.put("mtx_class_bad", patch(mtx, 12, sig("xxxx")));
        // corruptions
        ps.put("dup_tag", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "rXYZ", xyz(0.5, 0.25, 0.01))));
        ps.put("rxyz_as_curv", prof("mntr", "RGB ", "XYZ ", V2, with(base, "rXYZ", gamma(2.2))));
        ps.put("rtrc_unknown", prof("mntr", "RGB ", "XYZ ", V2, with(base, "rTRC", new W().sig("abcd").u32(0).u32(1).u32(2).get())));
        ps.put("rtrc_nonascii", prof("mntr", "RGB ", "XYZ ", V2, with(base, "rTRC",
            new W().u8(0xC3).u8(0xA9).u8(0).u8(0x41).u32(0).u32(1).u32(2).get())));
        ps.put("rxyz_short", prof("mntr", "RGB ", "XYZ ", V2, with(base, "rXYZ", new W().sig("XYZ ").u32(0).get())));
        ps.put("wtpt_short", prof("mntr", "RGB ", "XYZ ", V2, with(base, "wtpt", new W().sig("XYZ ").get())));
        ps.put("wtpt_curv", prof("mntr", "RGB ", "XYZ ", V2, with(base, "wtpt", gamma(1.0))));
        ps.put("curv_bigcount", prof("mntr", "RGB ", "XYZ ", V2, with(base, "gTRC",
            new W().sig("curv").u32(0).u32(0x10000).u16(1).u16(2).get())));
        ps.put("para_type5", prof("mntr", "RGB ", "XYZ ", V4, with(base, "rTRC", para(5, paraParams(4)))));
        ps.put("para_type7", prof("mntr", "RGB ", "XYZ ", V4, with(base, "rTRC", para(7, paraParams(4)))));
        ps.put("para_short", prof("mntr", "RGB ", "XYZ ", V4, with(base, "rTRC", para(4, 2.2, 1.0))));
        ps.put("clrt_bigcount", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "clrt", clrt(0xFFFF, 2))));
        ps.put("clrt_17", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "clrt", clrt(17, 17))));
        ps.put("clrt_xyz", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "clrt", xyz(0.1, 0.2, 0.3))));
        int entry = 132 + 12 * 4;
        ps.put("rtrc_into_table", patch(mtx, entry + 4, 132));
        ps.put("rtrc_size0", patch(mtx, entry + 8, 0));
        ps.put("rtrc_size4", patch(mtx, entry + 8, 4));
        ps.put("tags_101", patch(mtx, 128, 101));
        // gray
        Object[] gray = {"wtpt", wtpt(), "kTRC", gamma(2.2)};
        ps.put("gray_gamma", prof("mntr", "GRAY", "XYZ ", V2, gray));
        ps.put("gray_para_v4", prof("mntr", "GRAY", "XYZ ", V4, "wtpt", wtpt(), "kTRC", para(3, paraParams(3))));
        ps.put("gray_table", prof("mntr", "GRAY", "XYZ ", V2, "wtpt", wtpt(), "kTRC", curv(ramp(300, 0.45))));
        ps.put("gray_lab_pcs", prof("mntr", "GRAY", "Lab ", V2, gray));
        ps.put("gray_no_ktrc", prof("mntr", "GRAY", "XYZ ", V2, "wtpt", wtpt()));
        ps.put("gray_lut16", prof("mntr", "GRAY", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(1, 3, 17, ID, 2, 256),
            "B2A0", lut16(3, 1, 9, ID, 256, 2)));
        // LUT-based
        ps.put("lut16_lab", prof("mntr", "RGB ", "Lab ", V2, lutTags(3, 3, 9, false, ID)));
        ps.put("lut16_xyz_matrix", prof("mntr", "RGB ", "XYZ ", V2, lutTags(3, 3, 5, false, mat)));
        ps.put("lut16_grid2", prof("mntr", "RGB ", "Lab ", V2, lutTags(3, 3, 2, false, ID)));
        ps.put("lut16_grid13", prof("mntr", "RGB ", "Lab ", V2, lutTags(3, 3, 13, false, ID)));
        ps.put("lut16_entries2", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(3, 3, 5, ID, 2, 4096),
            "B2A0", lut16(3, 3, 5, ID, 4096, 2)));
        ps.put("lut16_v4", prof("mntr", "RGB ", "Lab ", V4, lutTags(3, 3, 7, false, ID)));
        ps.put("lut16_v4_matrix", prof("mntr", "RGB ", "XYZ ", V4, lutTags(3, 3, 5, false, mat)));
        ps.put("lut8_lab", prof("mntr", "RGB ", "Lab ", V2, lutTags(3, 3, 9, true, ID)));
        ps.put("lut8_xyz", prof("mntr", "RGB ", "XYZ ", V2, lutTags(3, 3, 6, true, mat)));
        ps.put("lut16_a2b_only", prof("scnr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(3, 3, 9, ID, 256, 256)));
        ps.put("lut16_b2a_only", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "B2A0", lut16(3, 3, 9, ID, 256, 256)));
        ps.put("lut16_intent1_only", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B1", lut16(3, 3, 5, ID, 256, 256),
            "B2A1", lut16(3, 3, 5, ID, 256, 256)));
        ps.put("lut16_with_mtx", prof("mntr", "RGB ", "XYZ ", V2, plus(base, "A2B0", lut16(3, 3, 5, ID, 256, 256),
            "B2A0", lut16(3, 3, 5, ID, 256, 256))));
        ps.put("lut16_grid1", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(3, 3, 1, ID, 256, 256),
            "B2A0", lut16(3, 3, 5, ID, 256, 256)));
        ps.put("lut16_entries1", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(3, 3, 5, ID, 1, 256),
            "B2A0", lut16(3, 3, 5, ID, 256, 256)));
        ps.put("lut16_in4", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(4, 3, 3, ID, 16, 16),
            "B2A0", lut16(3, 3, 5, ID, 256, 256)));
        byte[] l16 = lut16(3, 3, 9, ID, 256, 256);
        ps.put("lut16_truncated", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", Arrays.copyOf(l16, l16.length / 2),
            "B2A0", lut16(3, 3, 5, ID, 256, 256)));
        byte[] l8 = lut8(3, 3, 9, ID);
        ps.put("lut8_truncated", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut8(3, 3, 5, ID),
            "B2A0", Arrays.copyOf(l8, 1000)));
        // mAB / mBA
        ps.put("mab_full", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, curveSet(3, 1), clutElem(3, 3, new int[] {5, 7, 6}, 2), curveSet(3, 2), matElem(mat, 0.01, 0, -0.01),
                curveSet(3, 0)),
            "B2A0", mab(false, 3, 3, curveSet(3, 1), clutElem(3, 3, same(3, 7), 2), curveSet(3, 0), matElem(ID, 0, 0, 0), curveSet(3, 2))));
        ps.put("mab_b_only", prof("mntr", "RGB ", "XYZ ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, null, null, null, null, curveSet(3, 1)), "B2A0", mab(false, 3, 3, null, null, null, null, curveSet(3, 0))));
        ps.put("mab_clut8", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, curveSet(3, 0), clutElem(3, 3, same(3, 9), 1), null, null, curveSet(3, 2)),
            "B2A0", mab(false, 3, 3, curveSet(3, 2), clutElem(3, 3, same(3, 9), 1), null, null, curveSet(3, 0))));
        ps.put("mab_matrix", prof("mntr", "RGB ", "XYZ ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, null, null, curveSet(3, 0), matElem(mat, 0, 0, 0), curveSet(3, 1)),
            "B2A0", mab(false, 3, 3, null, null, curveSet(3, 2), matElem(ID, 0.02, 0, 0), curveSet(3, 0))));
        ps.put("mab_in_v2", prof("mntr", "RGB ", "Lab ", V2, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, curveSet(3, 0), clutElem(3, 3, same(3, 5), 2), null, null, curveSet(3, 0)),
            "B2A0", mab(false, 3, 3, curveSet(3, 0), clutElem(3, 3, same(3, 5), 2), null, null, curveSet(3, 0))));
        ps.put("lut16_matrix_in_v4", prof("mntr", "RGB ", "XYZ ", V4, "wtpt", wtpt(), "A2B0", lut16(3, 3, 5, mat, 256, 256),
            "B2A0", lut16(3, 3, 5, mat, 256, 256)));
        ps.put("mab_clut_grid1", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, curveSet(3, 0), clutElem(3, 3, new int[] {1, 5, 5}, 2), null, null, curveSet(3, 0)),
            "B2A0", mab(false, 3, 3, curveSet(3, 0), null, null, null, null)));
        ps.put("mab_clut_prec3", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 3, 3, curveSet(3, 0), clutElem(3, 3, same(3, 3), 3), null, null, curveSet(3, 0)),
            "B2A0", mab(false, 3, 3, curveSet(3, 0), null, null, null, null)));
        byte[] badOff = mab(true, 3, 3, null, null, null, null, curveSet(3, 0));
        ps.put("mab_bad_offset", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(), "A2B0", patch(badOff, 12, 5000),
            "B2A0", mab(false, 3, 3, curveSet(3, 0), null, null, null, null)));
        ps.put("mab_channels", prof("mntr", "RGB ", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 4, 3, curveSet(4, 0), clutElem(4, 3, same(4, 3), 2), null, null, curveSet(3, 0)),
            "B2A0", mab(false, 3, 3, curveSet(3, 0), null, null, null, null)));
        // multiProcessElements
        Object[] lab = lutTags(3, 3, 5, false, ID);
        ps.put("mpet_lab", prof("mntr", "RGB ", "Lab ", V4, plus(lab, "D2B0", mpet(3, 3, cvst(3, 0), matf(3, 3), clutf(3, 3, 5)),
            "B2D0", mpet(3, 3, clutf(3, 3, 5), cvst(3, 2)))));
        ps.put("mpet_xyz", prof("mntr", "RGB ", "XYZ ", V4, plus(base, "D2B0", mpet(3, 3, cvst(3, 1), matf(3, 3)),
            "B2D0", mpet(3, 3, matf(3, 3), cvst(3, 0)))));
        ps.put("mpet_acs", prof("mntr", "RGB ", "XYZ ", V4, plus(base, "D2B0", mpet(3, 3, element("bACS", 3, 3), matf(3, 3),
            element("eACS", 3, 3)), "B2D0", mpet(3, 3, matf(3, 3)))));
        ps.put("mpet_unknown", prof("mntr", "RGB ", "XYZ ", V4, plus(base, "D2B0", mpet(3, 3, element("xxxx", 3, 3)),
            "B2D0", mpet(3, 3, matf(3, 3)))));
        ps.put("mpet_mismatch", prof("mntr", "RGB ", "XYZ ", V4, plus(base, "D2B0", mpet(3, 3, matf(3, 4)),
            "B2D0", mpet(3, 3, matf(3, 3)))));
        ps.put("mpet_empty", prof("mntr", "RGB ", "XYZ ", V4, plus(base, "D2B0", mpet(3, 3), "B2D0", mpet(3, 3))));
        // device classes and colour spaces
        ps.put("prtr_lut", prof("prtr", "RGB ", "Lab ", V2, plus(lutTags(3, 3, 7, false, ID), "A2B1", lut16(3, 3, 5, ID, 256, 256),
            "B2A1", lut16(3, 3, 5, ID, 256, 256))));
        ps.put("link_rgb", prof("link", "RGB ", "RGB ", V4, "A2B0", lut16(3, 3, 5, ID, 256, 256)));
        ps.put("link_rgb_clot", prof("link", "RGB ", "RGB ", V4, "A2B0", lut16(3, 3, 5, ID, 256, 256), "clot", clrt(3, 3)));
        ps.put("link_cmyk", prof("link", "RGB ", "CMYK", V4, "A2B0", lut16(3, 4, 5, ID, 256, 256)));
        ps.put("abst_lab", prof("abst", "Lab ", "Lab ", V4, "A2B0", lut16(3, 3, 5, ID, 256, 256)));
        ps.put("lab_spac", prof("spac", "Lab ", "Lab ", V2, lutTags(3, 3, 3, false, ID)));
        ps.put("xyz_spac", prof("spac", "XYZ ", "XYZ ", V2, lutTags(3, 3, 3, false, ID)));
        ps.put("nmcl", prof("nmcl", "RGB ", "Lab ", V2, lutTags(3, 3, 3, false, ID)));
        ps.put("cmyk_prtr", prof("prtr", "CMYK", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(4, 3, 5, ID, 256, 256),
            "B2A0", lut16(3, 4, 7, ID, 256, 256)));
        ps.put("cmyk_v4", prof("prtr", "CMYK", "Lab ", V4, "wtpt", wtpt(),
            "A2B0", mab(true, 4, 3, curveSet(4, 0), clutElem(4, 3, same(4, 4), 2), null, null, curveSet(3, 0)),
            "B2A0", mab(false, 3, 4, curveSet(3, 0), clutElem(3, 4, same(3, 5), 2), null, null, curveSet(4, 2))));
        ps.put("cmy", prof("prtr", "CMY ", "Lab ", V2, lutTags(3, 3, 5, false, ID)));
        ps.put("ycbr", prof("spac", "YCbr", "XYZ ", V2, lutTags(3, 3, 5, false, ID)));
        ps.put("hsv", prof("mntr", "HSV ", "Lab ", V2, lutTags(3, 3, 5, false, ID)));
        ps.put("clr2", prof("prtr", "2CLR", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(2, 3, 9, ID, 256, 256),
            "B2A0", lut16(3, 2, 5, ID, 256, 256)));
        ps.put("clr6", prof("prtr", "6CLR", "Lab ", V2, "wtpt", wtpt(), "A2B0", lut16(6, 3, 3, ID, 64, 256),
            "B2A0", lut16(3, 6, 3, ID, 256, 64)));
    }

    static void crafted() {
        Map<String, byte[]> ps = new LinkedHashMap<>();
        tryGen("crafted profiles", () -> craftedProfiles(ps));
        String[] targets = {"eicc0_ycc", "eicc0_rgb", "eicc0_gray", "eicc0_cmyk"};
        for (Map.Entry<String, byte[]> e : ps.entrySet()) {
            for (String t : targets) {
                tryGen("crafted " + e.getKey() + " " + t, () -> {
                    byte[] b = bases.get(t);
                    byte[] p = e.getValue();
                    dvec(t, ins(b, afterApp0(b), app2(1, 1, p, 0, p.length)), "crafted ICC " + e.getKey());
                });
            }
        }
        tryGen("crafted split", () -> {
            byte[] b = bases.get("eicc0_ycc");
            byte[] p = ps.get("lut16_lab");
            int third = p.length / 3;
            dvec("eicc0_ycc", ins(b, afterApp0(b), cat(app2(1, 3, p, 0, third), app2(2, 3, p, third, third),
                app2(3, 3, p, 2 * third, p.length - 2 * third))), "crafted ICC split 3");
        });
        String[][] fuzz = {{"mtx_gamma_v2", "eicc0_ycc"}, {"mtx_para_v4", "eicc0_ycc"}, {"mtx_table_1024", "eicc0_rgb"},
            {"gray_gamma", "eicc0_gray"}, {"lut16_lab", "eicc0_ycc"}, {"lut8_xyz", "eicc0_ycc"}, {"mab_full", "eicc0_ycc"},
            {"mpet_lab", "eicc0_ycc"}, {"mpet_xyz", "eicc0_rgb"}, {"cmyk_prtr", "eicc0_cmyk"}, {"prtr_lut", "eicc0_ycc"}};
        for (String[] f : fuzz) {
            tryGen("crafted fuzz " + f[0], () -> {
                byte[] b = bases.get(f[1]);
                byte[] p = ps.get(f[0]);
                int at = afterApp0(b);
                String id = base("ecraft_" + f[0], ins(b, at, app2(1, 1, p, 0, p.length)), "crafted ICC " + f[0] + " on " + f[1]);
                byte[] d0 = bases.get(id);
                for (int i = 0; i < 25; i++) {
                    byte[] d = d0.clone();
                    int n = 1 + RI.nextInt(3);
                    for (int k = 0; k < n; k++) {
                        d[at + 18 + RI.nextInt(i < 8 ? Math.min(200, p.length) : p.length)] ^= (byte) (1 + RI.nextInt(255));
                    }
                    dvec(id, d, "crafted fuzz");
                }
            });
        }
        tryGen("crafted progressive", () -> {
            for (int h : new int[] {15, 40}) {
                byte[] b = iio(image(21, h, false), null, 75, true, false, null);
                String pid = baseVec("eiccprog" + h, b, "iio progressive colour 21x" + h + ", no ICC");
                int at = afterApp0(b);
                String[] names = h == 15 ? new String[] {"mtx_gamma_v2", "gray_gamma", "lut16_b2a_only", "cmyk_prtr", "mpet_lab"}
                    : new String[] {"mtx_gamma_v2", "gray_gamma"};
                for (String name : names) {
                    byte[] p = ps.get(name);
                    byte[] d = ins(b, at, app2(1, 1, p, 0, p.length));
                    String id = baseVec(pid + "_" + name, d, "progressive + crafted ICC " + name);
                    int first = find(d, 0xDA);
                    for (int i = first + 2; i + 1 < d.length; i++) {
                        int m = d[i + 1] & 255;
                        if ((d[i] & 255) == 0xFF && m != 0 && m != 0xFF && (m < 0xD0 || m > 0xD7)) {
                            dvec(id, Arrays.copyOf(d, i), "progressive truncated before marker " + Integer.toHexString(m));
                            if (i + 4 < d.length) {
                                // a marker segment libjpeg refuses, read before or after the first row
                                byte[] bad = d.clone();
                                bad[i + 4] ^= 0x7f;
                                dvec(id, bad, "progressive with marker " + Integer.toHexString(m) + " corrupted");
                            }
                        }
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------ real ICC profiles

    /** {@code p} as the APP2 chunks of at most 65519 bytes an encoder writes. */
    static byte[] app2All(byte[] p) {
        int max = 65519, count = (p.length + max - 1) / max;
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        for (int i = 0; i < count; i++) {
            int off = i * max;
            o.writeBytes(app2(i + 1, count, p, off, Math.min(max, p.length - off)));
        }
        return o.toByteArray();
    }

    /**
     * Section 11: PDFBox's own ISOcoated_v2_300_bas.icc (a 1 MB v2 CMYK
     * printer profile of lut16 tags, the only ICC file in the image beyond
     * the JDK's) and jdk21u's test/jdk/java/awt/color/ICC_Profile/
     * ValidateICCHeaderData/invalidSRGB.icc (the JDK's sRGB.pf with a zero
     * profile class), each embedded whole, then the first fuzzed.
     */
    static void realProfiles() {
        Random rr = new Random(20261212L);
        Map<String, byte[]> ps = new LinkedHashMap<>();
        tryGen("real ISOcoated", () -> {
            try (InputStream in = COSName.class.getResourceAsStream("/org/apache/pdfbox/resources/icc/ISOcoated_v2_300_bas.icc")) {
                ps.put("isocoated", in.readAllBytes());
            }
        });
        tryGen("real invalidSRGB", () -> {
            java.nio.file.FileSystem jrt = java.nio.file.FileSystems.getFileSystem(java.net.URI.create("jrt:/"));
            byte[] p = java.nio.file.Files.readAllBytes(jrt.getPath("/modules/java.desktop/sun/java2d/cmm/profiles/sRGB.pf"));
            Arrays.fill(p, 12, 16, (byte) 0);
            ps.put("invalid_srgb", p);
        });
        for (Map.Entry<String, byte[]> e : ps.entrySet()) {
            tryGen("real md5 " + e.getKey(), () -> info.println("# real " + e.getKey() + " " + e.getValue().length + " md5 " + hex(md5(e.getValue()))));
            String[] targets = e.getKey().equals("isocoated") ? new String[] {"eicc0_cmyk", "eicc0_ycc"}
                : new String[] {"eicc0_ycc", "eicc0_rgb", "eicc0_gray", "eicc0_cmyk"};
            for (String t : targets) {
                tryGen("real " + e.getKey() + " " + t, () -> {
                    byte[] b = bases.get(t);
                    byte[] p = e.getValue();
                    int at = afterApp0(b);
                    String id = base("ereal_" + e.getKey() + "_" + t.substring(6), ins(b, at, app2All(p)), "real ICC " + e.getKey() + " on " + t);
                    vec("@" + id, bases.get(id));
                    if (!e.getKey().equals("isocoated")) {
                        return;
                    }
                    byte[] d0 = bases.get(id);
                    for (int i = 0; i < 30; i++) {
                        byte[] d = d0.clone();
                        int n = 1 + rr.nextInt(3);
                        for (int k = 0; k < n; k++) {
                            // header and tag table, then a lut16's header, then anywhere
                            int off = i < 10 ? rr.nextInt(300) : i < 20 ? 1408 + rr.nextInt(52) : rr.nextInt(p.length);
                            int chunk = off / 65519;
                            d[at + chunk * (4 + 14) + 18 + off] ^= (byte) (1 + rr.nextInt(255));
                        }
                        dvec(id, d, "real ICC fuzz");
                    }
                });
            }
        }
    }

    static void probes(Map<String, String> named) {
        tryGen("probe a", () -> {
            for (String key : new String[] {"e444_17x13", "e420_17x13"}) {
                byte[] b = bases.get(named.get(key));
                BufferedImage img = ImageIO.read(new ByteArrayInputStream(b));
                byte[] o = decodeRaw(b);
                int rgbM = 0, bgrM = 0, n = img.getWidth() * img.getHeight();
                for (int i = 0; i < n; i++) {
                    int p = img.getRGB(i % img.getWidth(), i / img.getWidth());
                    int r = (p >> 16) & 255, g = (p >> 8) & 255, bl = p & 255;
                    int o0 = o[3 * i] & 255, o1 = o[3 * i + 1] & 255, o2 = o[3 * i + 2] & 255;
                    if (o0 == r && o1 == g && o2 == bl) {
                        rgbM++;
                    }
                    if (o0 == bl && o1 == g && o2 == r) {
                        bgrM++;
                    }
                }
                probe.println("(a) " + key + " ImageIO.read type=" + img.getType() + " first getRGB=" + Integer.toHexString(img.getRGB(0, 0))
                    + " out[0..3]=" + hex(Arrays.copyOf(o, 3)) + " len=" + o.length + " pixels matching RGB=" + rgbM + " BGR=" + bgrM + " of " + n);
            }
        });
        tryGen("probe b", () -> {
            byte[] b = bases.get(named.get("e420_17x13"));
            probe.println("(b) 7878+jpeg: " + decodeRes(cat(h("7878"), b)));
            probe.println("(b) x*4096+jpeg: " + decodeRes(cat(fill(4096, 'x'), b)));
            probe.println("(b) jpeg alone: " + decodeRes(b));
        });
        tryGen("probe c", () -> {
            for (String[] pr : new String[][] {{"iiccsrgbgray", "gray+sRGB"}, {"iicclincol", "YCbCr+LINEAR_RGB"}, {"iiccsrgbcol", "YCbCr+sRGB"},
                {"iiccgraygray", "gray+GRAY"}, {"iiccxyzcol", "YCbCr+XYZ"}}) {
                byte[] b = bases.get(pr[0]);
                if (b == null) {
                    probe.println("(c) " + pr[1] + " missing");
                    continue;
                }
                // the same image without the ICC: strip APP2 segments
                ByteArrayOutputStream o = new ByteArrayOutputStream();
                o.writeBytes(h("FFD8"));
                int end = 2;
                for (int[] sg : segs(b)) {
                    if (sg[1] != 0xE2) {
                        o.write(b, sg[0], sg[1] == 0xDA ? 0 : sg[2]);
                    }
                    end = sg[0];
                }
                o.write(b, end, b.length - end);
                byte[] stripped = o.toByteArray();
                String with = decodeRes(b), without = decodeRes(stripped);
                String fw = "", fo = "";
                try {
                    fw = hex(Arrays.copyOf(decodeRaw(b), 6));
                } catch (Throwable t) {
                    fw = t.toString();
                }
                try {
                    fo = hex(Arrays.copyOf(decodeRaw(stripped), 6));
                } catch (Throwable t) {
                    fo = t.toString();
                }
                probe.println("(c) " + pr[1] + ": with=" + with + " first=" + fw + " | without=" + without + " first=" + fo
                    + " same=" + with.equals(without));
            }
        });
    }
}
