/*
 * Generates the zlib/Deflater/Inflater/Lucene HIGH_COMPRESSION test vectors
 * from the pinned image's own JDK and Lucene classes. See README.md here for
 * the exact command. Every input is derived from a seed with SplitMix64, so
 * the vectors store only the recipe and a digest of the output; the Rust test
 * (crates/froe/src/zlib/vector_tests.rs) rebuilds the same inputs.
 *
 * Output: deflate-vectors.tsv, inflate-vectors.tsv, environment.txt in the
 * directory given as the first argument.
 */
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.zip.DataFormatException;
import java.util.zip.Deflater;
import java.util.zip.Inflater;

public class ZlibVectors {

    // ---------------------------------------------------------------- inputs

    static final class SplitMix {
        long state;
        SplitMix(long seed) { state = seed; }
        long next() {
            state += 0x9E3779B97F4A7C15L;
            long z = state;
            z = (z ^ (z >>> 30)) * 0xBF58476D1CE4E5B9L;
            z = (z ^ (z >>> 27)) * 0x94D049BB133111EBL;
            return z ^ (z >>> 31);
        }
        int below(int bound) { return (int) Long.remainderUnsigned(next(), bound); }
        byte nextByte() { return (byte) next(); }
    }

    static final String[] WORDS = {
        "the", "of", "and", "to", "in", "a", "is", "that", "for", "it", "as", "was",
        "with", "be", "by", "on", "not", "he", "this", "are", "or", "his", "from",
        "at", "which", "but", "have", "an", "had", "they", "you", "were", "their",
        "one", "all", "we", "can", "her", "has", "there", "been", "if", "more",
        "jcr:content", "sling:resourceType", "oak:index", "lucene", "repository",
        "segment", "compaction", "Überprüfung", "naïve", "日本語", "content/dam",
    };

    static final String[] KINDS = {
        "zeros", "random", "text", "repeat", "runs", "lowentropy", "sparse", "mixed",
    };

    static void appendText(ByteArrayOutputStream out, SplitMix random, int target) {
        while (out.size() < target) {
            byte[] word = WORDS[random.below(WORDS.length)].getBytes(StandardCharsets.UTF_8);
            out.write(word, 0, word.length);
            int separator = random.below(16);
            if (separator == 0) {
                out.write('.');
                out.write('\n');
            } else if (separator == 1) {
                out.write(',');
                out.write(' ');
            } else {
                out.write(' ');
            }
        }
    }

    static byte[] input(String kind, int size, long seed) {
        SplitMix random = new SplitMix(seed);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        switch (kind) {
            case "zeros":
                out.write(new byte[size], 0, size);
                break;
            case "random":
                for (int i = 0; i < size; i++) out.write(random.nextByte());
                break;
            case "text":
                appendText(out, random, size);
                break;
            case "repeat": {
                int length = 1 + random.below(300);
                byte[] pattern = new byte[length];
                for (int i = 0; i < length; i++) pattern[i] = random.nextByte();
                for (int i = 0; i < size; i++) {
                    byte b = pattern[i % length];
                    if (random.below(64) == 0) b = random.nextByte();
                    out.write(b);
                }
                break;
            }
            case "runs":
                while (out.size() < size) {
                    byte b = random.nextByte();
                    int run = 1 + random.below(600);
                    for (int i = 0; i < run; i++) out.write(b);
                }
                break;
            case "lowentropy":
                for (int i = 0; i < size; i++) out.write('a' + random.below(4));
                break;
            case "sparse":
                for (int i = 0; i < size; i++) out.write(random.below(32) == 0 ? random.nextByte() : 0);
                break;
            case "toofar": {
                // 0xff, "\1\2\3", size - 9 filler bytes from 0x80..0xff (no
                // match for the marker), "\1\2\3", "\4\5": the only match for the
                // second marker is exactly three bytes long at distance size - 6.
                // (zlib never matches the string at window index 0, hence 0xff.)
                out.write(0xff); out.write(1); out.write(2); out.write(3);
                for (int i = 0; i < size - 9; i++) out.write(random.nextByte() | 0x80);
                out.write(1); out.write(2); out.write(3); out.write(4); out.write(5);
                break;
            }
            case "mixed":
                while (out.size() < size) {
                    int segment = random.below(3);
                    int length = 1 + random.below(2000);
                    int target = out.size() + length;
                    if (segment == 0) {
                        for (int i = 0; i < length; i++) out.write(random.nextByte());
                    } else if (segment == 1) {
                        appendText(out, random, target);
                    } else {
                        byte b = random.nextByte();
                        for (int i = 0; i < length; i++) out.write(b);
                    }
                }
                break;
            default:
                throw new IllegalArgumentException(kind);
        }
        byte[] all = out.toByteArray();
        byte[] exact = new byte[size];
        System.arraycopy(all, 0, exact, 0, size);
        return exact;
    }

