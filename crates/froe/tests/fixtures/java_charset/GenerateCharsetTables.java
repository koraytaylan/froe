/*
 * Dumps the decoding state of every charset of the running JVM into one
 * binary file, for froe's port of the JDK charset decoders
 * (crates/froe/src/java_charset). Run it in the pinned image's JVM:
 *
 *   java --add-opens java.base/sun.nio.cs=ALL-UNNAMED \
 *        --add-opens jdk.charsets/sun.nio.cs.ext=ALL-UNNAMED \
 *        --add-opens java.base/java.nio.charset=ALL-UNNAMED \
 *        GenerateCharsetTables.java <out-file>
 *
 * For every charset of Charset.availableCharsets() it walks the fields of a
 * fresh decoder (instance fields, the static fields of the decoder class,
 * its superclasses up to CharsetDecoder, and of their enclosing classes),
 * descending into fields that hold other decoders. Each value is written
 * under a key "<charset>/<field path>":
 *
 *   file    := "FROEJCS1" u32(record count) record*
 *   record  := str(key) u8(kind) payload
 *   kind 1  := i64 (int, short, byte, char, boolean as 0/1)
 *   kind 2  := u16s (char[] or String)
 *   kind 3  := u32(rows) row*   row := u8(0 null | 1 shared unmappable | 2 data) [u16s]
 *   kind 4  := u32(n) u16s*     (String[])
 *   kind 5  := u32(n) u8*       (byte[])
 *   kind 6  := str              (reference: same payload as that key)
 *   kind 7  := str              (class name of a value not dumped)
 *   kind 8  := (null)
 *   kind 9  := u32(n) i32*      (int[] / short[])
 *   u16s    := u32(n) token*    token := u16 t; n = (t & 0x3fff) + 1;
 *              t>>14 == 0: n literal u16 follow; 1: one u16 v, values v, v+1, ...;
 *              2: one u16 v repeated n times
 *   str     := u16(len) UTF-8 bytes
 *
 * plus, per charset, "<charset>/#decoder" (kind 7, the decoder class),
 * "<charset>/#aliases" (kind 4) and "<charset>/#replacement" (kind 2).
 * All numbers are little-endian. A payload equal to an earlier one is
 * written as a reference (kind 6) to the earlier key.
 *
 * Where a decoder computes its lookups instead of holding them in fields
 * (SJIS_0213, MS932_0213, IBM29626C, GB18030), the lookup methods are
 * called for every argument the decode loop can pass and the results
 * written under "<charset>/#probe.<method>". Fields only encoders read are
 * left out.
 */
import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.*;
import java.util.*;

public class GenerateCharsetTables {
    static DataOutputStream out;
    static int records;
    static ByteArrayOutputStream body = new ByteArrayOutputStream();
    static Map<String, String> payloadKeys = new HashMap<>();
    static Object sharedUnmappable;

    public static void main(String[] args) throws Exception {
        Field shared = Class.forName("sun.nio.cs.DoubleByte").getDeclaredField("B2C_UNMAPPABLE");
        shared.setAccessible(true);
        sharedUnmappable = shared.get(null);
        out = new DataOutputStream(body);
        for (Charset cs : Charset.availableCharsets().values()) {
            String prefix = cs.name() + "/";
            CharsetDecoder decoder = cs.newDecoder();
            classRecord(prefix + "#decoder", decoder.getClass().getName());
            List<String> aliases = new ArrayList<>(cs.aliases());
            Collections.sort(aliases);
            key(prefix + "#aliases");
            out.writeByte(4);
            le32(aliases.size());
            for (String a : aliases) u16s(a.toCharArray());
            key(prefix + "#replacement");
            out.writeByte(2);
            u16s(decoder.replacement().toCharArray());
            walk(prefix, decoder, new IdentityHashMap<>());
        }
        try (FileOutputStream f = new FileOutputStream(args[0])) {
            f.write("FROEJCS1".getBytes("US-ASCII"));
            f.write(new byte[] {(byte) records, (byte) (records >> 8), (byte) (records >> 16), (byte) (records >> 24)});
            f.write(body.toByteArray());
        }
        System.out.println(records + " records");
    }

