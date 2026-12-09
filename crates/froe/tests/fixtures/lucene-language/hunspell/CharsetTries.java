// Dumps how the image JVM's charset decoders turn bytes into chars, as
// one byte trie per decoder state, for froe's Hunspell port (README.md).
//
// Usage: java --add-opens java.base/sun.nio.cs=ALL-UNNAMED \
//             --add-opens jdk.charsets/sun.nio.cs.ext=ALL-UNNAMED \
//             CharsetTries <charset>[!]... > tries.txt
//
// A name ending in "!" is dumped as one state whatever its fields hold:
// x-EUC-TW, x-MS932_0213 and x-SJIS_0213 keep scratch fields that change
// with every character but carry nothing from one sequence to the next
// (each decodes as a single-state trie on every vector).
//
// A decoder's state is the values of its own instance fields (those its
// classes declare below CharsetDecoder; references by identity). From the
// state a fresh `newDecoder()` starts in, each state is explored one byte
// at a time: after replaying bytes that lead to the state,
// `decode(prefix + b, out, endOfInput = false)` either reports an error,
// consumes everything — emitting characters, or none, as an escape or
// shift does — and lands in some state (a leaf), or consumes nothing and
// emits nothing (a lead, explored further). A decoder that consumes only
// part of a sequence is reported as `irregular`, not dumped.
//
// Output, per charset:
//   charset <name>
//   state <id> <root node>            (state 0 is the initial one)
//   node <id> \t <256 entries, comma-separated>
//       entry: "-" error | ">"<child node> | chars as hex joined by "+"
//              (staying in the state) | "="<state>":"[chars] (moving)
//   gb4 \t <run>,...   GB18030 only: its four-byte region
//       [81-FE][30-39][81-FE][30-39], indexed linearly, as runs
//       start:length:first code point (consecutive code points)
//   end
// or
//   irregular <name> <first offending bytes>

import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.*;
import java.util.*;

public class CharsetTries {
    static List<String[]> nodes;
    static Map<String, Integer> states;
    static List<byte[]> paths;
    static String irregular;
    static boolean single;

    public static void main(String[] args) throws Exception {
        for (String name : args) {
            single = name.endsWith("!");
            Charset cs = Charset.forName(single ? name.substring(0, name.length() - 1) : name);
            nodes = new ArrayList<>();
            states = new LinkedHashMap<>();
            paths = new ArrayList<>();
            irregular = null;
            boolean gb = cs.name().equals("GB18030");
            states.put(signature(cs.newDecoder()), 0);
            paths.add(new byte[0]);
            List<Integer> roots = new ArrayList<>();
            for (int state = 0; state < paths.size() && irregular == null; state++) {
                if (paths.size() > 4096) { irregular = "too many states"; break; }
                roots.add(explore(cs, state, new byte[0], gb));
            }
            if (irregular != null) {
                System.out.println("irregular " + cs.name() + " " + irregular);
                continue;
            }
            System.out.println("charset " + cs.name());
            for (int state = 0; state < roots.size(); state++) {
                System.out.println("state " + state + " " + roots.get(state));
            }
            for (int i = 0; i < nodes.size(); i++) {
                System.out.println("node " + i + "\t" + String.join(",", nodes.get(i)));
            }
            if (gb) System.out.println("gb4\t" + fourByteRuns(cs));
            System.out.println("end");
        }
    }

    static String signature(CharsetDecoder d) throws Exception {
        if (single) return "";
        StringBuilder s = new StringBuilder();
        for (Class<?> c = d.getClass(); c != CharsetDecoder.class; c = c.getSuperclass()) {
            for (Field f : c.getDeclaredFields()) {
                if (Modifier.isStatic(f.getModifiers())) continue;
                f.setAccessible(true);
                Object value = f.get(d);
                s.append(f.getName()).append('=');
                if (f.getType().isPrimitive()) s.append(value);
                else s.append('@').append(System.identityHashCode(value));
                s.append(';');
            }
        }
        return s.toString();
    }

    /** A decoder in the state, or null if replaying its path misbehaves. */
    static CharsetDecoder at(Charset cs, int state) {
        CharsetDecoder d = cs.newDecoder();
        byte[] path = paths.get(state);
        ByteBuffer in = ByteBuffer.wrap(path);
        CoderResult cr = d.decode(in, CharBuffer.allocate(path.length * 4 + 16), false);
        if (cr.isError() || in.hasRemaining()) throw new IllegalStateException("replay");
        return d;
    }

