// WP3 probe: AbstractMap.toString and AbstractCollection.toString of
// HashMap, HashSet and ArrayList values (spec-java-hash-collections.md §7,
// §9.4): separators, empty collections, null, nesting, self-reference and
// keys holding lone surrogates.
//
// Public API only (process.md §2.1.5).
//
//   java ToStringProbe.java
//
// Input column: the case's name; the Rust test builds the same value.
// Result column: the value's toString().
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

public class ToStringProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("ToStringProbe")) {
            vectors.run("empty-map", "empty-map", () -> new HashMap<String, Object>());
            vectors.run("empty-list", "empty-list", () -> new ArrayList<Object>());
            vectors.run("empty-set", "empty-set", () -> new HashSet<String>());
            vectors.run("media-metadata", "media-metadata", () -> {
                Map<String, Object> map = new HashMap<>();
                map.put("width", 640.0);
                map.put("height", 480.0);
                map.put("duration", 12.5);
                map.put("framerate", 29.97);
                map.put("a", null);
                map.put("b", true);
                return map;
            });
            vectors.run("nested", "nested", () -> {
                List<Object> list = new ArrayList<>();
                list.add(1.0);
                list.add("x");
                list.add(null);
                list.add(new ArrayList<>());
                list.add(new HashMap<>());
                Map<String, Object> inner = new HashMap<>();
                inner.put("k", "v");
                inner.put("n", 1.0E10);
                Map<String, Object> map = new HashMap<>();
                map.put("list", list);
                map.put("map", inner);
                return map;
            });
            vectors.run("self-map", "self-map", () -> {
                Map<String, Object> map = new HashMap<>();
                map.put("a", "1");
                map.put("self", map);
                return map;
            });
            vectors.run("self-list", "self-list", () -> {
                List<Object> list = new ArrayList<>();
                list.add("x");
                list.add(list);
                return list;
            });
            vectors.run("surrogate-keys", "surrogate-keys", () -> {
                Map<String, Object> map = new HashMap<>();
                map.put("\ud800", "lone");
                map.put("𝕊", "pair");
                map.put("", "");
                return map;
            });
            vectors.run("string-set", "string-set", () -> {
                Set<String> set = new HashSet<>();
                for (String name : new String[] {"jcr:read", "jcr:write", "rep:write", "jcr:all", "Aa", "BB"}) {
                    set.add(name);
                }
                return set;
            });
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