    // --------------------------------------------------------------- drivers

    static final long GUARD = 5_000_000L;

    /** Deflate the whole input at once with an output buffer of n bytes. */
    static void oneShot(Deflater deflater, byte[] input, int n, ByteArrayOutputStream out) {
        byte[] buffer = new byte[n];
        deflater.setInput(input);
        deflater.finish();
        for (long i = 0; !deflater.finished(); i++) {
            if (i > GUARD) throw new IllegalStateException("no progress");
            int count = deflater.deflate(buffer, 0, n);
            out.write(buffer, 0, count);
        }
    }

    /** Feed a range in one setInput, deflating with flush until consumed. */
    static void feed(Deflater deflater, byte[] input, int from, int to, int n, int flush,
                     ByteArrayOutputStream out) {
        byte[] buffer = new byte[n];
        deflater.setInput(input, from, to - from);
        int count;
        long i = 0;
        do {
            if (i++ > GUARD) throw new IllegalStateException("no progress");
            count = deflater.deflate(buffer, 0, n, flush);
            out.write(buffer, 0, count);
        } while (!deflater.needsInput() || count == n);
    }

    static void finish(Deflater deflater, int n, ByteArrayOutputStream out) {
        byte[] buffer = new byte[n];
        deflater.finish();
        for (long i = 0; !deflater.finished(); i++) {
            if (i > GUARD) throw new IllegalStateException("no progress");
            int count = deflater.deflate(buffer, 0, n);
            out.write(buffer, 0, count);
        }
    }

    static Deflater open(int level, int strategy, boolean raw) {
        Deflater deflater = new Deflater(level, raw);
        deflater.setStrategy(strategy);
        return deflater;
    }

    /**
     * Driver specs:
     *   O:n                 one setInput, finish, output buffer n
     *   C:chunk:n:flush     setInput per chunk, deflate(flush) until consumed, then finish
     *   P:split:n:level:strategy  first part, then setLevel/setStrategy, second part, finish
     *   R:n                 first half one-shot, reset(), second half one-shot (reuse)
     */
    static byte[] drive(String driver, int level, int strategy, boolean raw, byte[] input) {
        String[] parts = driver.split(":");
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        Deflater deflater = open(level, strategy, raw);
        try {
            switch (parts[0]) {
                case "O":
                    oneShot(deflater, input, Integer.parseInt(parts[1]), out);
                    break;
                case "C": {
                    int chunk = Integer.parseInt(parts[1]);
                    int n = Integer.parseInt(parts[2]);
                    int flush = Integer.parseInt(parts[3]);
                    for (int from = 0; from < input.length; from += chunk) {
                        feed(deflater, input, from, Math.min(input.length, from + chunk), n, flush, out);
                    }
                    finish(deflater, n, out);
                    break;
                }
                case "P": {
                    int split = Math.min(input.length, Integer.parseInt(parts[1]));
                    int n = Integer.parseInt(parts[2]);
                    feed(deflater, input, 0, split, n, Deflater.NO_FLUSH, out);
                    deflater.setLevel(Integer.parseInt(parts[3]));
                    deflater.setStrategy(Integer.parseInt(parts[4]));
                    feed(deflater, input, split, input.length, n, Deflater.NO_FLUSH, out);
                    finish(deflater, n, out);
                    break;
                }
                case "R": {
                    int n = Integer.parseInt(parts[1]);
                    int half = input.length / 2;
                    byte[] first = new byte[half];
                    byte[] second = new byte[input.length - half];
                    System.arraycopy(input, 0, first, 0, half);
                    System.arraycopy(input, half, second, 0, second.length);
                    oneShot(deflater, first, n, out);
                    deflater.reset();
                    oneShot(deflater, second, n, out);
                    break;
                }
                default:
                    throw new IllegalArgumentException(driver);
            }
        } finally {
            deflater.end();
        }
        return out.toByteArray();
    }