    static void walk(String prefix, Object decoder, IdentityHashMap<Object, Boolean> seen) throws Exception {
        if (seen.put(decoder, Boolean.TRUE) != null) return; // a cycle along this path
        try {
            walkFields(prefix, decoder, seen);
            probe(prefix, decoder);
        } finally {
            seen.remove(decoder);
        }
    }

    /**
     * Tables some decoders compute rather than hold: their lookup methods,
     * called for every argument the decoder loop can pass.
     */
    static void probe(String prefix, Object decoder) throws Exception {
        String name = decoder.getClass().getName();
        if (name.equals("sun.nio.cs.ext.SJIS_0213$Decoder") || name.equals("sun.nio.cs.ext.MS932_0213$Decoder")) {
            Method single = method(decoder, "decodeSingle", int.class);
            Method dbl = method(decoder, "decodeDouble", int.class, int.class);
            Method ex = method(decoder, "decodeDoubleEx", int.class, int.class);
            char[] singles = new char[256];
            for (int b = 0; b < 256; b++) singles[b] = (Character) single.invoke(decoder, b);
            char[] doubles = new char[65536];
            char[] pairs = new char[131072];
            for (int b1 = 0; b1 < 256; b1++) {
                for (int b2 = 0; b2 < 256; b2++) {
                    int i = (b1 << 8) | b2;
                    doubles[i] = (Character) dbl.invoke(decoder, b1, b2);
                    char[] cc = (char[]) ex.invoke(decoder, b1, b2);
                    if (cc != null) { pairs[2 * i] = cc[0]; pairs[2 * i + 1] = cc[1]; }
                }
            }
            value(prefix + "#probe.decodeSingle", singles, new IdentityHashMap<>());
            value(prefix + "#probe.decodeDouble", doubles, new IdentityHashMap<>());
            value(prefix + "#probe.decodeDoubleEx", pairs, new IdentityHashMap<>());
        } else if (name.equals("sun.nio.cs.ext.IBM29626C$Decoder")) {
            Method dbl = method(decoder, "decodeDouble", int.class, int.class);
            Method g3 = method(decoder, "decodeDoubleG3", int.class, int.class);
            char[] doubles = new char[65536];
            char[] thirds = new char[65536];
            for (int b1 = 0; b1 < 256; b1++) {
                for (int b2 = 0; b2 < 256; b2++) {
                    doubles[(b1 << 8) | b2] = (Character) dbl.invoke(decoder, b1, b2);
                    thirds[(b1 << 8) | b2] = (Character) g3.invoke(decoder, b1, b2);
                }
            }
            value(prefix + "#probe.decodeDouble", doubles, new IdentityHashMap<>());
            value(prefix + "#probe.decodeDoubleG3", thirds, new IdentityHashMap<>());
        } else if (name.equals("sun.nio.cs.GB18030$Decoder")) {
            Method dbl = method(decoder, "decodeDouble", int.class, int.class);
            Method get = method(decoder, "getChar", int.class);
            char[] doubles = new char[65536];
            for (int b1 = 0; b1 < 256; b1++)
                for (int b2 = 0; b2 < 256; b2++)
                    doubles[(b1 << 8) | b2] = (Character) dbl.invoke(decoder, b1, b2);
            char[] four = new char[0x99FC];
            for (int offset = 0; offset < four.length; offset++) four[offset] = (Character) get.invoke(decoder, offset);
            value(prefix + "#probe.decodeDouble", doubles, new IdentityHashMap<>());
            value(prefix + "#probe.getChar", four, new IdentityHashMap<>());
        }
    }

