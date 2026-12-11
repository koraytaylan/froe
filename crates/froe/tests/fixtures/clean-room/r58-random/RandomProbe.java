// Inventory R58: java.util.Random's nextInt(int) on seeded generators, as
// the pinned image answers. Public API only (process.md §2.1.5): new
// Random(long), nextInt(int), nextLong().
//
//   java RandomProbe.java scripts SEED COUNT   the named seeds, then COUNT seeds
//                                              drawn from SplittableRandom(SEED),
//                                              each running the fixed draw script
//   java RandomProbe.java bounds               nextInt(b) five times on
//                                              new Random(20261209) per bound b
//
// Input column: `seed` (scripts) or `bound` (bounds). Result: the draws,
// comma-separated, in order.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.Random;
import java.util.SplittableRandom;
import java.util.TreeSet;

public class RandomProbe {
    static final long[] NAMED_SEEDS = {
        0L, 1L, -1L, 42L, -7L, 123456789012345L, Long.MIN_VALUE, Long.MAX_VALUE, 20261209L
    };

    /** The fixed draw script: nextInt over these bounds, then nextLong. */
    static final int[] SCRIPT_BOUNDS = {
        1, 2, 3, 10, 64, 100, 100000, 1 << 30, (1 << 30) + 1, Integer.MAX_VALUE
    };

    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 3 && arguments[0].equals("scripts")) {
            long meta = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("RandomProbe")) {
                vectors.metadata("seed", Long.toString(meta));
                vectors.metadata("generator", "seeds/SplittableRandom.nextLong");
                vectors.metadata("script", "nextInt(1,2,3,10,64,100,100000,2^30,2^30+1,MAX), nextLong");
                for (long seed : NAMED_SEEDS) {
                    script(vectors, "named/" + seed, seed);
                }
                SplittableRandom seeds = new SplittableRandom(meta);
                for (int index = 0; index < count; index++) {
                    script(vectors, "random/" + index, seeds.nextLong());
                }
            }
        } else if (arguments.length == 1 && arguments[0].equals("bounds")) {
            try (Vectors vectors = new Vectors("RandomProbe")) {
                for (int bound : bounds()) {
                    vectors.run("bound/" + bound, Integer.toString(bound), () -> {
                        Random random = new Random(20261209L);
                        StringBuilder drawn = new StringBuilder();
                        for (int draw = 0; draw < 5; draw++) {
                            if (draw > 0) {
                                drawn.append(',');
                            }
                            drawn.append(random.nextInt(bound));
                        }
                        return drawn.toString();
                    });
                }
            }
        } else {
            throw new IllegalArgumentException("usage: scripts SEED COUNT | bounds");
        }
    }

    static void script(Vectors vectors, String caseId, long seed) {
        vectors.run(caseId, Long.toString(seed), () -> {
            Random random = new Random(seed);
            StringBuilder drawn = new StringBuilder();
            for (int bound : SCRIPT_BOUNDS) {
                drawn.append(random.nextInt(bound)).append(',');
            }
            drawn.append(random.nextLong());
            return drawn.toString();
        });
    }

    /**
     * Non-positive bounds, 1..1100, every power of two and its neighbours,
     * the top of the int range, and odd bounds just above powers of two
     * (where rejection is likeliest).
     */
    static TreeSet<Integer> bounds() {
        TreeSet<Integer> bounds = new TreeSet<>();
        bounds.add(0);
        bounds.add(-1);
        bounds.add(-64);
        bounds.add(Integer.MIN_VALUE);
        for (int bound = 1; bound <= 1100; bound++) {
            bounds.add(bound);
        }
        for (int shift = 0; shift <= 30; shift++) {
            int power = 1 << shift;
            bounds.add(power);
            bounds.add(power + 1);
            if (power > 1) {
                bounds.add(power - 1);
            }
            bounds.add(power + power / 2 + 1);
        }
        for (int below = 0; below < 40; below++) {
            bounds.add(Integer.MAX_VALUE - below);
        }
        bounds.add(1_000_000_007);
        bounds.add(1_431_655_765);
        bounds.add(2_000_000_011);
        return bounds;
    }

    // ---- Copy everything below into a new probe unchanged. ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