    // ---------------------------------------------------------------- lucene

    static final class Sink extends org.apache.lucene.store.DataOutput {
        final ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        @Override public void writeByte(byte b) { bytes.write(b); }
        @Override public void writeBytes(byte[] b, int offset, int length) { bytes.write(b, offset, length); }
    }

    /** L:k — one HIGH_COMPRESSION compressor over k consecutive pieces. */
    static byte[] lucene(int pieces, byte[] input) throws IOException {
        org.apache.lucene.codecs.compressing.Compressor compressor =
            org.apache.lucene.codecs.compressing.CompressionMode.HIGH_COMPRESSION.newCompressor();
        Sink sink = new Sink();
        for (int i = 0; i < pieces; i++) {
            int from = (int) ((long) input.length * i / pieces);
            int to = (int) ((long) input.length * (i + 1) / pieces);
            compressor.compress(input, from, to - from, sink);
        }
        return sink.bytes.toByteArray();
    }

    // --------------------------------------------------------------- digests

    static String digest(byte[] bytes) throws Exception {
        byte[] hash = MessageDigest.getInstance("SHA-256").digest(bytes);
        StringBuilder hex = new StringBuilder();
        for (int i = 0; i < 8; i++) hex.append(String.format("%02x", hash[i]));
        return hex.toString();
    }

    static String hex(byte[] bytes) {
        StringBuilder hex = new StringBuilder();
        for (byte b : bytes) hex.append(String.format("%02x", b));
        return hex.toString();
    }

    // ----------------------------------------------------------- the matrix

    static final int[] SMALL_SIZES = {
        0, 1, 2, 3, 4, 5, 8, 16, 100, 257, 258, 259, 262, 263, 1000, 4096,
        16383, 16384, 16385, 32768, 32769, 65535, 65536, 65537,
    };
    static final int[] LARGE_SIZES = { 100000, 262144, 1048576 };
    static final int[] ALL_LEVELS = { -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9 };
    static final int[] RAW_LEVELS = { 0, 1, 5, 9 };
    static final int[] LARGE_LEVELS = { 0, 1, 6, 9 };

    static long seedOf(String kind, int size) {
        return (long) kind.hashCode() * 1_000_003L + size;
    }

    static int fitting(int size) { return 2 * size + 1024; }

