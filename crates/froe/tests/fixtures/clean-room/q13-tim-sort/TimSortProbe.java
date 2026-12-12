// The comparison sequence of `Collections.sort(List, Comparator)` on an
// `ArrayList` (the call `FilterIterators.SortIterator` makes, QE §7.1), for
// froe's clean-room TimSort (`crates/froe/src/java/tim_sort.rs`).
//
// Public API only (process.md §2.1.5). Every element is an `Integer` naming
// its original position; the comparator logs each call as (first argument,
// second argument) and answers either by a key table (`key:` inputs) or by
// a deterministic, deliberately inconsistent tournament over the positions
// (`tournament:` inputs), which can make the sort report the violated
// contract. Nothing else in the probe touches the elements.
//
//   java TimSortProbe.java SEED      the corpus, inputs drawn from SEED
//
// Each row's input is `key:K0,K1,...` or `tournament:N`; its result is
// `count=C;hash=H;outcome=O[;log=...;order=...]`:
//   * C: the number of comparator calls;
//   * H: FNV-1a (64-bit, over ints: h ^= v; h *= 0x100000001b3, from
//     0xcbf29ce484222325) of the calls' arguments, first then second, in
//     call order, as 16 lower-case hex digits;
//   * O: `sorted:` and the same hash over the sorted positions, or
//     `threw:CLASS:MESSAGE` when the sort threw;
//   * log/order: for inputs of at most 40 elements, the calls as
//     `first.second` and the sorted positions, comma-separated.
//
// The tournament's answer for positions a != b: with x = min, y = max,
// r = ((x * 2654435761 + y * 2246822519) >>> 13) % 3 - 1 (long arithmetic),
// compare(a, b) = a < b ? r : -r; compare(a, a) = 0.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.SplittableRandom;

public class TimSortProbe {
    static final long FNV_OFFSET = 0xcbf29ce484222325L;
    static final long FNV_PRIME = 0x100000001b3L;

    public static void main(String[] arguments) throws IOException {
        if (arguments.length != 1) {
            throw new IllegalArgumentException("usage: SEED");
        }
        long seed = Long.parseLong(arguments[0]);
        try (Vectors vectors = new Vectors("TimSortProbe")) {
            vectors.metadata("seed", Long.toString(seed));
            vectors.metadata("generator", "tim-sort/SplittableRandom");
            corpus(vectors, new SplittableRandom(seed));
        }
    }

    static final String[] SHAPES = {
        "random", "dups", "asc", "desc", "descdup", "ascswap", "runs", "longruns",
        "saw", "pipe", "equal", "blocks", "runlens", "tournament"
    };

    static void corpus(Vectors vectors, SplittableRandom random) {
        List<Integer> sizes = new ArrayList<>();
        for (int n = 0; n <= 70; n++) {
            sizes.add(n);
        }
        int[] large = {96, 127, 128, 129, 200, 255, 256, 257, 400, 511, 512, 513,
                       777, 1000, 1023, 1024, 1025, 1500, 1999, 2000};
        for (int n : large) {
            sizes.add(n);
        }
        for (int n : sizes) {
            for (String shape : SHAPES) {
                int variants = switch (shape) {
                    case "random", "dups", "runs", "blocks", "tournament" -> 2;
                    case "runlens", "longruns" -> n >= 256 ? 12 : 2;
                    default -> 1;
                };
                for (int variant = 0; variant < variants; variant++) {
                    String id = shape + "/" + n + "/" + variant;
                    if (shape.equals("tournament")) {
                        int size = n;
                        vectors.run(id, "tournament:" + n, () -> sortTournament(size));
                    } else {
                        int[] keys = keys(shape, n, random);
                        StringBuilder input = new StringBuilder("key:");
                        for (int index = 0; index < keys.length; index++) {
                            if (index > 0) {
                                input.append(',');
                            }
                            input.append(keys[index]);
                        }
                        vectors.run(id, input.toString(),
                            () -> sort(n, (a, b) -> Integer.compare(keys[a], keys[b])));
                    }
                }
            }
        }
    }

