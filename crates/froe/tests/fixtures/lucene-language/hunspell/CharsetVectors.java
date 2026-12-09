// Seeded random decode vectors for froe's Hunspell charsets (README.md):
// byte strings — mostly text the charset encodes, then mutated (a random
// byte inserted, replaced or dropped, a byte-order mark added, the end
// cut) — decoded exactly as the Hunspell dictionary reads its files:
// `new InputStreamReader(stream, charset.newDecoder())` read to the end.
//
// Usage: java CharsetVectors <seed> <count per charset> <charset>... > vectors.tsv
//        a charset written <decoded>=<encoded> decodes text another
//        charset encoded (ISO-2022-CN, which cannot encode, from
//        x-ISO-2022-CN-CNS or x-ISO-2022-CN-GB)
// Output: charset \t bytes as hex \t UTF-16 units as hex ("-" for a
//         CharacterCodingException; empty for no text)

import java.io.*;
import java.nio.charset.*;
import java.util.*;

public class CharsetVectors {
    static final int[][] RANGES = {
        {0x20, 0x7e}, {0x00, 0x1f}, {0xa0, 0xff}, {0x100, 0x24f}, {0x370, 0x3ff}, {0x400, 0x4ff},
        {0x900, 0x97f}, {0x2000, 0x206f}, {0x3000, 0x30ff}, {0x3100, 0x33ff}, {0x4e00, 0x9fff},
        {0xac00, 0xd7a3}, {0xe000, 0xf8ff}, {0xff00, 0xffef}, {0x20000, 0x2a6df}, {0x10000, 0x10ffff},
        {0xfffe, 0xffff}, {0xd800, 0xdfff},
    };

    public static void main(String[] args) throws Exception {
        Random random = new Random(Long.parseLong(args[0]));
        int count = Integer.parseInt(args[1]);
        PrintStream out = new PrintStream(new FileOutputStream(FileDescriptor.out), false, "US-ASCII");
        for (int a = 2; a < args.length; a++) {
            String[] names = args[a].split("=");
            Charset cs = Charset.forName(names[0]);
            Charset encoding = Charset.forName(names[names.length - 1]);
            List<String> pool = pool(encoding, random);
            for (int n = 0; n < count; n++) {
                byte[] bytes = sample(encoding, pool, random);
                out.print(cs.name() + "\t" + hex(bytes) + "\t" + decode(cs, bytes) + "\n");
            }
        }
        out.flush();
    }

    static List<String> pool(Charset cs, Random random) {
        List<String> pool = new ArrayList<>();
        if (!cs.canEncode()) return pool;
        CharsetEncoder e = cs.newEncoder();
        for (int tries = 0; tries < 40000 && pool.size() < 3000; tries++) {
            int[] r = RANGES[random.nextInt(RANGES.length)];
            int cp = r[0] + random.nextInt(r[1] - r[0] + 1);
            String s = new String(Character.toChars(cp));
            if (e.canEncode(s)) pool.add(s);
        }
        return pool;
    }

    static byte[] sample(Charset cs, List<String> pool, Random random) {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        if (pool.isEmpty() || random.nextInt(10) == 0) {
            int length = random.nextInt(12);
            for (int i = 0; i < length; i++) b.write(random.nextInt(4) == 0 ? random.nextInt(256) : 0x20 + random.nextInt(0x60));
        } else {
            StringBuilder text = new StringBuilder();
            int length = random.nextInt(14);
            for (int i = 0; i < length; i++) text.append(pool.get(random.nextInt(pool.size())));
            try {
                b.write(text.toString().getBytes(cs));
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        }
        byte[] bytes = b.toByteArray();
        int mutation = random.nextInt(8);
        if (mutation == 0 && bytes.length > 0) {
            bytes[random.nextInt(bytes.length)] = (byte) random.nextInt(256);
        } else if (mutation == 1) {
            int at = random.nextInt(bytes.length + 1);
            byte[] grown = new byte[bytes.length + 1];
            System.arraycopy(bytes, 0, grown, 0, at);
            grown[at] = (byte) random.nextInt(256);
            System.arraycopy(bytes, at, grown, at + 1, bytes.length - at);
            bytes = grown;
        } else if (mutation == 2 && bytes.length > 0) {
            bytes = Arrays.copyOf(bytes, random.nextInt(bytes.length));
        } else if (mutation == 3) {
            byte[][] marks = {{(byte) 0xfe, (byte) 0xff}, {(byte) 0xff, (byte) 0xfe}, {0, 0, (byte) 0xfe, (byte) 0xff}, {(byte) 0xff, (byte) 0xfe, 0, 0}, {(byte) 0xef, (byte) 0xbb, (byte) 0xbf}, {0x1b}, {0x0e}, {0x0f}};
            byte[] mark = marks[random.nextInt(marks.length)];
            int at = random.nextInt(3) == 0 ? random.nextInt(bytes.length + 1) : 0;
            byte[] grown = new byte[bytes.length + mark.length];
            System.arraycopy(bytes, 0, grown, 0, at);
            System.arraycopy(mark, 0, grown, at, mark.length);
            System.arraycopy(bytes, at, grown, at + mark.length, bytes.length - at);
            bytes = grown;
        }
        return bytes;
    }

    static String decode(Charset cs, byte[] bytes) {
        try (Reader r = new InputStreamReader(new ByteArrayInputStream(bytes), cs.newDecoder())) {
            StringBuilder s = new StringBuilder();
            char[] buffer = new char[4096];
            int n;
            while ((n = r.read(buffer)) >= 0) {
                for (int i = 0; i < n; i++) s.append(String.format("%04x", (int) buffer[i]));
            }
            return s.toString();
        } catch (CharacterCodingException e) {
            return "-";
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    static String hex(byte[] b) { StringBuilder s = new StringBuilder(); for (byte x : b) s.append(String.format("%02x", x & 0xff)); return s.toString(); }
}
