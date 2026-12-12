// How the image's JVM (Temurin 21.0.10) writes a Java String holding an
// unpaired surrogate as UTF-8: the bytes a JCR caller prints. froe's port
// is froe::java_text::JavaText::printed, which `froe query` prints every
// value, column name and exception text with (plan 0013, UTF-16
// follow-up). Public API only. Written clean-room; no JDK source
// consulted.
//
//   java Utf8EncodeProbe.java
//
// Each case prints, as lower-case hex, the bytes of one channel:
//   getBytes      String.getBytes(StandardCharsets.UTF_8)
//   printStream   new PrintStream(bytes, true, UTF_8).print(s)
//   writer        new OutputStreamWriter(bytes, UTF_8).write(s), flushed
//   charsetEncode StandardCharsets.UTF_8.encode(s)
//   line          a PrintStream as above: print(s), print('\t'), println(),
//                 so the ASCII separator after the value ends any pending
//                 high surrogate (a streaming encoder holds a trailing one)
//   split         a PrintStream: print(s), then print(s) again, which
//                 shows a pair completed across two prints
// The metadata records the default charsets a JCR caller's System.out and
// System.err use in the image.

import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.PrintStream;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.ByteBuffer;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;

public class Utf8EncodeProbe {
    public static void main(String[] arguments) throws IOException {
        try (Vectors vectors = new Vectors("Utf8EncodeProbe")) {
            vectors.metadata("file.encoding", String.valueOf(System.getProperty("file.encoding")));
            vectors.metadata("stdout.encoding", String.valueOf(System.getProperty("stdout.encoding")));
            vectors.metadata("stderr.encoding", String.valueOf(System.getProperty("stderr.encoding")));
            vectors.metadata("default.charset", Charset.defaultCharset().name());
            String[] inputs = {
                "", "a", "é", "€", "�", "?",
                "😀", "a😀b",
                "\uD800", "\uDC00", "\uDBFF", "\uDFFF",
                "a\uD800", "\uD800a", "a\uDC00b",
                "\uD800\uD800", "\uDC00\uD800", "\uDC00\uDC00",
                "\uD800𐀀", "😀\uDE00", "\uD83D😀",
                "x\uD800:a", "<strong>ab\uD835</strong>\uDC00 cd", "\uD835", "\uDC00\uD835",
            };
            for (int index = 0; index < inputs.length; index++) {
                String text = inputs[index];
                String input = Vectors.escape(text);
                vectors.run("getBytes/" + index, input,
                    () -> Vectors.hex(text.getBytes(StandardCharsets.UTF_8)));
                vectors.run("printStream/" + index, input, () -> {
                    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                    PrintStream stream = new PrintStream(bytes, true, StandardCharsets.UTF_8);
                    stream.print(text);
                    stream.flush();
                    return Vectors.hex(bytes.toByteArray());
                });
                vectors.run("writer/" + index, input, () -> {
                    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                    Writer writer = new OutputStreamWriter(bytes, StandardCharsets.UTF_8);
                    writer.write(text);
                    writer.flush();
                    return Vectors.hex(bytes.toByteArray());
                });
                vectors.run("line/" + index, input, () -> {
                    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                    PrintStream stream = new PrintStream(bytes, true, StandardCharsets.UTF_8);
                    stream.print(text);
                    stream.print('\t');
                    stream.println();
                    stream.flush();
                    return Vectors.hex(bytes.toByteArray());
                });
                vectors.run("split/" + index, input, () -> {
                    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                    PrintStream stream = new PrintStream(bytes, true, StandardCharsets.UTF_8);
                    stream.print(text);
                    stream.print(text);
                    stream.flush();
                    return Vectors.hex(bytes.toByteArray());
                });
                vectors.run("charsetEncode/" + index, input, () -> {
                    ByteBuffer buffer = StandardCharsets.UTF_8.encode(text);
                    byte[] bytes = new byte[buffer.remaining()];
                    buffer.get(bytes);
                    return Vectors.hex(bytes);
                });
            }
        }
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
