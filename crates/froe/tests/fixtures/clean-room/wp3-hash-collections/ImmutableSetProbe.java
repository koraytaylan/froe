// WP3 probe: the iteration order of Set.of and Set.copyOf in one JVM launch
// (spec-java-hash-collections.md §6, §9.3). The order depends on a value
// the JVM draws at start-up, so each launch is its own vector file; the
// Rust test checks that one start-up value explains every order of a file.
//
// Public API only (process.md §2.1.5): Set.of, Set.copyOf, HashSet and
// String.hashCode. No reflection: the start-up value is never read.
//
//   java ImmutableSetProbe.java
//
// Input column: "of;KEY KEY ..." (Set.of(keys...)) or "copyOf;KEY KEY ..."
// (Set.copyOf of a HashSet the keys were added to in order). Result
// column: the key numbers in iteration order, joined by ",".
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

public class ImmutableSetProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("ImmutableSetProbe")) {
            SplittableRandom random = new SplittableRandom(20261210);
            for (int size = 0; size <= 40; size++) {
                for (int variant = 0; variant < 4; variant++) {
                    List<String> keys = keys(random, size, variant);
                    String joined = String.join(" ", keys);
                    vectors.run("of/" + size + "/" + variant, Vectors.escape("of;" + joined),
                        () -> order(Set.of(keys.toArray(new String[0])), keys));
                    vectors.run("copyOf/" + size + "/" + variant, Vectors.escape("copyOf;" + joined),
                        () -> order(Set.copyOf(new HashSet<>(keys)), keys));
                }
            }
            List<String> recorded = List.of("a", "b", "c", "f", "`");
            vectors.run("of/spec-record", Vectors.escape("of;" + String.join(" ", recorded)),
                () -> order(Set.of(recorded.toArray(new String[0])), recorded));
        }
    }

    /** Distinct keys: plain names, colliding names, or short random text. */
    static List<String> keys(SplittableRandom random, int size, int variant) {
        List<String> keys = new ArrayList<>();
        HashSet<String> seen = new HashSet<>();
        while (keys.size() < size) {
            String key;
            switch (variant) {
                case 0 -> key = "rule" + keys.size();
                case 1 -> key = Integer.toString(random.nextInt(1000), 36);
                case 2 -> {
                    StringBuilder word = new StringBuilder();
                    for (int block = 0; block < 6; block++) {
                        word.append(random.nextBoolean() ? "Aa" : "BB");
                    }
                    key = word.toString();
                }
                default -> key = Character.toString((char) ('a' + random.nextInt(26)))
                    + random.nextInt(100);
            }
            if (seen.add(key)) {
                keys.add(key);
            }
        }
        return keys;
    }

    static String order(Set<String> set, List<String> keys) {
        Map<String, Integer> numbers = new HashMap<>();
        for (int index = 0; index < keys.size(); index++) {
            numbers.put(keys.get(index), index);
        }
        StringBuilder order = new StringBuilder();
        for (String key : set) {
            if (order.length() > 0) {
                order.append(',');
            }
            order.append(numbers.get(key));
        }
        return order.toString();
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