    static int explore(Charset cs, int state, byte[] prefix, boolean gb) throws Exception {
        int id = nodes.size();
        String[] entries = new String[256];
        nodes.add(entries);
        byte[] seq = Arrays.copyOf(prefix, prefix.length + 1);
        for (int b = 0; b < 256; b++) {
            seq[prefix.length] = (byte) b;
            if (gb && prefix.length == 1 && b >= 0x30 && b <= 0x39) {
                entries[b] = "f";
                continue;
            }
            CharsetDecoder d = at(cs, state);
            ByteBuffer in = ByteBuffer.wrap(seq);
            CharBuffer out = CharBuffer.allocate(64);
            CoderResult cr = d.decode(in, out, false);
            if (cr.isError()) { entries[b] = "-"; continue; }
            if (!cr.isUnderflow()) { irregular = "overflow:" + hex(seq); entries[b] = "-"; continue; }
            if (in.position() == 0 && out.position() == 0) {
                if (prefix.length >= 4) { irregular = "deep:" + hex(seq); entries[b] = "-"; continue; }
                entries[b] = ">" + explore(cs, state, seq, gb);
                continue;
            }
            if (in.position() != seq.length) {
                if (irregular == null) irregular = "consumed" + in.position() + "out" + out.position() + ":" + hex(seq);
                entries[b] = "-";
                continue;
            }
            out.flip();
            StringBuilder s = new StringBuilder();
            while (out.hasRemaining()) {
                if (s.length() > 0) s.append('+');
                s.append(String.format("%04x", (int) out.get()));
            }
            String key = signature(d);
            Integer next = states.get(key);
            if (next == null) {
                next = paths.size();
                states.put(key, next);
                byte[] path = paths.get(state);
                byte[] longer = Arrays.copyOf(path, path.length + seq.length);
                System.arraycopy(seq, 0, longer, path.length, seq.length);
                paths.add(longer);
            }
            if (next == state && s.length() > 0) entries[b] = s.toString();
            else entries[b] = "=" + next + ":" + s;
        }
        return id;
    }

    static String fourByteRuns(Charset cs) {
        StringBuilder runs = new StringBuilder();
        long runStart = -1, runLength = 0;
        int runFirst = 0;
        byte[] seq = new byte[4];
        long index = 0;
        for (int b1 = 0x81; b1 <= 0xfe; b1++)
        for (int b2 = 0x30; b2 <= 0x39; b2++)
        for (int b3 = 0x81; b3 <= 0xfe; b3++)
        for (int b4 = 0x30; b4 <= 0x39; b4++, index++) {
            seq[0] = (byte) b1; seq[1] = (byte) b2; seq[2] = (byte) b3; seq[3] = (byte) b4;
            CharsetDecoder d = cs.newDecoder();
            ByteBuffer in = ByteBuffer.wrap(seq);
            CharBuffer out = CharBuffer.allocate(8);
            CoderResult cr = d.decode(in, out, false);
            int cp = -1;
            if (!cr.isError() && cr.isUnderflow() && in.position() == 4) {
                out.flip();
                String s = out.toString();
                if (s.codePointCount(0, s.length()) == 1) cp = s.codePointAt(0);
                else throw new IllegalStateException("gb4 " + index + " " + s.length());
            }
            if (cp >= 0 && runStart >= 0 && cp == runFirst + runLength && index == runStart + runLength) {
                runLength++;
                continue;
            }
            if (runStart >= 0) runs.append(runStart).append(':').append(runLength).append(':').append(Integer.toHexString(runFirst)).append(',');
            runStart = -1;
            if (cp >= 0) { runStart = index; runLength = 1; runFirst = cp; }
        }
        if (runStart >= 0) runs.append(runStart).append(':').append(runLength).append(':').append(Integer.toHexString(runFirst)).append(',');
        return runs.toString();
    }

    static String hex(byte[] b) { StringBuilder s = new StringBuilder(); for (byte x : b) s.append(String.format("%02x", x & 0xff)); return s.toString(); }
}
