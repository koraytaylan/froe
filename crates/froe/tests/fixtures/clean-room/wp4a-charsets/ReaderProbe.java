// WP4a (docs/clean-room/spec-java-charsets.md §2.4, §2.5): what
// java.io.InputStreamReader and java.io.BufferedReader return read by read,
// and how they call the java.io.InputStream under them, observed through
// public API only (process.md §2.1.5): an InputStream subclass that logs
// every read(byte[], int, int) and available() call.
//
//   java ReaderProbe.java              the scenarios below
//
// A case's input column is a byte descriptor, parts joined by '+':
//   h<hex>             the bytes themselves
//   f<count>.<hex>     the bytes <hex>, <count> times over
//   r<length>.<seed>   the generator of GenerateCharsetVectors.java
//                      (tests/fixtures/java_charset), SplitMix64
// The case id is "<charset>/<reader>/<stream>/<script>/<input index>":
//   reader   isr | isr-report | br | br-report  (InputStreamReader over the
//            charset (REPLACE) or over charset.newDecoder() (REPORT), bare
//            or inside a BufferedReader)
//   stream   remaining | zero | trickle<K> | trickle<K>z: every read
//            returns min(asked, left[, K]) bytes; available() answers what
//            is left, or 0 ("z" and "zero")
//   script   space-separated operations: s read(), c<N> read(cbuf,0,N),
//            y ready(), m<N> mark(N), R reset(), l readLine(); a trailing
//            '*' repeats the operation until it returns -1 / null / throws
// The result is "ops=<results>;out=<units>:<sha>;log=<calls>": each
// operation's result (s: the unit in hex, "u" when repeated, or -1; c: the count; y: t/f; m, R:
// ok; l: the line's length or null; a throw: !<class>:<message>), runs of
// equal results written <result>x<count>; the SHA-256 (first 16 hex digits)
// of the UTF-16BE bytes of every unit returned (a line followed by U+000A);
// the stream's calls in order (r<asked>:<returned>, a<answer>), run-length
// encoded the same way.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.Reader;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;

public class ReaderProbe {
    static final String[] CHARSETS = {
        "UTF-8", "UTF-16", "UTF-16LE", "x-UTF-16LE-BOM", "UTF-32", "CESU-8", "windows-1252",
        "US-ASCII", "Shift_JIS", "GB18030", "x-IBM930", "ISO-2022-JP", "x-ISCII91", "x-JISAutoDetect"
    };

    /** Inputs every charset reads. */
    static final String[] COMMON = {
        "h", "h41", "r300.7", "r9000.2002", "r20000.2001", "f9000.41", "f8191.41+h0d0a+f20.42",
        "f8191.41+h0d+h0a42", "f8190.41+h0d0d0a0a+h43", "f100.410a+h0d0a0d", "f20.41+he9+f30.42"
    };

    /** Inputs one charset family reads: boundaries inside multi-byte sequences. */
    static String[] special(String charset) {
        return switch (charset) {
            case "UTF-8", "CESU-8" -> new String[] {
                "f8191.61+he282ac+f10.61", "f8190.61+hf09f9880+f10.61", "f8191.61+hf09f9880",
                "f8191.61+he2", "f8192.61+hc3a9", "f8191.61+hc3", "f8189.61+heda080edb080+f9.62",
                "f8191.61+hf09f98+h41", "f16383.61+hf09f9880+f3.62", "hf09f9880f09f9880",
                "f3.f09f9880", "f4097.e282ac"
            };
            case "UTF-16", "UTF-16LE", "x-UTF-16LE-BOM" -> new String[] {
                "hfeff+f4095.0061+hd83dde00+f5.0061", "hfffe+f4095.6100+h3dd800de+f5.6100",
                "f4095.0061+hd83d", "f4096.0061+h00", "hfe", "hd83dde00d83dde00", "f4097.d83dde00",
                "hfffe+f9000.4100", "f4095.6100+h3dd8+h00de"
            };
            case "UTF-32" -> new String[] {
                "h0000feff+f2047.00000061+h0001f600+f5.00000061", "f2047.00000061+h0001f600",
                "h0000fe", "f2048.0001f600", "hfffe0000+f3000.41000000"
            };
            case "Shift_JIS" -> new String[] {"f8191.41+h82a0+f10.41", "f8191.41+h82", "f4097.82a0"};
            case "GB18030" -> new String[] {
                "f8190.41+h90308130+f10.41", "f8191.41+h8130", "f2049.90308130", "f8191.41+hb0a1"
            };
            case "x-IBM930" -> new String[] {
                "f8190.c1+h0e4541+h0f+f10.c1", "h0e+f5000.4541+h0f", "f8191.c1+h0e", "h0e41"
            };
            case "ISO-2022-JP" -> new String[] {
                "f8190.41+h1b2442+f10.3021", "h1b2442+f5000.3021+h1b2842+f10.41", "f8191.41+h1b",
                "h0e21+f9000.21+h0f41"
            };
            case "x-ISCII91" -> new String[] {"h41a1", "ha1e9", "f8191.41+ha1+he9", "f8191.41+ha1", "f9000.a1"};
            case "x-JISAutoDetect" -> new String[] {
                "f8191.41+ha4a2a4a4", "f8190.41+ha4a2a4a4", "f100.41+ha4a2+f9000.41", "f100.41+h82a0",
                "f100.41+h1b2442+f10.3021", "f8000.41+h8ea1+f300.a4a2", "f9000.a4a2", "f9000.82a0",
                "h82a0a4a2", "ha4a2"
            };
            default -> new String[0];
        };
    }