    static Method method(Object target, String name, Class<?>... parameters) throws NoSuchMethodException {
        for (Class<?> c = target.getClass(); c != null; c = c.getSuperclass()) {
            try {
                Method m = c.getDeclaredMethod(name, parameters);
                m.setAccessible(true);
                return m;
            } catch (NoSuchMethodException e) {
                // look further up
            }
        }
        throw new NoSuchMethodException(target.getClass().getName() + "." + name);
    }

    /**
     * Fields only encoders read, and GB18030's raw index strings, which its
     * "#probe" records replace: left out to keep the file small.
     */
    static boolean encoderSide(String field) {
        String f = field.toLowerCase(Locale.ROOT);
        return f.contains("encoder") || f.contains("c2b") || f.startsWith("inner")
            || f.equals("ibm943") || f.equals("index1") || f.equals("index2")
            || f.equals("decoderindex1") || f.equals("decoderindex2");
    }

    static void walkFields(String prefix, Object decoder, IdentityHashMap<Object, Boolean> seen) throws Exception {
        List<Class<?>> classes = new ArrayList<>();
        for (Class<?> c = decoder.getClass(); c != null && c != CharsetDecoder.class; c = c.getSuperclass()) {
            classes.add(c);
            for (Class<?> e = c.getEnclosingClass(); e != null; e = e.getEnclosingClass()) classes.add(e);
        }
        Set<String> done = new HashSet<>();
        for (Class<?> c : classes) {
            boolean enclosing = !c.isInstance(decoder);
            for (Field f : c.getDeclaredFields()) {
                boolean isStatic = Modifier.isStatic(f.getModifiers());
                if (enclosing && !isStatic) continue;
                String name = (enclosing ? c.getSimpleName() + "." : "") + f.getName();
                if (!done.add(name)) continue;
                if (encoderSide(f.getName())) continue;
                try {
                    f.setAccessible(true);
                } catch (RuntimeException e) {
                    classRecord(prefix + name, "<inaccessible>");
                    continue;
                }
                value(prefix + name, f.get(isStatic ? null : decoder), seen);
            }
        }
    }

    static void value(String key, Object v, IdentityHashMap<Object, Boolean> seen) throws Exception {
        if (v == null) { key(key); out.writeByte(8); return; }
        if (v instanceof Integer || v instanceof Short || v instanceof Byte || v instanceof Long) {
            key(key); out.writeByte(1); le64(((Number) v).longValue()); return;
        }
        if (v instanceof Character) { key(key); out.writeByte(1); le64((Character) v); return; }
        if (v instanceof Boolean) { key(key); out.writeByte(1); le64(((Boolean) v) ? 1 : 0); return; }
        if (v instanceof char[]) { payload(key, 2, (char[]) v, () -> u16s((char[]) v)); return; }
        if (v instanceof String) { payload(key, 2, ((String) v).toCharArray(), () -> u16s(((String) v).toCharArray())); return; }
        if (v instanceof byte[]) {
            byte[] b = (byte[]) v;
            payload(key, 5, b, () -> { le32(b.length); out.write(b); });
            return;
        }
        if (v instanceof int[] || v instanceof short[]) {
            int[] ints;
            if (v instanceof int[]) ints = (int[]) v;
            else { short[] s = (short[]) v; ints = new int[s.length]; for (int i = 0; i < s.length; i++) ints[i] = s[i]; }
            int[] fin = ints;
            payload(key, 9, ints, () -> { le32(fin.length); for (int i : fin) le32(i); });
            return;
        }
        if (v instanceof char[][]) {
            char[][] rows = (char[][]) v;
            payload(key, 3, rows, () -> {
                le32(rows.length);
                for (char[] row : rows) {
                    if (row == null) out.writeByte(0);
                    else if (row == sharedUnmappable) out.writeByte(1);
                    else { out.writeByte(2); u16s(row); }
                }
            });
            return;
        }
        if (v instanceof String[]) {
            String[] s = (String[]) v;
            payload(key, 4, s, () -> { le32(s.length); for (String x : s) u16s(x == null ? new char[0] : x.toCharArray()); });
            return;
        }
        if (v instanceof CharsetDecoder) {
            classRecord(key, v.getClass().getName());
            walk(key + ".", v, seen);
            return;
        }
        if (v instanceof Object[] && CharsetDecoder.class.isAssignableFrom(v.getClass().getComponentType())) {
            Object[] a = (Object[]) v;
            classRecord(key, v.getClass().getName() + "[" + a.length + "]");
            for (int i = 0; i < a.length; i++) value(key + "[" + i + "]", a[i], seen);
            return;
        }
        classRecord(key, v.getClass().getName());
    }

