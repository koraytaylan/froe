import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * Lists the resources of the image JDK's module image, as a jrt: URL reads them
 * (JavaRuntimeURLConnection: ImageReader.findLocation(module, name), then the resource's bytes),
 * with the content the hyphenation grammar reader can read of each.
 *
 * usage: JrtFiles <out dir>
 *
 * Writes <out>/listing.txt, one resource per line, sorted by "module/name":
 *   <shared> <suffix> <size> <carried> [!<offset>:<bits hex>]
 * where <shared> is how many characters "module/name" shares with the previous line's and <suffix>
 * the rest (spaces as \s, backslashes doubled, other non-printables as \\uXXXX), and
 * <out>/contents.bin, the carried bytes in line order. What is carried is what ImageFiles carries
 * of a file: up to the first malformed UTF-8 sequence or character XML does not allow and 64 bytes
 * more, past UTF8Reader's first eager failure (marked !offset:bits) when the reads under way could
 * reach it, a resource whose first bytes select another reader whole up to 64 KiB, and nothing past
 * 1 MiB.
 */
public class JrtFiles {
    public static void main(String[] args) throws Exception {
        File out = new File(args[0]);
        FileSystem jrt = FileSystems.getFileSystem(URI.create("jrt:/"));
        List<String> names = new ArrayList<>();
        try (var stream = Files.walk(jrt.getPath("/modules"))) {
            stream.filter(Files::isRegularFile)
                .forEach(path -> names.add(path.toString().substring("/modules/".length())));
        }
        Collections.sort(names);
        StringBuilder index = new StringBuilder();
        ByteArrayOutputStream blob = new ByteArrayOutputStream();
        String previous = "";
        for (String name : names) {
            byte[] bytes = Files.readAllBytes(jrt.getPath("/modules/" + name));
            int carried = Math.min(bytes.length, Math.min(ImageFiles.LIMIT, ImageFiles.carried(bytes)));
            blob.write(bytes, 0, carried);
            int shared = 0;
            while (shared < name.length() && shared < previous.length() && name.charAt(shared) == previous.charAt(shared)) shared++;
            index.append(shared).append(' ').append(ImageFiles.escape(name.substring(shared)))
                .append(' ').append(bytes.length).append(' ').append(carried);
            int eager = ImageFiles.eagerUtf8(bytes);
            if (eager >= carried && eager + 3 < bytes.length) {
                int planes = ((bytes[eager] << 2) & 0x1C) | ((bytes[eager + 1] >> 4) & 0x03);
                index.append(" !").append(eager).append(':').append(Integer.toHexString(planes));
            }
            index.append('\n');
            previous = name;
        }
        try (OutputStream stream = new FileOutputStream(new File(out, "listing.txt"))) {
            stream.write(index.toString().getBytes(StandardCharsets.UTF_8));
        }
        try (OutputStream stream = new FileOutputStream(new File(out, "contents.bin"))) {
            blob.writeTo(stream);
        }
    }
}