    static List<String[]> deflateRecipes() {
        List<String[]> recipes = new ArrayList<>();
        SplitMix choose = new SplitMix(20261209L);
        String[] buffers = { "512", "37", "1", "65536" };
        for (String kind : KINDS) {
            for (int size : SMALL_SIZES) {
                String common = kind + "\t" + size + "\t" + seedOf(kind, size);
                String fit = "O:" + fitting(size);
                for (int level : ALL_LEVELS)
                    for (int strategy = 0; strategy <= 2; strategy++)
                        recipes.add(new String[] { common, fit, "" + level, "" + strategy, "z" });
                for (int level : RAW_LEVELS)
                    recipes.add(new String[] { common, fit, "" + level, "0", "r" });
                for (int extra = 0; extra < 5; extra++) {
                    int level = ALL_LEVELS[choose.below(ALL_LEVELS.length)];
                    int strategy = choose.below(3);
                    String wrap = choose.below(2) == 0 ? "z" : "r";
                    String driver;
                    switch (extra) {
                        case 0: {
                            String n = buffers[choose.below(buffers.length)];
                            if (n.equals("1") && size > 4096) n = "37";
                            driver = "O:" + n;
                            break;
                        }
                        case 1:
                            driver = "C:" + (1 + choose.below(5000)) + ":" + (16 + choose.below(4000))
                                + ":" + new int[] { 0, 2, 3 }[choose.below(3)];
                            break;
                        case 2:
                            // At least 8 bytes of output: below the size of an empty
                            // stored block, a flush loop that calls again while the
                            // buffer fills never ends (in zlib, not only here).
                            driver = "C:" + (1 + choose.below(300)) + ":" + (8 + choose.below(100))
                                + ":" + new int[] { 0, 2, 3 }[choose.below(3)];
                            if (size > 16385) driver = "C:" + (1000 + choose.below(9000)) + ":512:2";
                            break;
                        case 3:
                            driver = "P:" + choose.below(size + 1) + ":" + (16 + choose.below(70000))
                                + ":" + ALL_LEVELS[choose.below(ALL_LEVELS.length)] + ":" + choose.below(3);
                            break;
                        default:
                            driver = "R:" + (64 + choose.below(70000));
                            break;
                    }
                    recipes.add(new String[] { common, driver, "" + level, "" + strategy, wrap });
                }
            }
            for (int size : LARGE_SIZES) {
                String common = kind + "\t" + size + "\t" + seedOf(kind, size);
                for (int level : LARGE_LEVELS)
                    for (int strategy = 0; strategy <= 2; strategy++)
                        recipes.add(new String[] { common, "O:" + fitting(size), "" + level, "" + strategy, "z" });
                recipes.add(new String[] { common, "O:512", "0", "0", "r" });
                recipes.add(new String[] { common, "C:65536:4096:2", "6", "0", "z" });
            }
        }
        return recipes;
    }

    /**
     * Inputs on both sides of two thresholds a broad matrix rarely hits:
     * deflate_slow drops a length-3 match farther than TOO_FAR (4096), and
     * deflate_stored copies straight to the output only blocks of at least
     * min(pending_buf_size - 5, w_size) = 32768 bytes unless flushing all.
     */
    static List<String[]> boundaryRecipes() {
        List<String[]> recipes = new ArrayList<>();
        for (int distance = 4094; distance <= 4098; distance++) {
            int size = distance + 6;
            String common = "toofar\t" + size + "\t" + seedOf("toofar", size);
            for (int level : ALL_LEVELS)
                for (int strategy = 0; strategy <= 1; strategy++)
                    recipes.add(new String[] { common, "O:" + fitting(size), "" + level, "" + strategy, "z" });
        }
        int size = 100000;
        String common = "random\t" + size + "\t" + seedOf("random", size);
        for (String wrap : new String[] { "z", "r" }) {
            for (int chunk = 32766; chunk <= 32770; chunk++)
                recipes.add(new String[] { common, "C:" + chunk + ":" + fitting(size) + ":0", "0", "0", wrap });
            // room for the block = buffer - 5 header bytes: 32767, 32768, 32769
            for (int n = 32771; n <= 32775; n++)
                recipes.add(new String[] { common, "O:" + n, "0", "0", wrap });
        }
        return recipes;
    }