    static final String[] SCRIPTS_ISR = {
        "c8192*", "c4096*", "c2*", "c1*", "s*", "c8191*", "s c3 s c8191 y c5*", "c0 s c0 c1 y c8192*",
        "c10000*"
    };
    static final String[] SCRIPTS_BR = {
        "c8192*", "s*", "l*", "c4096*", "c20000*", "m1 s R s c100 m1 c8192 R c10*",
        "R", "m1 c8192 c8192 R", "m1 s s R", "m10000 c9000 R c8192*", "m8192 c8192 R c4*",
        "m1 l R l*", "l c1*", "y s y c8191 y c8192*", "m20000 c8191 c8191 c8191 R l*"
    };

    public static void main(String[] arguments) throws Exception {
        try (Vectors vectors = new Vectors("ReaderProbe")) {
            for (String charsetName : CHARSETS) {
                Charset charset = Charset.forName(charsetName);
                List<String> inputs = new ArrayList<>(List.of(COMMON));
                inputs.addAll(List.of(special(charsetName)));
                for (int index = 0; index < inputs.size(); index++) {
                    String descriptor = inputs.get(index);
                    byte[] bytes = expand(descriptor);
                    List<String> streams = new ArrayList<>(List.of("remaining", "zero"));
                    if (bytes.length <= 400) {
                        streams.addAll(List.of("trickle1", "trickle3", "trickle1z"));
                    } else {
                        streams.addAll(List.of("trickle5000", "trickle5000z"));
                    }
                    for (String reader : new String[] {"isr", "isr-report", "br", "br-report"}) {
                        String[] scripts = reader.startsWith("br") ? SCRIPTS_BR : SCRIPTS_ISR;
                        for (String stream : streams) {
                            for (String script : scripts) {
                                if (skip(reader, stream, script)) {
                                    continue;
                                }
                                int inputIndex = index;
                                vectors.run(charsetName + "/" + reader + "/" + stream + "/" + script + "/" + inputIndex,
                                    descriptor, () -> scenario(charset, reader, stream, script, bytes));
                            }
                        }
                    }
                }
            }
        }
    }

    /** Keeps the corpus small: the long scripts run on two streams only. */
    static boolean skip(String reader, String stream, String script) {
        boolean basic = script.equals("c8192*") || script.equals("s*") || script.equals("l*");
        if (stream.startsWith("trickle") && !basic && !script.equals("c2*") && !script.startsWith("y")) {
            return true;
        }
        if (reader.endsWith("report") && !basic && !script.equals("c4096*") && !script.equals("c1*")) {
            return true;
        }
        return false;
    }

