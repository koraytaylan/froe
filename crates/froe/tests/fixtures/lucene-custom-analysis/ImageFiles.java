import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * Lists the image's file system as the sling user sees it (run as uid 999), with the content the
 * hyphenation grammar reader can read of each readable regular file.
 *
 * usage: ImageFiles <out dir>
 *
 * Writes <out>/filesystem.txt, one entry per line in path order:
 *   <shared> <suffix> <type> <mode octal> <uid> <gid> <size or -> target> [<carried>]
 * where <shared> is how many characters the path shares with the previous line's, <suffix> the rest
 * (spaces as \s, backslashes doubled, other non-printables as \\uXXXX); types d, f, l and c (other).
 * <carried>, for a regular file sling can read, is how many of its first bytes <out>/files.bin holds;
 * the files' carried bytes follow each other in path order.
 *
 * What is carried: a scan that reads a file as UTF-8 (the reader an entity without a byte order mark
 * gets) stops at the first malformed sequence or character XML does not allow; the bytes up to there
 * and 64 more are carried, and up to four bytes past UTF8Reader's first eager failure (a four-byte
 * sequence beyond U+10FFFF) when that lies within the reads that could be under way there. A file
 * with markup ('<' or '&') up to that stop is carried whole: a grammar's own declarations can steer
 * how far the parse of such a file reads. A file whose first bytes select another reader (UTF-16,
 * UCS-4, EBCDIC) is carried whole up to 64 KiB. No file is carried past 1 MiB. The walk stays on the root file system: /proc, /sys, /dev and other
 * mounts are listed, their content not.
 */
public class ImageFiles {
    static final int MARGIN = 64;
    static final int OTHER_READER_LIMIT = 65536;
    static final int LIMIT = 1 << 20;
    static ByteArrayOutputStream blob = new ByteArrayOutputStream();

    public static void main(String[] args) throws Exception {
        File out = new File(args[0]);
        Object rootDevice = Files.getAttribute(Paths.get("/"), "unix:dev", LinkOption.NOFOLLOW_LINKS);
        List<Path> paths = new ArrayList<>();
        walk(Paths.get("/"), rootDevice, paths);
        Collections.sort(paths, Comparator.comparing(Path::toString));
        StringBuilder index = new StringBuilder();
        String previous = "";
        for (Path path : paths) {
            String name = path.toString();
            int shared = 0;
            while (shared < name.length() && shared < previous.length() && name.charAt(shared) == previous.charAt(shared)) shared++;
            index.append(shared).append(' ').append(escape(name.substring(shared))).append(' ').append(describe(path)).append('\n');
            previous = name;
        }
        try (OutputStream stream = new FileOutputStream(new File(out, "filesystem.txt"))) {
            stream.write(index.toString().getBytes(StandardCharsets.UTF_8));
        }
        try (OutputStream stream = new FileOutputStream(new File(out, "files.bin"))) {
            blob.writeTo(stream);
        }
    }

    static void walk(Path path, Object rootDevice, List<Path> out) throws IOException {
        out.add(path);
        if (!Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) return;
        Object device = Files.getAttribute(path, "unix:dev", LinkOption.NOFOLLOW_LINKS);
        if (!device.equals(rootDevice)) return;
        String name = path.toString();
        if (name.equals("/proc") || name.equals("/sys") || name.equals("/dev")) return;
        String[] children = path.toFile().list();
        if (children == null) return;
        for (String child : children) walk(path.resolve(child), rootDevice, out);
    }

