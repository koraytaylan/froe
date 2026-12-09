import java.util.*;

/** Seeded mutations shared by the media corpus generators. */
public class Mutate {
    /** A truncated, overwritten, bit-flipped, spliced or cut copy of {@code src}. */
    public static byte[] mutate(byte[] src, Random r) {
        byte[] b = src.clone();
        if (b.length == 0) return b;
        switch (r.nextInt(5)) {
            case 0: // truncate
                return Arrays.copyOf(b, 1 + r.nextInt(b.length));
            case 1: { // overwrite bytes
                int n = 1 + r.nextInt(4);
                for (int i = 0; i < n; i++) b[r.nextInt(b.length)] = (byte) r.nextInt(256);
                return b;
            }
            case 2: { // flip bits
                int n = 1 + r.nextInt(3);
                for (int i = 0; i < n; i++) b[r.nextInt(b.length)] ^= (byte) (1 << r.nextInt(8));
                return b;
            }
            case 3: { // insert random bytes
                int at = r.nextInt(b.length + 1);
                byte[] ins = new byte[1 + r.nextInt(8)];
                r.nextBytes(ins);
                byte[] o = new byte[b.length + ins.length];
                System.arraycopy(b, 0, o, 0, at);
                System.arraycopy(ins, 0, o, at, ins.length);
                System.arraycopy(b, at, o, at + ins.length, b.length - at);
                return o;
            }
            default: { // cut a range
                int at = r.nextInt(b.length);
                int len = 1 + r.nextInt(Math.min(16, b.length - at));
                byte[] o = new byte[b.length - len];
                System.arraycopy(b, 0, o, 0, at);
                System.arraycopy(b, at + len, o, at, b.length - at - len);
                return o.length == 0 ? b : o;
            }
        }
    }
}