    static String scenario(Charset charset, String reader, String stream, String script, byte[] bytes)
            throws Exception {
        LoggingStream in = new LoggingStream(bytes, stream);
        Reader base = reader.endsWith("report")
            ? new InputStreamReader(in, charset.newDecoder())
            : new InputStreamReader(in, charset);
        Reader target = reader.startsWith("br") ? new BufferedReader(base) : base;
        Runs ops = new Runs();
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        long[] units = {0};
        for (String operation : script.split(" ")) {
            boolean repeat = operation.endsWith("*");
            String op = repeat ? operation.substring(0, operation.length() - 1) : operation;
            do {
                String result;
                try {
                    result = apply(target, op, digest, units, repeat);
                } catch (Exception thrown) {
                    ops.add("!" + thrown.getClass().getName() + ":" + thrown.getMessage());
                    break;
                }
                ops.add(result);
                if (result.equals("-1") || result.equals("null")) {
                    break;
                }
            } while (repeat);
        }
        byte[] hash = digest.digest();
        StringBuilder sha = new StringBuilder();
        for (int index = 0; index < 8; index++) {
            sha.append(String.format("%02x", hash[index] & 0xff));
        }
        return "ops=" + ops + ";out=" + units[0] + ":" + sha + ";log=" + in.log;
    }

    static String apply(Reader target, String op, MessageDigest digest, long[] units, boolean repeat)
            throws IOException {
        char kind = op.charAt(0);
        int number = op.length() > 1 ? Integer.parseInt(op.substring(1)) : 0;
        switch (kind) {
            case 's' -> {
                int unit = target.read();
                if (unit >= 0) {
                    add(digest, units, (char) unit);
                    return repeat ? "u" : String.format("%04x", unit);
                }
                return "-1";
            }
            case 'c' -> {
                char[] buffer = new char[number];
                int count = target.read(buffer, 0, number);
                for (int index = 0; index < count; index++) {
                    add(digest, units, buffer[index]);
                }
                return Integer.toString(count);
            }
            case 'y' -> {
                return target.ready() ? "t" : "f";
            }
            case 'm' -> {
                target.mark(number);
                return "ok";
            }
            case 'R' -> {
                target.reset();
                return "ok";
            }
            case 'l' -> {
                String line = ((BufferedReader) target).readLine();
                if (line == null) {
                    return "null";
                }
                for (char c : line.toCharArray()) {
                    add(digest, units, c);
                }
                add(digest, units, '\n');
                return Integer.toString(line.length());
            }
            default -> throw new IllegalArgumentException(op);
        }
    }

    static void add(MessageDigest digest, long[] units, char unit) {
        digest.update((byte) (unit >>> 8));
        digest.update((byte) unit);
        units[0]++;
    }

    /** Equal neighbouring results written once with a count. */
    static final class Runs {
        final StringBuilder out = new StringBuilder();
        String last;
        int count;

        void add(String result) {
            if (result.equals(last)) {
                count++;
                return;
            }
            flush();
            last = result;
            count = 1;
        }

        void flush() {
            if (last == null) {
                return;
            }
            if (out.length() > 0) {
                out.append(',');
            }
            out.append(last);
            if (count > 1) {
                out.append('x').append(count);
            }
            last = null;
        }

        @Override
        public String toString() {
            flush();
            return out.toString();
        }
    }

    /** A byte array stream that logs its calls. */
    static final class LoggingStream extends InputStream {
        final byte[] bytes;
        int position;
        final int trickle;
        final boolean zero;
        final Runs log = new Runs();

        LoggingStream(byte[] bytes, String kind) {
            this.bytes = bytes;
            if (kind.startsWith("trickle")) {
                String rest = kind.substring("trickle".length());
                zero = rest.endsWith("z");
                trickle = Integer.parseInt(zero ? rest.substring(0, rest.length() - 1) : rest);
            } else {
                zero = kind.equals("zero");
                trickle = Integer.MAX_VALUE;
            }
        }

        @Override
        public int read() {
            int got = position < bytes.length ? bytes[position++] & 0xff : -1;
            log.add("b" + (got < 0 ? -1 : 1));
            return got;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) {
            int got;
            if (length == 0) {
                got = 0;
            } else if (position >= bytes.length) {
                got = -1;
            } else {
                got = Math.min(Math.min(length, bytes.length - position), trickle);
                System.arraycopy(bytes, position, buffer, offset, got);
                position += got;
            }
            log.add("r" + length + ":" + got);
            return got;
        }

        @Override
        public int available() {
            int answer = zero ? 0 : bytes.length - position;
            log.add("a" + answer);
            return answer;
        }
    }

    // ---- inputs ----

