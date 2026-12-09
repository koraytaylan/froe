import java.io.*;

/**
 * Writes the JVM's own java.lang.Character data that the ported analysis
 * components consult, as a little-endian binary table:
 *
 *   u32 count, then count x (u32 first code point, u8 Character.getType, u8 flags)
 *       -- runs over the whole code space, each starting where the previous ends;
 *          flags: 1 isWhitespace, 2 isLowerCase, 4 isUpperCase, 8 isSpaceChar
 *   u32 count, then count x (u32 code point, u32 Character.toUpperCase(cp)) where they differ
 *   u32 count, then count x (u32 code point, u32 Character.toLowerCase(cp)) where they differ
 *   u32 count, then count x (u32 code point, i32 Character.digit(cp, 10)) where it is not -1
 *
 * Usage: java CharacterTable out.bin
 */
public class CharacterTable {
    static void u32(DataOutputStream out, int v) throws IOException {
        out.write(v & 0xff); out.write((v >>> 8) & 0xff); out.write((v >>> 16) & 0xff); out.write((v >>> 24) & 0xff);
    }

    public static void main(String[] args) throws Exception {
        ByteArrayOutputStream runs = new ByteArrayOutputStream();
        DataOutputStream r = new DataOutputStream(runs);
        int count = 0;
        int last = -1;
        for (int cp = 0; cp <= Character.MAX_CODE_POINT; cp++) {
            int flags = (Character.isWhitespace(cp) ? 1 : 0) | (Character.isLowerCase(cp) ? 2 : 0)
                | (Character.isUpperCase(cp) ? 4 : 0) | (Character.isSpaceChar(cp) ? 8 : 0);
            int value = (Character.getType(cp) << 8) | flags;
            if (value != last) {
                u32(r, cp); r.write(Character.getType(cp)); r.write(flags);
                count++;
                last = value;
            }
        }
        DataOutputStream out = new DataOutputStream(new FileOutputStream(args[0]));
        u32(out, count);
        out.write(runs.toByteArray());
        for (int pass = 0; pass < 3; pass++) {
            ByteArrayOutputStream pairs = new ByteArrayOutputStream();
            DataOutputStream p = new DataOutputStream(pairs);
            int n = 0;
            for (int cp = 0; cp <= Character.MAX_CODE_POINT; cp++) {
                int mapped = pass == 0 ? Character.toUpperCase(cp) : pass == 1 ? Character.toLowerCase(cp) : Character.digit(cp, 10);
                boolean keep = pass == 2 ? mapped != -1 : mapped != cp;
                if (keep) { u32(p, cp); u32(p, mapped); n++; }
            }
            u32(out, n);
            out.write(pairs.toByteArray());
        }
        out.close();
        // Plane changes under case mapping, which CharArraySet's in-place lower-casing would expose.
        for (int cp = 0; cp <= Character.MAX_CODE_POINT; cp++) {
            if (Character.charCount(Character.toLowerCase(cp)) != Character.charCount(cp)) System.out.println("lower plane change " + Integer.toHexString(cp));
            if (Character.charCount(Character.toUpperCase(cp)) != Character.charCount(cp)) System.out.println("upper plane change " + Integer.toHexString(cp));
        }
        System.out.println("runs " + count + " java " + System.getProperty("java.version"));
    }
}
