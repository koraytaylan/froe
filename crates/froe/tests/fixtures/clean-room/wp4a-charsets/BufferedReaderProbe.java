// WP4a follow-up (docs/clean-room/spec-java-charsets.md §2.5): what
// java.io.BufferedReader returns call by call, and how it calls the
// java.io.Reader under it, observed through public API only (process.md
// §2.1.5): a Reader subclass that plays a script and logs every call.
//
//   java BufferedReaderProbe.java                    hand-picked scenarios
//   java BufferedReaderProbe.java fuzz SEED COUNT    seeded random scenarios
//
// A case's input column is "<text>;<reads>;<ready>;<script>":
//   text     parts joined by '+'; a part is "<n>*<units>" (the units n times
//            over) or "<units>"; in units '^' stands for U+000D, '~' for
//            U+000A and '@' for U+FEFF, every other character for itself
//   reads    comma-separated answers of the underlying read(cbuf, off,
//            len), one per call, then "every unit asked for": a number k
//            answers min(len, k, left) (k = 0 answers 0 even at the end;
//            -1 at the end otherwise), 'x' throws IOException("read
//            failed")
//   ready    "<answers>:<then>": the underlying ready() answers t / f in
//            turn ('x' throws IOException("ready failed")), then always
//            r (units left), t (true) or f (false)
//   script   space-separated operations on the BufferedReader: s read(),
//            c<N> read(cbuf, 0, N), y ready(), m<N> mark(N), R reset(),
//            l readLine(), k<N> skip(N); a trailing '*' (on s, c, l, k)
//            repeats the operation until it returns -1 / null / 0 or throws
// The result is "ops=<results>;out=<units>:<sha>;log=<calls>": each
// operation's result (s: the unit in hex, "u" when repeated, or -1; c: the
// count; y: t/f; m, R: ok; l: the line's length or null; k: the count
// skipped; a throw: !<class>:<message>), runs of equal results written
// <result>x<count>; the number of units returned and the SHA-256 (first 16
// hex digits) of their UTF-16BE bytes (a line followed by U+000A); the
// underlying reader's calls in order (r<asked>:<answer>, y<answer>, and
// any other method by name), run-length encoded the same way. A throw
// does not end the script.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.Reader;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;

public class BufferedReaderProbe {
    static final String[] TEXTS = {
        "", "a", "abc", "^", "~", "^~", "~^", "a^", "a~", "a^~", "^^~~", "a^b~c^~d", "a^~^~b",
        "~~~", "^^^", "abc^~def^ghi~jkl", "@abc", "8191*a+^+~+b", "8191*a+^+b", "8191*a+^", "8191*a+~+b",
        "8190*a+^~+c", "8192*a+~+x", "8192*a+^~+x", "8193*a+^~", "20000*a", "20000*a+^~+3*b",
        "300*abcdefghij^~", "300*abcdefghij^", "300*abcdefghij~", "9000*b+^", "16383*a+^+~+z",
        "16384*a+^~+16384*b+~"
    };

    /** Underlying read answers, with the ready() answers they pair with. */
    static final String[][] STREAMS = {
        {"", ":r"}, {"", ":f"}, {"", ":t"}, {"1,1,1,1,1,1,1,1,1,1", ":r"}, {"1,1,1,1,1,1,1,1,1,1", ":f"},
        {"3,0,0,2,0,5", ":r"}, {"0,0,0,0", ":f"}, {"2,1", ":r"}, {"5,8191", ":r"}, {"8191,1", ":r"},
        {"8191,1", ":f"}, {"100,100,100", "fftf:r"}, {"4000,4000,4000", "ttf:f"}
    };

    static final String[] SCRIPTS = {
        "s*", "l*", "c1*", "c2*", "c100*", "c8191*", "c8192*", "c8193*", "c10000*", "c16384*", "c0 s c0*",
        "y s y l y c5*", "l s*", "l c3*", "l y s*", "l k1 s*", "l k0 s*", "l c8192*", "l l c1*", "k3 s*",
        "k8191 l*", "k10000 l*", "k20000*", "k1*", "k0 k2 l*", "y l y l y l y l y",
        "R", "m1 R s*", "m1 s R s*", "m1 s s R s*", "m1 c8192 R s*", "m5 c4 c8192 R s*", "m5 c5 R s*",
        "m5 c5 s R s*", "m5 c6 R s*", "m8192 c8192 s R l*", "m8193 c8192 s R l*", "m20000 c19999 R l*",
        "m20000 c20000 s R l*", "m5 c3 R c3 R s*", "m1 s s R m1 R s*", "m0 R s*", "m0 s R s*",
        "m3 l R l*", "l m1 l R l*", "l m1 s R s*", "m2 k5 R s*", "m10 k10000 R s*", "m1 c10000 R s*",
        "c5 m1 c10000 R s*", "m100 l* R l*", "s m8191 c8191 R c8192*", "c8191 m2 s s R c4*",
        "m1 y R", "m16384 c16384 R c16384 s R l*", "m4 c3 m2 c2 R c3*", "m1 R R R s*",
        "c10 m50 c100 R c100*", "l R"
    };