    static byte[] expand(String descriptor) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (String part : descriptor.split("\\+")) {
            char kind = part.charAt(0);
            String rest = part.substring(1);
            switch (kind) {
                case 'h' -> out.writeBytes(parseHex(rest));
                case 'f' -> {
                    int dot = rest.indexOf('.');
                    int count = Integer.parseInt(rest.substring(0, dot));
                    byte[] unit = parseHex(rest.substring(dot + 1));
                    for (int index = 0; index < count; index++) {
                        out.writeBytes(unit);
                    }
                }
                case 'r' -> {
                    int dot = rest.indexOf('.');
                    out.writeBytes(random(Integer.parseInt(rest.substring(0, dot)),
                        Long.parseLong(rest.substring(dot + 1))));
                }
                default -> throw new IllegalArgumentException(part);
            }
        }
        return out.toByteArray();
    }

    static byte[] parseHex(String text) {
        byte[] out = new byte[text.length() / 2];
        for (int index = 0; index < out.length; index++) {
            out[index] = (byte) Integer.parseInt(text.substring(2 * index, 2 * index + 2), 16);
        }
        return out;
    }

    /** SplitMix64, as GenerateCharsetVectors.java has it. */
    static final class SplitMix {
        long state;

        SplitMix(long seed) {
            state = seed;
        }

        long next() {
            long z = (state += 0x9E3779B97F4A7C15L);
            z = (z ^ (z >>> 30)) * 0xBF58476D1CE4E5B9L;
            z = (z ^ (z >>> 27)) * 0x94D049BB133111EBL;
            return z ^ (z >>> 31);
        }

        int below(int n) {
            return (int) ((next() >>> 1) % n);
        }
    }

    static final String[] ESCAPES = {
        "(B", "(J", "(I", "$@", "$B", "$(D", "$A", "$)A", "$)G", "$*H", "$+I", "$)C", "N", "O"
    };

    static final int[][] MARKS = {
        {0xFE, 0xFF}, {0xFF, 0xFE}, {0xEF, 0xBB, 0xBF}, {0x00, 0x00, 0xFE, 0xFF}, {0xFF, 0xFE, 0x00, 0x00}
    };

    /** GenerateCharsetVectors.random: shapes the decoders care about. */
    static byte[] random(int length, long seed) {
        SplitMix r = new SplitMix(seed);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        while (out.size() < length) {
            switch (r.below(16)) {
                case 0, 1, 2, 3, 4, 5 -> out.write(r.below(256));
                case 6 -> out.write('a' + r.below(26));
                case 7 -> {
                    out.write(0x1B);
                    for (char c : ESCAPES[r.below(ESCAPES.length)].toCharArray()) {
                        out.write(c);
                    }
                }
                case 8 -> out.write(r.below(2) == 0 ? 0x0E : 0x0F);
                case 9 -> {
                    out.write(r.below(2) == 0 ? 0x8E : 0x8F);
                    for (int i = 0; i < 3; i++) {
                        out.write(0xA1 + r.below(94));
                    }
                }
                case 10 -> {
                    out.write(0x81 + r.below(126));
                    out.write(0x30 + r.below(10));
                    out.write(0x81 + r.below(126));
                    out.write(0x30 + r.below(10));
                }
                case 11 -> {
                    out.write(0xA1 + r.below(94));
                    out.write(0xA1 + r.below(94));
                }
                case 12 -> {
                    int cp = r.below(0x110000);
                    if (cp < 0x80) {
                        out.write(cp);
                    } else if (cp < 0x800) {
                        out.write(0xC0 | (cp >> 6));
                        out.write(0x80 | (cp & 0x3F));
                    } else if (cp < 0x10000) {
                        out.write(0xE0 | (cp >> 12));
                        out.write(0x80 | ((cp >> 6) & 0x3F));
                        out.write(0x80 | (cp & 0x3F));
                    } else {
                        out.write(0xF0 | (cp >> 18));
                        out.write(0x80 | ((cp >> 12) & 0x3F));
                        out.write(0x80 | ((cp >> 6) & 0x3F));
                        out.write(0x80 | (cp & 0x3F));
                    }
                }
                case 13 -> {
                    int n = 1 + r.below(3);
                    for (int i = 0; i < n; i++) {
                        out.write(0);
                    }
                }
                case 14 -> {
                    for (int b : MARKS[r.below(MARKS.length)]) {
                        out.write(b);
                    }
                }
                default -> {
                    out.write(0x80 + r.below(128));
                    out.write(0x40 + r.below(0xBF));
                }
            }
        }
        byte[] all = out.toByteArray();
        byte[] cut = new byte[length];
        System.arraycopy(all, 0, cut, 0, length);
        return cut;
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
