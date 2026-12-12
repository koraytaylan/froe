// Which `equals` (and `compareTo`) calls a `HashMap` makes on the keys of
// a tree bin, for plan 0013's TimSort follow-up: whether the order of those
// calls can show in froe (`crates/froe/src/java_hash/tree_slot.rs`).
//
// Public API only (process.md §2.1.5). Twelve keys share bucket 0 of a
// 64-slot table (hashes 0, 64, 128 and 192, three keys each, below 2^16 so
// `HashMap`'s spreading leaves them alone), which makes the bucket a tree
// bin; every key logs each `equals` call as `RECEIVER=ARGUMENT`, where a
// stored key is `sN` and a lookup key `qN` (`N` its id; keys of one id are
// equal), and each `compareTo` call as `cmp`. After the puts, each stored
// id is looked up with a fresh equal key, then one absent id per hash.
//
// Three key classes: `plain` (not Comparable), `interface` (Comparable
// only through an interface `Ordered extends Comparable<Ordered>`, as
// Oak's `PropertyStateValue` is through `PropertyValue`), and `direct`
// (`implements Comparable<Direct>`). Each scenario runs REPEAT times with
// fresh key objects; the result records:
//   * same-hash-only: every equals call was between keys of equal hash;
//   * query-receiver: every lookup's equals calls had the lookup key as
//     receiver (and every put's the key being put);
//   * found: every lookup found its stored value, and no absent id did;
//   * compare-to: whether any compareTo call was made;
//   * sequences: the number of distinct equals/compareTo call sequences
//     seen over the repetitions (1 = deterministic), reported as `1` or
//     `many`;
//   * insertion-order: whether, in any repetition, the absent lookup
//     `q100` first asked its hash's keys in the order they were put
//     (s0, s4, s8): `seen` or `never`;
//   * first: the first repetition's whole call sequence.
//
//   java TreeBinEqualsProbe.java REPEAT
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

public class TreeBinEqualsProbe {
    static final List<String> LOG = new ArrayList<>();
    /** The key whose put or lookup is running, or null. */
    static Key current;
    static boolean receiverAlwaysCurrent = true;
    static boolean sameHashOnly = true;

    static class Key {
        final int id;
        final int hash;
        final boolean query;

        Key(int id, int hash, boolean query) {
            this.id = id;
            this.hash = hash;
            this.query = query;
        }

        @Override
        public int hashCode() {
            return hash;
        }

        @Override
        public boolean equals(Object other) {
            Key key = (Key) other;
            LOG.add(name() + "=" + key.name());
            if (this != current) {
                receiverAlwaysCurrent = false;
            }
            if (key.hash != hash) {
                sameHashOnly = false;
            }
            return key.id == id;
        }

        String name() {
            return (query ? "q" : "s") + id;
        }
    }

    interface Ordered extends Comparable<Ordered> {
    }

    static final class ViaInterface extends Key implements Ordered {
        ViaInterface(int id, int hash, boolean query) {
            super(id, hash, query);
        }

        @Override
        public int compareTo(Ordered other) {
            LOG.add("cmp");
            return Integer.compare(id, ((Key) other).id);
        }
    }

    static final class Direct extends Key implements Comparable<Direct> {
        Direct(int id, int hash, boolean query) {
            super(id, hash, query);
        }

        @Override
        public int compareTo(Direct other) {
            LOG.add("cmp");
            return Integer.compare(id, other.id);
        }
    }

    static Key key(String kind, int id, boolean query) {
        int hash = 64 * (id % 4);
        return switch (kind) {
            case "plain" -> new Key(id, hash, query);
            case "interface" -> new ViaInterface(id, hash, query);
            case "direct" -> new Direct(id, hash, query);
            default -> throw new IllegalArgumentException(kind);
        };
    }

    public static void main(String[] arguments) throws IOException {
        if (arguments.length != 1) {
            throw new IllegalArgumentException("usage: REPEAT");
        }
        int repeat = Integer.parseInt(arguments[0]);
        try (Vectors vectors = new Vectors("TreeBinEqualsProbe")) {
            vectors.metadata("repeat", Integer.toString(repeat));
            for (String kind : new String[] {"plain", "interface", "direct"}) {
                vectors.run("tree-bin/" + kind, kind, () -> scenario(kind, repeat));
            }
        }
    }

    static String scenario(String kind, int repeat) {
        receiverAlwaysCurrent = true;
        sameHashOnly = true;
        boolean found = true;
        boolean compareTo = false;
        Set<List<String>> sequences = new HashSet<>();
        List<String> first = null;
        int insertionOrder = 0;
        for (int round = 0; round < repeat; round++) {
            LOG.clear();
            Map<Key, Integer> map = new HashMap<>(64);
            for (int id = 0; id < 12; id++) {
                Key stored = key(kind, id, false);
                current = stored;
                map.put(stored, id);
            }
            for (int id = 0; id < 12; id++) {
                Key lookup = key(kind, id, true);
                current = lookup;
                Integer value = map.get(lookup);
                found &= value != null && value == id;
            }
            for (int id = 100; id < 104; id++) {
                Key lookup = key(kind, id, true);
                current = lookup;
                found &= map.get(lookup) == null;
            }
            current = null;
            compareTo |= LOG.contains("cmp");
            sequences.add(new ArrayList<>(LOG));
            List<String> visits = new ArrayList<>();
            for (String call : LOG) {
                if (call.startsWith("q100=") && !visits.contains(call)) {
                    visits.add(call);
                }
            }
            if (visits.equals(List.of("q100=s0", "q100=s4", "q100=s8"))) {
                insertionOrder++;
            }
            if (first == null) {
                first = new ArrayList<>(LOG);
            }
        }
        return "same-hash-only=" + sameHashOnly
            + ";query-receiver=" + receiverAlwaysCurrent
            + ";found=" + found
            + ";compare-to=" + compareTo
            + ";sequences=" + (sequences.size() == 1 ? "1" : "many")
            + ";insertion-order=" + (insertionOrder == 0 ? "never" : "seen")
            + ";first=" + String.join(",", first);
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