    static String describe(Path path) throws IOException {
        Map<String, Object> attributes = Files.readAttributes(path, "unix:mode,uid,gid,size", LinkOption.NOFOLLOW_LINKS);
        int mode = (Integer) attributes.get("mode");
        String type;
        if (Files.isSymbolicLink(path)) type = "l";
        else if (Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) type = "d";
        else if (Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)) type = "f";
        else type = "c";
        StringBuilder line = new StringBuilder(type).append(' ')
            .append(Integer.toOctalString(mode & 07777)).append(' ')
            .append(attributes.get("uid")).append(' ').append(attributes.get("gid"));
        if (type.equals("l")) {
            return line.append(" -> ").append(escape(Files.readSymbolicLink(path).toString())).toString();
        }
        long size = (Long) attributes.get("size");
        line.append(' ').append(size);
        if (type.equals("f") && Files.isReadable(path)) {
            byte[] head;
            try (InputStream stream = new FileInputStream(path.toFile())) {
                head = stream.readNBytes((int) Math.min(size, LIMIT + 4 * 8192 + 64));
            }
            int carried = Math.min(head.length, Math.min(LIMIT, carried(head)));
            blob.write(head, 0, carried);
            line.append(' ').append(carried);
        }
        return line.toString();
    }

    /** How many of the bytes to carry. */
    static int carried(byte[] bytes) {
        if (otherReader(bytes)) return Math.min(bytes.length, OTHER_READER_LIMIT);
        int stop = stop(bytes);
        for (int at = 0; at <= stop && at < bytes.length; at++) {
            if (bytes[at] == '<' || bytes[at] == '&') return bytes.length;
        }
        int carried = Math.min(bytes.length, stop + MARGIN);
        int eager = eagerUtf8(bytes);
        if (eager >= 0 && eager < stop + 4 * 8192 + 32) carried = Math.max(carried, Math.min(bytes.length, eager + 4));
        return carried;
    }

    /** Whether the first four bytes select a reader other than UTF-8, as XMLEntityManager's detection does. */
    static boolean otherReader(byte[] bytes) {
        if (bytes.length < 2) return false;
        int b0 = bytes[0] & 0xff, b1 = bytes[1] & 0xff;
        if ((b0 == 0xFE && b1 == 0xFF) || (b0 == 0xFF && b1 == 0xFE)) return true;
        if (bytes.length < 4) return false;
        int b2 = bytes[2] & 0xff, b3 = bytes[3] & 0xff;
        int[][] signatures = {{0, 0, 0, 0x3C}, {0x3C, 0, 0, 0}, {0, 0, 0x3C, 0}, {0, 0x3C, 0, 0}, {0, 0x3C, 0, 0x3F},
            {0x3C, 0, 0x3F, 0}, {0x4C, 0x6F, 0xA7, 0x94}};
        for (int[] signature : signatures) {
            if (b0 == signature[0] && b1 == signature[1] && b2 == signature[2] && b3 == signature[3]) return true;
        }
        return false;
    }

    /** The offset of the first malformed UTF-8 sequence or character XML 1.0 does not allow. */
    static int stop(byte[] bytes) {
        int at = 0;
        if (bytes.length >= 3 && (bytes[0] & 0xff) == 0xEF && (bytes[1] & 0xff) == 0xBB && (bytes[2] & 0xff) == 0xBF) at = 3;
        while (at < bytes.length) {
            int lead = bytes[at] & 0xff;
            if (lead < 0x80) {
                if (lead < 0x20 && lead != 0x09 && lead != 0x0A && lead != 0x0D) return at;
                at++;
                continue;
            }
            int count;
            int point;
            if ((lead & 0xE0) == 0xC0) { count = 2; point = lead & 0x1F; }
            else if ((lead & 0xF0) == 0xE0) { count = 3; point = lead & 0x0F; }
            else if ((lead & 0xF8) == 0xF0) { count = 4; point = lead & 0x07; }
            else return at;
            if (at + count > bytes.length) return at;
            for (int i = 1; i < count; i++) {
                int next = bytes[at + i] & 0xff;
                if ((next & 0xC0) != 0x80) return at;
                point = (point << 6) | (next & 0x3F);
            }
            int minimum = count == 2 ? 0x80 : count == 3 ? 0x800 : 0x10000;
            if (point < minimum || point > 0x10FFFF || (point >= 0xD800 && point <= 0xDFFF) || point == 0xFFFE || point == 0xFFFF) return at;
            at += count;
        }
        return bytes.length;
    }

    /** The offset of the first four-byte sequence UTF8Reader rejects eagerly (beyond U+10FFFF), or -1. */
    static int eagerUtf8(byte[] bytes) {
        for (int at = 0; at + 3 < bytes.length; at++) {
            int lead = bytes[at] & 0xff;
            if ((lead & 0xF8) != 0xF0) continue;
            int second = bytes[at + 1] & 0xff;
            if ((second & 0xC0) != 0x80 || ((bytes[at + 2] & 0xC0) != 0x80) || ((bytes[at + 3] & 0xC0) != 0x80)) continue;
            int planes = ((lead << 2) & 0x1C) | ((second >> 4) & 0x03);
            if (planes > 0x10) return at;
        }
        return -1;
    }

    static String escape(String text) {
        StringBuilder out = new StringBuilder();
        for (char c : text.toCharArray()) {
            if (c == '\\') out.append("\\\\");
            else if (c == ' ') out.append("\\s");
            else if (c < 0x20 || c >= 0x7F) out.append(String.format("\\u%04x", (int) c));
            else out.append(c);
        }
        return out.toString();
    }
}