    /** Scenarios whose underlying reader throws. */
    static final String[][] FAILING = {
        {"x", ":r"}, {"3,x", ":r"}, {"2,x,4", ":r"}, {"5,x", ":t"}, {"8191,x", ":r"}, {"0,x", ":r"},
        {"1,1", "x:r"}, {"1,1", "tx:r"}, {"", "x:r"}
    };

    static final String[] FAILING_TEXTS = {"abc^~def~ghi", "9000*a+^~+b", "a^"};

    static final String[] FAILING_SCRIPTS = {
        "s*", "c10*", "l*", "c20000*", "m1 s R s*", "y s y c10*", "m3 c3 c3 R s*", "k5 s*", "l l l*"
    };

    public static void main(String[] arguments) throws Exception {
        if (arguments.length == 0) {
            try (Vectors vectors = new Vectors("BufferedReaderProbe")) {
                handPicked(vectors);
            }
        } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("BufferedReaderProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "buffered-reader/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                for (int index = 0; index < count; index++) {
                    String input = randomScenario(random);
                    vectors.run("fuzz/" + index, Vectors.escape(input), () -> scenario(input));
                }
            }
        } else {
            throw new IllegalArgumentException("usage: [fuzz SEED COUNT]");
        }
    }

    static void handPicked(Vectors vectors) {
        int index = 0;
        for (String text : TEXTS) {
            for (String[] stream : STREAMS) {
                for (String script : SCRIPTS) {
                    String input = text + ";" + stream[0] + ";" + stream[1] + ";" + script;
                    vectors.run("pick/" + index++, Vectors.escape(input), () -> scenario(input));
                }
            }
        }
        index = 0;
        for (String text : FAILING_TEXTS) {
            for (String[] stream : FAILING) {
                for (String script : FAILING_SCRIPTS) {
                    String input = text + ";" + stream[0] + ";" + stream[1] + ";" + script;
                    vectors.run("fail/" + index++, Vectors.escape(input), () -> scenario(input));
                }
            }
        }
    }

    // ---- random scenarios ----

    static final int[] SIZES = {0, 1, 2, 3, 5, 100, 4096, 8190, 8191, 8192, 8193, 10000, 16383, 16384, 20000};

    static int size(SplittableRandom random) {
        return random.nextInt(4) == 0 ? random.nextInt(20001) : SIZES[random.nextInt(SIZES.length)];
    }

    static String randomScenario(SplittableRandom random) {
        StringBuilder text = new StringBuilder();
        int parts = random.nextInt(9);
        for (int part = 0; part < parts; part++) {
            if (part > 0) {
                text.append('+');
            }
            if (random.nextInt(3) == 0) {
                int count = random.nextInt(4) == 0 ? random.nextInt(1, 9000) : random.nextInt(1, 40);
                text.append(count).append("*");
                int length = random.nextInt(1, 5);
                for (int unit = 0; unit < length; unit++) {
                    text.append("ab^~".charAt(random.nextInt(4)));
                }
            } else {
                int length = random.nextInt(1, 7);
                for (int unit = 0; unit < length; unit++) {
                    text.append("ab^~^~@".charAt(random.nextInt(7)));
                }
            }
        }
        StringBuilder reads = new StringBuilder();
        int answers = random.nextInt(7);
        for (int answer = 0; answer < answers; answer++) {
            if (answer > 0) {
                reads.append(',');
            }
            int kind = random.nextInt(40);
            if (kind == 0) {
                reads.append('x');
            } else if (kind < 8) {
                reads.append('0');
            } else if (kind < 20) {
                reads.append(random.nextInt(1, 4));
            } else {
                reads.append(Math.max(1, size(random)));
            }
        }
        StringBuilder ready = new StringBuilder();
        int readies = random.nextInt(5);
        for (int answer = 0; answer < readies; answer++) {
            int kind = random.nextInt(30);
            ready.append(kind == 0 ? 'x' : kind % 2 == 0 ? 't' : 'f');
        }
        ready.append(':').append("rrrtf".charAt(random.nextInt(5)));
        StringBuilder script = new StringBuilder();
        int ops = random.nextInt(1, 25);
        for (int op = 0; op < ops; op++) {
            if (op > 0) {
                script.append(' ');
            }
            switch (random.nextInt(14)) {
                case 0, 1 -> script.append('s');
                case 2, 3, 4 -> script.append('c').append(size(random));
                case 5, 6 -> script.append('l');
                case 7 -> script.append('y');
                case 8, 9 -> script.append('m').append(size(random));
                case 10, 11 -> script.append('R');
                case 12 -> script.append('k').append(size(random));
                default -> script.append("slc".charAt(random.nextInt(3)))
                    .append(random.nextBoolean() ? "" : "1");
            }
            char kind = script.charAt(script.lastIndexOf(" ") + 1);
            if ("sclk".indexOf(kind) >= 0 && random.nextInt(12) == 0) {
                script.append('*');
            }
        }
        return text + ";" + reads + ";" + ready + ";" + script;
    }

    // ---- one scenario ----

    static String expandText(String descriptor) {
        StringBuilder out = new StringBuilder();
        if (descriptor.isEmpty()) {
            return "";
        }
        for (String part : descriptor.split("\\+")) {
            int star = part.indexOf('*');
            int count = star < 0 ? 1 : Integer.parseInt(part.substring(0, star));
            String units = star < 0 ? part : part.substring(star + 1);
            units = units.replace('^', '\r').replace('~', '\n').replace('@', '﻿');
            for (int index = 0; index < count; index++) {
                out.append(units);
            }
        }
        return out.toString();
    }

    static String scenario(String input) throws Exception {
        String[] fields = input.split(";", -1);
        ScriptedReader under = new ScriptedReader(expandText(fields[0]), fields[1], fields[2]);
        BufferedReader target = new BufferedReader(under);
        Runs ops = new Runs();
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        long[] units = {0};
        for (String operation : fields[3].split(" ")) {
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
                if (result.equals("-1") || result.equals("null") || ("kc".indexOf(op.charAt(0)) >= 0 && result.equals("0"))) {
                    break;
                }
            } while (repeat);
        }
        byte[] hash = digest.digest();
        StringBuilder sha = new StringBuilder();
        for (int index = 0; index < 8; index++) {
            sha.append(String.format("%02x", hash[index] & 0xff));
        }
        return "ops=" + ops + ";out=" + units[0] + ":" + sha + ";log=" + under.log;
    }

    static String apply(BufferedReader target, String op, MessageDigest digest, long[] units, boolean repeat)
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
                String line = target.readLine();
                if (line == null) {
                    return "null";
                }
                for (char c : line.toCharArray()) {
                    add(digest, units, c);
                }
                add(digest, units, '\n');
                return Integer.toString(line.length());
            }
            case 'k' -> {
                return Long.toString(target.skip(number));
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

    /** A Reader that plays its read and ready() answers and logs every call. */
    static final class ScriptedReader extends Reader {
        final String text;
        int position;
        final String[] reads;
        int readIndex;
        final String readies;
        final char then;
        int readyIndex;
        final Runs log = new Runs();

        ScriptedReader(String text, String reads, String ready) {
            this.text = text;
            this.reads = reads.isEmpty() ? new String[0] : reads.split(",");
            int colon = ready.indexOf(':');
            this.readies = ready.substring(0, colon);
            this.then = ready.charAt(colon + 1);
        }

        @Override
        public int read(char[] buffer, int offset, int length) throws IOException {
            int left = text.length() - position;
            int got;
            if (readIndex < reads.length) {
                String answer = reads[readIndex++];
                if (answer.equals("x")) {
                    log.add("r" + length + ":x");
                    throw new IOException("read failed");
                }
                int limit = Integer.parseInt(answer);
                got = limit == 0 ? 0 : left == 0 ? -1 : Math.min(Math.min(length, limit), left);
            } else {
                got = length == 0 ? 0 : left == 0 ? -1 : Math.min(length, left);
            }
            if (got > 0) {
                text.getChars(position, position + got, buffer, offset);
                position += got;
            }
            log.add("r" + length + ":" + got);
            return got;
        }

        @Override
        public int read() throws IOException {
            log.add("READ1");
            return super.read();
        }

        @Override
        public boolean ready() throws IOException {
            char answer = readyIndex < readies.length() ? readies.charAt(readyIndex++)
                : then == 'r' ? (position < text.length() ? 't' : 'f') : then;
            log.add("y" + answer);
            if (answer == 'x') {
                throw new IOException("ready failed");
            }
            return answer == 't';
        }

        @Override
        public long skip(long count) throws IOException {
            log.add("SKIP");
            return super.skip(count);
        }

        @Override
        public boolean markSupported() {
            log.add("MARKSUPPORTED");
            return false;
        }

        @Override
        public void mark(int limit) throws IOException {
            log.add("MARK");
            super.mark(limit);
        }

        @Override
        public void reset() throws IOException {
            log.add("RESET");
            super.reset();
        }

        @Override
        public void close() {
            log.add("CLOSE");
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