    static int[] keys(String shape, int n, SplittableRandom random) {
        int[] keys = new int[n];
        switch (shape) {
            case "random" -> {
                for (int i = 0; i < n; i++) keys[i] = random.nextInt(Math.max(1, n * 4));
            }
            case "dups" -> {
                for (int i = 0; i < n; i++) keys[i] = random.nextInt(4);
            }
            case "asc" -> {
                for (int i = 0; i < n; i++) keys[i] = i;
            }
            case "desc" -> {
                for (int i = 0; i < n; i++) keys[i] = n - i;
            }
            case "descdup" -> {
                for (int i = 0; i < n; i++) keys[i] = (n - i) / 3;
            }
            case "ascswap" -> {
                for (int i = 0; i < n; i++) keys[i] = i;
                for (int swap = 0; n > 1 && swap < n / 20 + 1; swap++) {
                    int a = random.nextInt(n);
                    int b = random.nextInt(n);
                    int kept = keys[a];
                    keys[a] = keys[b];
                    keys[b] = kept;
                }
            }
            case "runs", "longruns" -> {
                int longest = shape.equals("runs") ? 64 : 400;
                int at = 0;
                while (at < n) {
                    int length = Math.min(n - at, random.nextInt(1, longest + 1));
                    int base = random.nextInt(n * 4 + 1);
                    boolean descending = random.nextBoolean();
                    int value = base;
                    for (int i = 0; i < length; i++) {
                        keys[at + i] = value;
                        int step = random.nextInt(0, 3);
                        value += descending ? -step : step;
                    }
                    at += length;
                }
            }
            case "saw" -> {
                for (int i = 0; i < n; i++) keys[i] = i % 17;
            }
            case "pipe" -> {
                for (int i = 0; i < n; i++) keys[i] = Math.min(i, n - i);
            }
            case "equal" -> {
            }
            case "blocks" -> {
                // Consecutive values cut into blocks, the blocks shuffled:
                // merges that gallop.
                List<int[]> blocks = new ArrayList<>();
                int at = 0;
                while (at < n) {
                    int length = Math.min(n - at, random.nextInt(1, 101));
                    blocks.add(new int[] {at, length});
                    at += length;
                }
                for (int i = blocks.size() - 1; i > 0; i--) {
                    int j = random.nextInt(i + 1);
                    int[] kept = blocks.get(i);
                    blocks.set(i, blocks.get(j));
                    blocks.set(j, kept);
                }
                int position = 0;
                for (int[] block : blocks) {
                    for (int i = 0; i < block[1]; i++) keys[position++] = block[0] + i;
                }
            }
            case "runlens" -> {
                // Strictly ascending runs of varied lengths, each starting
                // anywhere: the merge policy decides the merges.
                int at = 0;
                while (at < n) {
                    int length = Math.min(n - at, random.nextInt(1, 160));
                    int value = random.nextInt(1000);
                    for (int i = 0; i < length; i++) {
                        keys[at + i] = value;
                        value += random.nextInt(1, 40);
                    }
                    at += length;
                }
            }
            default -> throw new IllegalArgumentException(shape);
        }
        return keys;
    }

    static String sortTournament(int n) {
        return sort(n, (a, b) -> {
            if (a == b) {
                return 0;
            }
            long x = Math.min(a, b);
            long y = Math.max(a, b);
            int r = (int) (((x * 2654435761L + y * 2246822519L) >>> 13) % 3) - 1;
            return a < b ? r : -r;
        });
    }

    interface Answer {
        int compare(int a, int b);
    }

    static String sort(int n, Answer answer) {
        List<Integer> list = new ArrayList<>(n);
        for (int i = 0; i < n; i++) {
            list.add(i);
        }
        List<int[]> calls = new ArrayList<>();
        Comparator<Integer> comparator = (a, b) -> {
            calls.add(new int[] {a, b});
            return answer.compare(a, b);
        };
        String outcome;
        try {
            Collections.sort(list, comparator);
            long order = FNV_OFFSET;
            for (int value : list) {
                order = (order ^ value) * FNV_PRIME;
            }
            outcome = "sorted:" + hex(order);
        } catch (RuntimeException thrown) {
            outcome = "threw:" + thrown.getClass().getName() + ":" + thrown.getMessage();
        }
        long hash = FNV_OFFSET;
        for (int[] call : calls) {
            hash = (hash ^ call[0]) * FNV_PRIME;
            hash = (hash ^ call[1]) * FNV_PRIME;
        }
        StringBuilder result = new StringBuilder();
        result.append("count=").append(calls.size()).append(";hash=").append(hex(hash))
            .append(";outcome=").append(outcome);
        if (n <= 40) {
            result.append(";log=");
            for (int index = 0; index < calls.size(); index++) {
                if (index > 0) {
                    result.append(',');
                }
                result.append(calls.get(index)[0]).append('.').append(calls.get(index)[1]);
            }
            if (outcome.startsWith("sorted:")) {
                result.append(";order=");
                for (int index = 0; index < list.size(); index++) {
                    if (index > 0) {
                        result.append(',');
                    }
                    result.append(list.get(index));
                }
            }
        }
        return result.toString();
    }

    static String hex(long value) {
        return String.format("%016x", value);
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