    public static void main(String[] args) throws Exception {
        Path directory = Path.of(args[0]);
        if (args.length > 1 && args[1].equals("boundaries")) {
            try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(directory.resolve("deflate-boundary-vectors.tsv")))) {
                out.println("# kind\tsize\tseed\tdriver\tlevel\tstrategy\twrap\toutput_length\tsha256_prefix");
                for (String[] recipe : boundaryRecipes()) {
                    String[] fields = recipe[0].split("\t");
                    byte[] input = input(fields[0], Integer.parseInt(fields[1]), Long.parseLong(fields[2]));
                    byte[] output = drive(recipe[1], Integer.parseInt(recipe[2]), Integer.parseInt(recipe[3]),
                        recipe[4].equals("r"), input);
                    out.println(recipe[0] + "\t" + recipe[1] + "\t" + recipe[2] + "\t" + recipe[3] + "\t" + recipe[4]
                        + "\t" + output.length + "\t" + digest(output));
                }
            }
            return;
        }
        try (PrintWriter environment = new PrintWriter(Files.newBufferedWriter(directory.resolve("environment.txt")))) {
            environment.println("java.runtime.version=" + System.getProperty("java.runtime.version"));
            environment.println("java.vendor.version=" + System.getProperty("java.vendor.version"));
            environment.println("os.arch=" + System.getProperty("os.arch"));
            environment.println("lucene.main.version=" + org.apache.lucene.util.Constants.LUCENE_MAIN_VERSION);
            environment.println("lucene.jre.is.64bit=" + org.apache.lucene.util.Constants.JRE_IS_64BIT);
            environment.println("lucene.oversize(65,1)=" + org.apache.lucene.util.ArrayUtil.oversize(65, 1));
        }
        int count = 0;
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(directory.resolve("deflate-vectors.tsv")))) {
            out.println("# kind\tsize\tseed\tdriver\tlevel\tstrategy\twrap\toutput_length\tsha256_prefix");
            for (String[] recipe : deflateRecipes()) {
                String[] fields = recipe[0].split("\t");
                byte[] input = input(fields[0], Integer.parseInt(fields[1]), Long.parseLong(fields[2]));
                byte[] output = drive(recipe[1], Integer.parseInt(recipe[2]), Integer.parseInt(recipe[3]),
                    recipe[4].equals("r"), input);
                out.println(recipe[0] + "\t" + recipe[1] + "\t" + recipe[2] + "\t" + recipe[3] + "\t" + recipe[4]
                    + "\t" + output.length + "\t" + digest(output));
                count++;
            }
            for (String kind : KINDS) {
                int[] sizes = { 0, 1, 2, 3, 63, 64, 65, 100, 1000, 4096, 16384, 61440, 65537, 100000, 262144 };
                for (int size : sizes) {
                    byte[] input = input(kind, size, seedOf(kind, size));
                    for (int pieces : new int[] { 1, 3 }) {
                        byte[] output = lucene(pieces, input);
                        out.println(kind + "\t" + size + "\t" + seedOf(kind, size) + "\tL:" + pieces
                            + "\t9\t0\tz\t" + output.length + "\t" + digest(output));
                        count++;
                    }
                }
            }
        }
        System.err.println("deflate vectors: " + count);
        System.err.println("inflate vectors: " + InflateVectors.write(directory));
    }

    // --------------------------------------------------------------- inflate

    static final class InflateVectors {

        /** Inflate the whole input as Java's Inflater reports it. */
        static String verdict(byte[] input, boolean raw) throws Exception {
            Inflater inflater = new Inflater(raw);
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            try {
                inflater.setInput(input);
                byte[] buffer = new byte[65536];
                for (long i = 0; ; i++) {
                    if (i > GUARD) throw new IllegalStateException("no progress");
                    int count = inflater.inflate(buffer);
                    out.write(buffer, 0, count);
                    if (inflater.finished()) {
                        return "F\t" + out.size() + "\t" + digest(out.toByteArray()) + "\t" + inflater.getRemaining();
                    }
                    if (inflater.needsDictionary()) {
                        return "D\t0\t-\t" + Integer.toUnsignedString(inflater.getAdler(), 16);
                    }
                    if (count == 0 && inflater.needsInput()) {
                        return "N\t" + out.size() + "\t" + digest(out.toByteArray()) + "\t-";
                    }
                }
            } catch (DataFormatException e) {
                return "E\t0\t-\t" + e.getMessage();
            } finally {
                inflater.end();
            }
        }

        /**
         * Recipe: a source stream (kind,size,seed,level,strategy,wrap deflated
         * one-shot with a fitting buffer) and a mutation:
         *   K          keep as is
         *   T:n        keep the first n bytes
         *   F:bit      flip one bit
         *   S:pos:val  set one byte
         *   A:n        append n seeded random bytes
         *   G:n        replace by n seeded random bytes
         *   H:hex      replace by the given bytes
         */
        static byte[] mutate(byte[] source, String mutation, long seed) {
            String[] parts = mutation.split(":");
            SplitMix random = new SplitMix(seed);
            switch (parts[0]) {
                case "K":
                    return source;
                case "T":
                    return java.util.Arrays.copyOf(source, Integer.parseInt(parts[1]));
                case "F": {
                    byte[] copy = source.clone();
                    int bit = Integer.parseInt(parts[1]);
                    copy[bit / 8] ^= (byte) (1 << (bit % 8));
                    return copy;
                }
                case "S": {
                    byte[] copy = source.clone();
                    copy[Integer.parseInt(parts[1])] = (byte) Integer.parseInt(parts[2]);
                    return copy;
                }
                case "A": {
                    int n = Integer.parseInt(parts[1]);
                    byte[] copy = java.util.Arrays.copyOf(source, source.length + n);
                    for (int i = 0; i < n; i++) copy[source.length + i] = random.nextByte();
                    return copy;
                }
                case "G": {
                    byte[] garbage = new byte[Integer.parseInt(parts[1])];
                    for (int i = 0; i < garbage.length; i++) garbage[i] = random.nextByte();
                    return garbage;
                }
                case "H": {
                    String hex = parts.length > 1 ? parts[1] : "";
                    byte[] bytes = new byte[hex.length() / 2];
                    for (int i = 0; i < bytes.length; i++)
                        bytes[i] = (byte) Integer.parseInt(hex.substring(2 * i, 2 * i + 2), 16);
                    return bytes;
                }
                default:
                    throw new IllegalArgumentException(mutation);
            }
        }

        static final String[] CRAFTED = {
            "", "78", "789c", "789d", "7801", "889c", "79dc", "7c9c", "78bb", "78bb00000001",
            "78f9", "78f90000", "78f90000000001", "0300", "03", "06", "07", "0001", "010000",
            "010000ffff", "010100feff41", "010100fffe41", "000000ffff", "0100", "05", "05e0",
            "04e0", "fd", "fdff", "fdffff", "ff", "ffffffff", "edbd07", "ed", "0400", "040080",
            "05c0810000000000803f", "030000", "4b04000000", "4b0400", "4bcc4b0400", "4b4c040000",
            "6300", "6380", "e30200", "e302", "8c0100", "6302000000ff",
            "789c030000000001", "789c030000000000", "789c4b04000062006201", "789c4b040000620062",
        };

        static int write(Path directory) throws Exception {
            int count = 0;
            SplitMix choose = new SplitMix(424242L);
            try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(directory.resolve("inflate-vectors.tsv")))) {
                out.println("# kind\tsize\tseed\tlevel\tstrategy\twrap\tmutation\tstatus\toutput_length\tsha256_prefix\tdetail");
                for (String hex : CRAFTED) {
                    for (String wrap : new String[] { "z", "r" }) {
                        String mutation = "H:" + hex;
                        byte[] input = mutate(new byte[0], mutation, 0);
                        out.println("zeros\t0\t0\t0\t0\t" + wrap + "\t" + mutation + "\t" + verdict(input, wrap.equals("r")));
                        count++;
                    }
                }
                int[] sizes = { 0, 1, 3, 100, 259, 1000, 4096, 20000, 70000 };
                for (String kind : KINDS) {
                    for (int size : sizes) {
                        long seed = seedOf(kind, size);
                        byte[] input = input(kind, size, seed);
                        for (int variant = 0; variant < 3; variant++) {
                            int level = new int[] { 0, 6, 9, 1, 3 }[choose.below(5)];
                            int strategy = choose.below(3);
                            String wrap = choose.below(2) == 0 ? "z" : "r";
                            byte[] source = drive("O:" + fitting(size), level, strategy, wrap.equals("r"), input);
                            List<String> mutations = new ArrayList<>();
                            mutations.add("K");
                            mutations.add("A:" + (1 + choose.below(9)));
                            for (int t = 0; t < 4; t++) mutations.add("T:" + choose.below(source.length));
                            for (int f = 0; f < 6; f++) mutations.add("F:" + choose.below(source.length * 8));
                            mutations.add("S:" + choose.below(source.length) + ":" + choose.below(256));
                            mutations.add("G:" + (1 + choose.below(64)));
                            for (String mutation : mutations) {
                                byte[] damaged = mutate(source, mutation, seed + mutation.hashCode());
                                out.println(kind + "\t" + size + "\t" + seed + "\t" + level + "\t" + strategy + "\t"
                                    + wrap + "\t" + mutation + "\t" + verdict(damaged, wrap.equals("r")));
                                count++;
                            }
                        }
                    }
                }
            }
            return count;
        }
    }
}
