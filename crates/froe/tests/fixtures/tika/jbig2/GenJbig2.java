import java.nio.file.*;
import java.util.*;

/**
 * Writes the ImageParser (image/x-jbig2) corpus: JBIG2 file headers and
 * random bytes from a fixed seed. The image's JDK has no ImageIO reader for
 * the type, so the content never matters; the vectors confirm it.
 *
 * usage: java GenJbig2 <out dir>
 */
public class GenJbig2 {
    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        Random rnd = new Random(20261213L);
        byte[] magic = {(byte) 0x97, 'J', 'B', '2', 0x0D, 0x0A, 0x1A, 0x0A};
        for (int i = 0; i < 40; i++) {
            byte[] b = new byte[1 + rnd.nextInt(i < 20 ? 64 : 4096)];
            rnd.nextBytes(b);
            if (i % 2 == 0) System.arraycopy(magic, 0, b, 0, Math.min(magic.length, b.length));
            String name = String.format("%04d", i);
            Files.write(out.resolve(name + ".bin"), b);
            Files.write(out.resolve(name + ".type"), "image/x-jbig2".getBytes("US-ASCII"));
        }
    }
}
