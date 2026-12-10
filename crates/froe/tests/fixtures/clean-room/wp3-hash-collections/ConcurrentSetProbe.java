// WP3 probe: the iteration order of ConcurrentHashMap.newKeySet() driven by
// one thread, after a scripted history of adds, removes and addAll
// (spec-java-hash-collections.md §5, §9.2).
//
// Public API only (process.md §2.1.5): ConcurrentHashMap.newKeySet(),
// ArrayList and String.hashCode.
//
//   java ConcurrentSetProbe.java                    hand-picked scenarios
//   java ConcurrentSetProbe.java fuzz SEED COUNT    seeded random scenarios
//   java ConcurrentSetProbe.java pick SEED INDEX... chosen cases of a fuzz run
//
// Input column: "KEY KEY ...;OP OP ..." where
//   KEY  the script's String keys, numbered from 0 in this list
//   OP   +i add key i      -i remove key i
//        s+i append key i to a side ArrayList
//        a   addAll(side list), then start a new side list
//        n   replace the set by a new ConcurrentHashMap.newKeySet()
//        =   print the keys in iteration order
// Result column: each print as the key numbers joined by ",", prints
// joined by "|".
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.SplittableRandom;
import java.util.concurrent.ConcurrentHashMap;

public class ConcurrentSetProbe {
    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 0) {
            try (Vectors vectors = new Vectors("ConcurrentSetProbe")) {
                handPicked(vectors);
            }
        } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("ConcurrentSetProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "concurrent-set-scripts/SplittableRandom");
                Fuzz fuzz = new Fuzz(new SplittableRandom(seed));
                for (int index = 0; index < count; index++) {
                    run(vectors, "fuzz/" + seed + "/" + index, fuzz.script());
                }
            }
        } else if (arguments.length >= 3 && arguments[0].equals("pick")) {
            // Selected cases of a fuzz run, by index: the same scripts the
            // full run generates, kept as regression vectors.
            long seed = Long.parseLong(arguments[1]);
            java.util.TreeSet<Integer> picked = new java.util.TreeSet<>();
            for (int index = 2; index < arguments.length; index++) {
                picked.add(Integer.parseInt(arguments[index]));
            }
            try (Vectors vectors = new Vectors("ConcurrentSetProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "concurrent-set-scripts/SplittableRandom");
                Fuzz fuzz = new Fuzz(new SplittableRandom(seed));
                for (int index = 0; index <= picked.last(); index++) {
                    String script = fuzz.script();
                    if (picked.contains(index)) {
                        run(vectors, "fuzz/" + seed + "/" + index, script);
                    }
                }
            }
        } else {
            throw new IllegalArgumentException("usage: [fuzz SEED COUNT | pick SEED INDEX...]");
        }
    }

    static void run(Vectors vectors, String caseId, String script) {
        vectors.run(caseId, Vectors.escape(script), () -> replay(script));
    }

    static String replay(String script) {
        String[] parts = script.split(";", -1);
        String[] keys = parts[0].isEmpty() ? new String[0] : parts[0].split(" ");
        Map<String, Integer> numbers = new HashMap<>();
        for (int index = 0; index < keys.length; index++) {
            numbers.put(keys[index], index);
        }
        Set<String> set = ConcurrentHashMap.newKeySet();
        List<String> side = new ArrayList<>();
        StringBuilder printed = new StringBuilder();
        boolean first = true;
        for (String op : parts[1].split(" ")) {
            if (op.startsWith("s+")) {
                side.add(keys[Integer.parseInt(op.substring(2))]);
            } else if (op.startsWith("+")) {
                set.add(keys[Integer.parseInt(op.substring(1))]);
            } else if (op.startsWith("-")) {
                set.remove(keys[Integer.parseInt(op.substring(1))]);
            } else if (op.equals("a")) {
                set.addAll(side);
                side = new ArrayList<>();
            } else if (op.equals("n")) {
                set = ConcurrentHashMap.newKeySet();
            } else if (op.equals("=")) {
                if (!first) {
                    printed.append('|');
                }
                first = false;
                StringBuilder order = new StringBuilder();
                for (String key : set) {
                    if (order.length() > 0) {
                        order.append(',');
                    }
                    order.append(numbers.get(key));
                }
                printed.append(order);
            } else {
                throw new IllegalArgumentException("op " + op);
            }
        }
        return printed.toString();
    }

    static String compose(List<String> keys, List<String> ops) {
        return String.join(" ", keys) + ";" + String.join(" ", ops);
    }

    static int mixed(String key) {
        int hash = key.hashCode();
        return (hash ^ (hash >>> 16)) & 0x7fffffff;
    }

    static List<String> words(int blocks) {
        List<String> words = new ArrayList<>();
        for (int mask = 0; mask < (1 << blocks); mask++) {
            StringBuilder word = new StringBuilder();
            for (int block = 0; block < blocks; block++) {
                word.append((mask >> block & 1) == 0 ? "Aa" : "BB");
            }
            words.add(word.toString());
        }
        return words;
    }

    static void handPicked(Vectors vectors) {
        // Growth one add at a time.
        List<String> growing = new ArrayList<>();
        List<String> growOps = new ArrayList<>();
        for (int index = 0; index < 70; index++) {
            growing.add("_" + Integer.toString(index, 36) + ".cfs");
            growOps.add("+" + index);
            growOps.add("=");
        }
        run(vectors, "growing/one-by-one", compose(growing, growOps));

        // Equal-hash words: crowded slots in every table size, then removals.
        for (int blocks = 3; blocks <= 7; blocks++) {
            List<String> keys = words(blocks);
            List<String> ops = new ArrayList<>();
            for (int index = 0; index < keys.size(); index++) {
                ops.add("+" + ((index * 7) % keys.size()));
                ops.add("=");
            }
            for (int index = 0; index < keys.size(); index++) {
                ops.add("-" + ((index * 3) % keys.size()));
                ops.add("=");
            }
            run(vectors, "equal-hashes/" + blocks, compose(keys, ops));
        }

        // Re-adding a key already at position 8 or later of a plain slot.
        for (int position = 6; position <= 12; position++) {
            List<String> keys = words(4);
            List<String> ops = new ArrayList<>();
            for (int index = 0; index < position; index++) {
                ops.add("+" + index);
            }
            ops.add("=");
            for (int index = 0; index < position; index++) {
                ops.add("+" + index);
                ops.add("=");
            }
            run(vectors, "re-add/" + position, compose(keys, ops));
        }

        // Splits of a slot sequence with every tail shape, at 16 -> 32.
        for (int pattern = 0; pattern < 64; pattern++) {
            List<String> keys = new ArrayList<>();
            List<String> pool = new ArrayList<>();
            for (int index = 0; index < 200_000 && keys.size() < 6; index++) {
                String key = "k" + index;
                int slot = mixed(key) & 31;
                int bit = (pattern >> keys.size()) & 1;
                if (slot == 3 + 16 * bit) {
                    keys.add(key);
                }
            }
            for (int index = 0; index < 11; index++) {
                pool.add("f" + index);
            }
            List<String> all = new ArrayList<>(keys);
            all.addAll(pool);
            List<String> ops = new ArrayList<>();
            for (int index = 0; index < keys.size(); index++) {
                ops.add("+" + index);
            }
            ops.add("=");
            for (int index = 0; index < pool.size(); index++) {
                ops.add("+" + (keys.size() + index));
            }
            ops.add("=");
            run(vectors, "split-tails/" + pattern, compose(all, ops));
        }

        // addAll of a list: the order Oak's directory opens with.
        List<String> listing = new ArrayList<>();
        for (int index = 0; index < 40; index++) {
            listing.add("_" + index + (index % 3 == 0 ? ".si" : index % 3 == 1 ? ".cfe" : ".cfs"));
        }
        List<String> ops = new ArrayList<>();
        for (int index = listing.size() - 1; index >= 0; index--) {
            ops.add("s+" + index);
        }
        ops.add("a");
        ops.add("=");
        run(vectors, "add-all/listing", compose(listing, ops));
    }

    static final class Fuzz {
        static final String[] EXTENSIONS = {
            ".cfs", ".cfe", ".si", ".fdt", ".fdx", ".fnm", ".tim", ".tip", ".doc", ".pos", ".pay",
            ".nvd", ".nvm", ".dvd", ".dvm", ".del", ".liv", ""
        };
        final SplittableRandom random;
        final List<List<String>> buckets = new ArrayList<>();
        final List<String> pool = new ArrayList<>();

        Fuzz(SplittableRandom random) {
            this.random = random;
            for (int bucket = 0; bucket < 256; bucket++) {
                buckets.add(new ArrayList<>());
            }
            HashSet<String> seen = new HashSet<>();
            while (pool.size() < 40_000) {
                String name = randomName();
                if (seen.add(name)) {
                    pool.add(name);
                    buckets.get(mixed(name) & 255).add(name);
                }
            }
        }

        String randomName() {
            int shape = random.nextInt(10);
            if (shape < 2) {
                StringBuilder word = new StringBuilder();
                int blocks = 2 + random.nextInt(5);
                for (int block = 0; block < blocks; block++) {
                    word.append(random.nextBoolean() ? "Aa" : "BB");
                }
                return word.toString();
            }
            if (shape < 4) {
                return "segments_" + Integer.toString(random.nextInt(5000), 36);
            }
            StringBuilder name = new StringBuilder("_").append(Integer.toString(random.nextInt(3000), 36));
            if (random.nextInt(3) == 0) {
                name.append("_Lucene41_").append(random.nextInt(4));
            }
            if (random.nextInt(4) == 0) {
                name.append('_').append(Integer.toString(random.nextInt(50), 36));
            }
            return name.append(EXTENSIONS[random.nextInt(EXTENSIONS.length)]).toString();
        }

        List<String> keys() {
            List<String> keys = new ArrayList<>();
            HashSet<String> seen = new HashSet<>();
            int modulus = new int[] {16, 32, 64, 128, 256}[random.nextInt(5)];
            int hot = random.nextInt(3);
            for (int slot = 0; slot < hot; slot++) {
                int residue = random.nextInt(modulus);
                List<String> candidates = new ArrayList<>();
                for (int bucket = residue; bucket < 256; bucket += modulus) {
                    candidates.addAll(buckets.get(bucket));
                }
                int count = 6 + random.nextInt(random.nextInt(3) == 0 ? 60 : 16);
                for (int index = 0; index < count && !candidates.isEmpty(); index++) {
                    String key = candidates.get(random.nextInt(candidates.size()));
                    if (seen.add(key)) {
                        keys.add(key);
                    }
                }
            }
            int others = 1 + random.nextInt(random.nextInt(3) == 0 ? 300 : 60);
            for (int index = 0; index < others; index++) {
                String key = pool.get(random.nextInt(pool.size()));
                if (seen.add(key)) {
                    keys.add(key);
                }
            }
            for (int index = keys.size() - 1; index > 0; index--) {
                int other = random.nextInt(index + 1);
                String swap = keys.get(index);
                keys.set(index, keys.get(other));
                keys.set(other, swap);
            }
            return keys;
        }

        String script() {
            List<String> keys = keys();
            int size = keys.size();
            List<String> ops = new ArrayList<>();
            List<Integer> present = new ArrayList<>();
            int count = 5 + random.nextInt(random.nextInt(3) == 0 ? 500 : 150);
            for (int step = 0; step < count; step++) {
                int roll = random.nextInt(1000);
                if (roll < 600) {
                    int key = random.nextInt(4) == 0 && !present.isEmpty()
                        ? present.get(random.nextInt(present.size()))
                        : random.nextInt(size);
                    ops.add("+" + key);
                    if (!present.contains(key)) {
                        present.add(key);
                    }
                } else if (roll < 850) {
                    int key = !present.isEmpty() && random.nextInt(5) > 0
                        ? present.get(random.nextInt(present.size()))
                        : random.nextInt(size);
                    ops.add("-" + key);
                    present.remove(Integer.valueOf(key));
                } else if (roll < 920) {
                    int key = random.nextInt(size);
                    ops.add("s+" + key);
                } else if (roll < 935) {
                    ops.add("a");
                } else if (roll < 940) {
                    ops.add("n");
                    present.clear();
                } else {
                    ops.add("=");
                }
            }
            ops.add("=");
            return compose(keys, ops);
        }
    }

    // ---- Copied unchanged from HarnessExampleProbe.java ----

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
