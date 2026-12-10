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