    interface Body { void write() throws IOException; }

    static void payload(String key, int kind, Object content, Body body) throws IOException {
        String fingerprint = kind + ":" + deepHash(content);
        String earlier = payloadKeys.get(fingerprint);
        key(key);
        if (earlier != null) {
            out.writeByte(6);
            str(earlier);
            return;
        }
        payloadKeys.put(fingerprint, key);
        out.writeByte(kind);
        body.write();
    }

    /** A content fingerprint: SHA-256 of the value's serialized form. */
    static String deepHash(Object content) throws IOException {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        DataOutputStream d = new DataOutputStream(b);
        if (content instanceof char[]) { for (char c : (char[]) content) d.writeChar(c); }
        else if (content instanceof byte[]) d.write((byte[]) content);
        else if (content instanceof int[]) { for (int i : (int[]) content) d.writeInt(i); }
        else if (content instanceof char[][]) {
            for (char[] row : (char[][]) content) {
                if (row == null) d.writeInt(-1);
                else if (row == sharedUnmappable) d.writeInt(-2);
                else { d.writeInt(row.length); for (char c : row) d.writeChar(c); }
            }
        } else if (content instanceof String[]) {
            for (String s : (String[]) content) { d.writeInt(s == null ? -1 : s.length()); if (s != null) d.writeChars(s); }
        }
        try {
            byte[] h = java.security.MessageDigest.getInstance("SHA-256").digest(b.toByteArray());
            return HexFormat.of().formatHex(h) + ":" + b.size();
        } catch (java.security.NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
    }

    static void classRecord(String key, String name) throws IOException {
        key(key);
        out.writeByte(7);
        str(name);
    }

    static void key(String key) throws IOException {
        records++;
        str(key);
    }

    static void str(String s) throws IOException {
        byte[] b = s.getBytes("UTF-8");
        out.writeByte(b.length & 0xff);
        out.writeByte(b.length >> 8);
        out.write(b);
    }

    static void le16(int v) throws IOException { out.writeByte(v & 0xff); out.writeByte((v >> 8) & 0xff); }
    static void le32(int v) throws IOException { le16(v & 0xffff); le16(v >>> 16); }
    static void le64(long v) throws IOException { le32((int) v); le32((int) (v >>> 32)); }

    /** Run-length coded u16 values. */
    static void u16s(char[] v) throws IOException {
        le32(v.length);
        int i = 0;
        while (i < v.length) {
            int rep = 1;
            while (i + rep < v.length && rep < 0x4000 && v[i + rep] == v[i]) rep++;
            int inc = 1;
            while (i + inc < v.length && inc < 0x4000 && v[i + inc] == (char) (v[i] + inc)) inc++;
            if (rep >= 3 && rep >= inc) { le16(0x8000 | (rep - 1)); le16(v[i]); i += rep; continue; }
            if (inc >= 3) { le16(0x4000 | (inc - 1)); le16(v[i]); i += inc; continue; }
            int start = i;
            int n = 0;
            while (i < v.length && n < 0x4000) {
                int r = 1;
                while (i + r < v.length && r < 3 && v[i + r] == v[i]) r++;
                int c = 1;
                while (i + c < v.length && c < 3 && v[i + c] == (char) (v[i] + c)) c++;
                if (r >= 3 || c >= 3) break;
                i++;
                n++;
            }
            le16(n - 1);
            for (int k = start; k < start + n; k++) le16(v[k]);
        }
    }
}
