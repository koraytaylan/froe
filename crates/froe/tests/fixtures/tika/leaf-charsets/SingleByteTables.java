import java.nio.*;
import java.nio.charset.*;
/** Prints `table <canonical name> <256 hex UTF-16 units>` for every JDK charset whose
 *  decoder maps each byte to exactly one char on its own (REPLACE), byte-by-byte equal
 *  to decoding all 256 bytes at once. */
public class SingleByteTables {
    public static void main(String[] a) throws Exception {
        for (Charset cs : Charset.availableCharsets().values()) {
            if (!cs.canEncode() && !cs.name().startsWith("x-")) {}
            CharsetDecoder d = cs.newDecoder();
            if (d.maxCharsPerByte() != 1.0f || d.averageCharsPerByte() != 1.0f) continue;
            byte[] all = new byte[256];
            for (int i = 0; i < 256; i++) all[i] = (byte) i;
            String whole = cs.decode(ByteBuffer.wrap(all)).toString();
            if (whole.length() != 256) continue;
            boolean ok = true;
            StringBuilder sb = new StringBuilder("table ").append(cs.name());
            for (int i = 0; i < 256; i++) {
                String one = cs.decode(ByteBuffer.wrap(new byte[]{(byte) i})).toString();
                if (one.length() != 1 || one.charAt(0) != whole.charAt(i)) { ok = false; break; }
                sb.append(' ').append(String.format("%04x", (int) one.charAt(0)));
            }
            if (ok) System.out.println(sb);
        }
    }
}
