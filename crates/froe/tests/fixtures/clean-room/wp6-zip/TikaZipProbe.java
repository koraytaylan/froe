import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.Charset;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.zip.CRC32;
import java.util.zip.Deflater;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;
import org.xml.sax.helpers.DefaultHandler;

/**
 * WP6 follow-up: the zip stream as froe's callers drive it, through the
 * image's own Tika 1.28.5 and commons-io 2.21.0 jars (loaded from
 * /opt/sling/artifacts and called through their public API only).
 *
 * Modes:
 *   callers                 hand-picked archives
 *   callers-fuzz SEED COUNT seeded random archives
 *   large                   ZIP64 entries past 4 GiB (zeros; STORED ones
 *                           served from a sparse source, never held)
 *
 * Input: HEX|RUNS|SPARSE
 *   HEX      the archive, or its bytes around the sparse run
 *   RUNS     ACTIONS:SCRIPT runs separated by '/', each over a fresh
 *            ZipInputStream on the same archive; their traces are joined
 *            by a '#' token
 *   ACTIONS  one letter per entry, in order, after each getNextEntry:
 *            n  nothing (the next getNextEntry closes the entry)
 *            m  IOUtils.toString(zip, UTF_8), as OpenDocumentParser reads
 *               the mimetype entry
 *            t  TikaInputStream.get(zip), MimeTypes.detect, then reads of
 *               4096 to the end, as an embedded picture is read
 *            x  XMLReaderUtils.parseSAX(zip, new DefaultHandler(), ...)
 *            d  reads of 65536 to the end
 *            a  TikaInputStream.get(zip), then SCRIPT (always the last
 *               action: nothing is read after it)
 *   SPARSE   -, or OFFSET,LENGTH: LENGTH zero bytes inserted at OFFSET
 *   SCRIPT   ops on the TikaInputStream, comma-separated:
 *            D detect, F scanFormat (mark 524288, one read of 524288,
 *            reset), A available, M<n> mark, R<n> read(new byte[n]),
 *            Z reset, K<n> skip, S<kind>.<percent> one getSection
 *
 * Trace tokens (Trace below; up to 4000 folded tokens, then hashed):
 *   E@POS / END@POS / E!<exception>@POS   getNextEntry, source position
 *   r<len>:<ret>@POS                      a read of the zip stream
 *   b:<ret>@POS                           a one-byte read
 *   a<n>                                  the zip stream's available()
 *   k<n>:<ret>@POS                        the zip stream's skip(n)
 *   ...!                                  the first time a source read
 *                                         asked past the data
 *   M<crc of the string's UTF-16BE>@POS / M!<exception>@POS
 *   T<delivered>,<-1 or !exception>@POS[!] the Tika read's end
 *   t<ret>@POS                            each Tika-driven zip read's
 *                                         delivered count (no lengths)
 *   op tokens for SCRIPT (see runScript)
 */
public class TikaZipProbe {
    static final String ARTIFACTS = "/opt/sling/artifacts/";
    static Method tikaGet;
    static Method toStringMethod;
    static Method detectMethod;
    static Method parseSaxMethod;
    static Object mimeTypes;
    static Class<?> metadataClass;
    static Class<?> parseContextClass;

    public static void main(String[] arguments) throws Exception {
        load();
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("TikaZipProbe")) {
            vectors.metadata("tika-core", "1.28.5");
            vectors.metadata("commons-io", "2.21.0");
            switch (mode) {
                case "callers" -> callers(vectors);
                case "callers-fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", mode + "/SplittableRandom");
                    callersFuzz(vectors, new SplittableRandom(seed), count);
                }
                case "large" -> large(vectors);
                default -> throw new IllegalArgumentException("unknown mode " + mode);
            }
        }
    }

    static void load() throws Exception {
        URL[] jars = {
            new File(ARTIFACTS + "org/apache/tika/tika-core/1.28.5/tika-core-1.28.5.jar").toURI().toURL(),
            new File(ARTIFACTS + "commons-io/commons-io/2.21.0/commons-io-2.21.0.jar").toURI().toURL(),
        };
        URLClassLoader loader = new URLClassLoader(jars, TikaZipProbe.class.getClassLoader());
        Class<?> tika = Class.forName("org.apache.tika.io.TikaInputStream", true, loader);
        tikaGet = tika.getMethod("get", InputStream.class);
        Class<?> ioUtils = Class.forName("org.apache.commons.io.IOUtils", true, loader);
        toStringMethod = ioUtils.getMethod("toString", InputStream.class, Charset.class);
        metadataClass = Class.forName("org.apache.tika.metadata.Metadata", true, loader);
        Class<?> types = Class.forName("org.apache.tika.mime.MimeTypes", true, loader);
        mimeTypes = types.getMethod("getDefaultMimeTypes", ClassLoader.class).invoke(null, loader);
        detectMethod = types.getMethod("detect", InputStream.class, metadataClass);
        parseContextClass = Class.forName("org.apache.tika.parser.ParseContext", true, loader);
        Class<?> xml = Class.forName("org.apache.tika.utils.XMLReaderUtils", true, loader);
        parseSaxMethod = xml.getMethod("parseSAX", InputStream.class, DefaultHandler.class, parseContextClass);
    }

    static Object call(Method method, Object target, Object... arguments) throws Throwable {
        try {
            return method.invoke(target, arguments);
        } catch (InvocationTargetException wrapped) {
            throw wrapped.getCause();
        }
    }

    // ---------------------------------------------------------------- tracing

    /** Folds runs into TOKEN*COUNT; past LIMIT folded tokens, hashes the rest. */
    static final class Trace {
        static final int LIMIT = 4000;
        private final StringBuilder text = new StringBuilder();
        private final CRC32 hidden = new CRC32();
        private int emitted;
        private int hiddenCount;
        private String last;
        private int repeat;

        void add(String token) {
            if (token.equals(last)) {
                repeat++;
                return;
            }
            flush();
            last = token;
            repeat = 1;
        }

        private void flush() {
            if (last != null) {
                String folded = last + (repeat > 1 ? "*" + repeat : "") + ";";
                if (emitted < LIMIT) {
                    text.append(folded);
                    emitted++;
                } else {
                    hidden.update(folded.getBytes(StandardCharsets.UTF_8));
                    hiddenCount++;
                }
            }
            last = null;
        }

        @Override
        public String toString() {
            flush();
            return hiddenCount == 0 ? text.toString()
                : text + "H" + hiddenCount + "," + Long.toHexString(hidden.getValue()) + ";";
        }
    }

    static String thrown(Throwable thrown) {
        String text = thrown.getClass().getName();
        String message = thrown.getMessage();
        if (message != null) {
            text += ":" + message;
        }
        return "!" + text.replace(';', ',').replace('@', '#');
    }

    /** The archive's bytes with a run of zeros inserted, served without holding the run. */
    static final class Source extends InputStream {
        final byte[] data;
        final long sparseAt;
        final long sparseLength;
        long position;
        boolean pastEnd;

        Source(byte[] data, long sparseAt, long sparseLength) {
            this.data = data;
            this.sparseAt = sparseAt;
            this.sparseLength = sparseLength;
        }

        long length() {
            return data.length + sparseLength;
        }

        @Override
        public int read() {
            byte[] one = new byte[1];
            int count = read(one, 0, 1);
            return count < 0 ? -1 : one[0] & 0xff;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) {
            if (length == 0) {
                return 0;
            }
            long left = length() - position;
            if (length > left) {
                pastEnd = true;
            }
            if (left <= 0) {
                return -1;
            }
            int count = (int) Math.min(length, left);
            for (int index = 0; index < count; index++) {
                long at = position + index;
                byte value;
                if (at < sparseAt) {
                    value = data[(int) at];
                } else if (at < sparseAt + sparseLength) {
                    value = 0;
                } else {
                    value = data[(int) (at - sparseLength)];
                }
                buffer[offset + index] = value;
            }
            position += count;
            return count;
        }

        @Override
        public int available() {
            return (int) Math.min(Integer.MAX_VALUE, length() - position);
        }
    }

    /** What a consumer does to the zip stream, logged with the source position after each call. */
    static final class Spy extends InputStream {
        final ZipInputStream zip;
        final Source source;
        final Trace trace;
        final List<String> tikaReads;
        boolean reported;
        long delivered;
        /** Under a script: no positions, and a throw shows only as '!'. */
        boolean plain;
        boolean sawEnd;

        Spy(ZipInputStream zip, Source source, Trace trace, List<String> tikaReads) {
            this.zip = zip;
            this.source = source;
            this.trace = trace;
            this.tikaReads = tikaReads;
        }

        String at() {
            if (plain) {
                return "";
            }
            String text = "@" + source.position;
            if (source.pastEnd && !reported) {
                reported = true;
                text += "!";
            }
            return text;
        }

        @Override
        public int read() throws IOException {
            int value;
            try {
                value = zip.read();
            } catch (IOException failure) {
                trace.add("b:" + (plain ? "!" : thrown(failure)) + at());
                throw failure;
            }
            trace.add("b:" + (value < 0 ? -1 : 1) + at());
            return value;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) throws IOException {
            int count;
            try {
                count = zip.read(buffer, offset, length);
            } catch (IOException failure) {
                trace.add("r" + length + ":" + (plain ? "!" : thrown(failure)) + at());
                throw failure;
            }
            trace.add("r" + length + ":" + count + at());
            // The -1 reads after the first leave nothing to see: only the first is kept.
            if (tikaReads != null && (count >= 0 || !sawEnd)) {
                tikaReads.add("t" + count + "@" + source.position);
                sawEnd |= count < 0;
            }
            if (count > 0) {
                delivered += count;
            }
            return count;
        }

        @Override
        public int available() throws IOException {
            int available = zip.available();
            trace.add("a" + available);
            return available;
        }

        @Override
        public long skip(long count) throws IOException {
            long skipped;
            try {
                skipped = zip.skip(count);
            } catch (IOException failure) {
                trace.add("k" + count + ":" + (plain ? "!" : thrown(failure)) + at());
                throw failure;
            }
            trace.add("k" + count + ":" + skipped + at());
            return skipped;
        }

        @Override
        public void close() {
            // The callers shield the zip stream from the consumer's close.
        }
    }

    // ------------------------------------------------------------- one case

    static String run(byte[] data, String actions, long sparseAt, long sparseLength, String script) {
        Source source = new Source(data, sparseAt, sparseLength);
        ZipInputStream zip = new ZipInputStream(source);
        Trace trace = new Trace();
        boolean[] reported = {false};
        for (int index = 0; ; index++) {
            ZipEntry entry;
            try {
                entry = zip.getNextEntry();
            } catch (Throwable failure) {
                trace.add("E" + thrown(failure) + at(source, reported));
                break;
            }
            if (entry == null) {
                trace.add("END" + at(source, reported));
                break;
            }
            trace.add("E" + at(source, reported));
            char action = index < actions.length() ? actions.charAt(index) : 'n';
            Spy spy = new Spy(zip, source, trace, null);
            spy.reported = reported[0];
            boolean stop = act(action, spy, source, trace, script);
            reported[0] = spy.reported;
            if (stop) {
                break;
            }
        }
        return trace.toString();
    }

    static String at(Source source, boolean[] reported) {
        String text = "@" + source.position;
        if (source.pastEnd && !reported[0]) {
            reported[0] = true;
            text += "!";
        }
        return text;
    }

    /** Runs one consumer over the current entry; true when nothing may follow. */
    static boolean act(char action, Spy spy, Source source, Trace trace, String script) {
        switch (action) {
            case 'n' -> {
                return false;
            }
            case 'm' -> {
                try {
                    String text = (String) call(toStringMethod, null, spy, StandardCharsets.UTF_8);
                    CRC32 crc = new CRC32();
                    crc.update(text.getBytes(StandardCharsets.UTF_16BE));
                    trace.add("M" + Long.toHexString(crc.getValue()) + "," + text.length() + spy.at());
                } catch (Throwable failure) {
                    trace.add("M" + thrown(failure) + spy.at());
                }
                return false;
            }
            case 'd' -> {
                byte[] buffer = new byte[65536];
                try {
                    while (spy.read(buffer, 0, buffer.length) >= 0) {
                        // drain
                    }
                } catch (IOException failure) {
                    // logged by the spy
                }
                return false;
            }
            case 'x' -> {
                try {
                    Object context = parseContextClass.getConstructor().newInstance();
                    call(parseSaxMethod, null, spy, new DefaultHandler(), context);
                } catch (Throwable failure) {
                    // The parse's outcome is the XML parser's, not the zip stream's.
                }
                return false;
            }
            case 't' -> {
                List<String> reads = new ArrayList<>();
                Spy tikaSpy = new Spy(spy.zip, source, trace, reads);
                tikaSpy.reported = spy.reported;
                boolean pastBefore = source.pastEnd;
                String end;
                try {
                    InputStream stream = (InputStream) call(tikaGet, null, tikaSpy);
                    call(detectMethod, mimeTypes, stream, metadataClass.getConstructor().newInstance());
                    byte[] buffer = new byte[4096];
                    while (stream.read(buffer, 0, buffer.length) >= 0) {
                        // drain
                    }
                    end = "-1";
                } catch (Throwable failure) {
                    // TikaInputStream tags the zip stream's exception; the cause is what was thrown.
                    Throwable cause = failure.getClass().getName().equals("org.apache.tika.io.TaggedIOException")
                        && failure.getCause() != null ? failure.getCause() : failure;
                    end = thrown(cause);
                }
                spy.reported = tikaSpy.reported;
                for (String read : reads) {
                    trace.add(read);
                }
                trace.add("T" + tikaSpy.delivered + "," + end + "@" + source.position
                    + (source.pastEnd && !pastBefore ? "!" : ""));
                return false;
            }
            case 'a' -> {
                spy.plain = true;
                try {
                    InputStream stream = (InputStream) call(tikaGet, null, spy);
                    runScript(stream, script, trace);
                } catch (Throwable failure) {
                    trace.add("G" + thrown(failure));
                }
                return true;
            }
            default -> throw new IllegalArgumentException("unknown action " + action);
        }
    }

    /**
     * The ops of SCRIPT on the entry's TikaInputStream. Tokens: D / D!;
     * F<read> / F! then z / z!; A<n>; M; R<read> / R!; Z / Z!; K<skipped> / K!;
     * S<available>,<read or !>,<z or z!>,<skipped or ! or ->.
     */
    static void runScript(InputStream stream, String script, Trace trace) throws Throwable {
        for (String op : script.split(",")) {
            if (op.isEmpty()) {
                continue;
            }
            char kind = op.charAt(0);
            String argument = op.substring(1);
            switch (kind) {
                case 'D' -> {
                    try {
                        call(detectMethod, mimeTypes, stream, metadataClass.getConstructor().newInstance());
                        trace.add("D");
                    } catch (IOException failure) {
                        trace.add("D!");
                    }
                }
                case 'F' -> {
                    stream.mark(524288);
                    try {
                        trace.add("F" + stream.read(new byte[524288], 0, 524288));
                    } catch (IOException failure) {
                        trace.add("F!");
                    }
                    trace.add(reset(stream, "z"));
                }
                case 'A' -> trace.add("A" + stream.available());
                case 'M' -> {
                    stream.mark(Integer.parseInt(argument));
                    trace.add("M");
                }
                case 'R' -> {
                    int length = Integer.parseInt(argument);
                    try {
                        trace.add("R" + stream.read(new byte[length], 0, length));
                    } catch (IOException failure) {
                        trace.add("R!");
                    }
                }
                case 'Z' -> trace.add(reset(stream, "Z"));
                case 'K' -> {
                    try {
                        trace.add("K" + stream.skip(Long.parseLong(argument)));
                    } catch (IOException failure) {
                        trace.add("K!");
                    }
                }
                case 'S' -> {
                    String[] parts = argument.split("\\.");
                    int maximum = Integer.parseInt(parts[0]);
                    int percent = Integer.parseInt(parts[1]);
                    int available = stream.available();
                    int size = Math.min(maximum, available);
                    stream.mark(size);
                    String read;
                    int count = 0;
                    try {
                        count = stream.read(new byte[size], 0, size);
                        read = Integer.toString(count);
                    } catch (IOException failure) {
                        read = "!";
                    }
                    String reset = reset(stream, "z");
                    String skip = "-";
                    if (count > 0 && percent > 0 && reset.equals("z")) {
                        try {
                            skip = Long.toString(stream.skip((long) count * percent / 100));
                        } catch (IOException failure) {
                            skip = "!";
                        }
                    }
                    trace.add("S" + available + "," + read + "," + reset + "," + skip);
                }
                default -> throw new IllegalArgumentException("unknown op " + op);
            }
        }
    }

    static String reset(InputStream stream, String token) {
        try {
            stream.reset();
            return token;
        } catch (IOException failure) {
            return token + "!";
        }
    }

    // ------------------------------------------------------------ archives

    static final int STORED = 0;
    static final int DEFLATED = 8;

    /** One entry as written: what its header claims and what follows it. */
    static final class Spec {
        String name = "e";
        int method = DEFLATED;
        byte[] data = new byte[0];
        int level = 6;
        /** 0 none, 1 descriptor with signature, 2 without. */
        int descriptor;
        boolean badCrc;
        boolean badSize;
    }

    static byte[] archive(List<Spec> specs, boolean central) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Spec spec : specs) {
            byte[] stored = spec.method == STORED ? spec.data : deflate(spec.data, spec.level);
            CRC32 crc = new CRC32();
            crc.update(spec.data);
            long crcValue = crc.getValue() ^ (spec.badCrc ? 0x10L : 0);
            long size = spec.data.length + (spec.badSize ? 1 : 0);
            boolean described = spec.descriptor != 0;
            byte[] name = spec.name.getBytes(StandardCharsets.UTF_8);
            int32(out, 0x04034b50);
            int16(out, 20);
            int16(out, described ? 8 : 0);
            int16(out, spec.method);
            int16(out, 0);
            int16(out, 0x21);
            int32(out, described ? 0 : crcValue);
            int32(out, described ? 0 : stored.length);
            int32(out, described ? 0 : size);
            int16(out, name.length);
            int16(out, 0);
            out.writeBytes(name);
            out.writeBytes(stored);
            if (described) {
                if (spec.descriptor == 1) {
                    int32(out, 0x08074b50);
                }
                int32(out, crcValue);
                int32(out, stored.length);
                int32(out, size);
            }
        }
        if (central) {
            int32(out, 0x02014b50);
            out.writeBytes(new byte[42]);
        }
        return out.toByteArray();
    }

    static byte[] deflate(byte[] data, int level) {
        Deflater deflater = new Deflater(level, true);
        deflater.setInput(data);
        deflater.finish();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buffer = new byte[65536];
        while (!deflater.finished()) {
            out.write(buffer, 0, deflater.deflate(buffer));
        }
        deflater.end();
        return out.toByteArray();
    }

    static void int16(ByteArrayOutputStream out, int value) {
        out.write(value & 0xff);
        out.write((value >>> 8) & 0xff);
    }

    static void int32(ByteArrayOutputStream out, long value) {
        for (int shift = 0; shift < 32; shift += 8) {
            out.write((int) (value >>> shift) & 0xff);
        }
    }

    static void int64(ByteArrayOutputStream out, long value) {
        for (int shift = 0; shift < 64; shift += 8) {
            out.write((int) (value >>> shift) & 0xff);
        }
    }

    static final String[] WORDS = {
        "content", "zip", "entry", "日本語", "Überprüfung", "the", "a", "office:text",
        "draw:frame", "été", "😀", "xlink:href",
    };

    static byte[] text(int length, SplittableRandom random) {
        StringBuilder text = new StringBuilder();
        while (text.length() < length) {
            text.append(WORDS[random.nextInt(WORDS.length)]).append(random.nextInt(9) == 0 ? "\n" : " ");
        }
        byte[] bytes = text.toString().getBytes(StandardCharsets.UTF_8);
        return java.util.Arrays.copyOf(bytes, length);
    }

    static byte[] xml(int length, SplittableRandom random) {
        StringBuilder text = new StringBuilder("<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document"
            + " xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\">");
        while (text.length() < length) {
            text.append("<office:p n=\"").append(random.nextInt(1000)).append("\">")
                .append(WORDS[random.nextInt(WORDS.length)]).append("</office:p>");
        }
        text.append("</office:document>");
        byte[] bytes = text.toString().getBytes(StandardCharsets.UTF_8);
        return random.nextInt(3) == 0 ? java.util.Arrays.copyOf(bytes, Math.min(length, bytes.length)) : bytes;
    }

    static byte[] noise(int length, SplittableRandom random) {
        byte[] bytes = new byte[length];
        random.nextBytes(bytes);
        return bytes;
    }

    static byte[] content(int kind, int length, SplittableRandom random) {
        return switch (kind) {
            case 0 -> text(length, random);
            case 1 -> xml(length, random);
            case 2 -> noise(length, random);
            default -> new byte[length];
        };
    }

    static String input(byte[] data, String runs, String sparse) {
        return Vectors.hex(data) + "|" + runs + "|" + sparse;
    }

    /** Every run of RUNS over a fresh stream on the archive, joined by '#'. */
    static String runs(byte[] data, String runs, long sparseAt, long sparseLength) {
        StringBuilder trace = new StringBuilder();
        for (String run : runs.split("/", -1)) {
            int colon = run.indexOf(':');
            if (trace.length() > 0) {
                trace.append("#;");
            }
            trace.append(run(data, run.substring(0, colon), sparseAt, sparseLength, run.substring(colon + 1)));
        }
        return trace.toString();
    }

    static void emit(Vectors vectors, String id, byte[] data, String runs) {
        vectors.run(id, input(data, runs, "-"), () -> runs(data, runs, 0, 0));
    }

    // ------------------------------------------------------- hand-picked

    static final int[] SIZES = {0, 1, 511, 512, 513, 4095, 4096, 4097, 8191, 8192, 8193, 65535, 65537, 100000};
    static final String ANPA = "D,F,S8192.50,S8192.0,S524288.30,S8192.100,S8192.50,S8192.50";
    static final String CONSUMERS = "mm:/tm:/xm:/dm:/nm:/a:" + ANPA;

    static void callers(Vectors vectors) {
        SplittableRandom random = new SplittableRandom(6);
        String[] kinds = {"text", "xml", "noise", "zeros"};
        String[] methods = {"stored", "deflated", "described", "bare"};
        for (int kind = 0; kind < kinds.length; kind++) {
            for (int size : SIZES) {
                if (kind == 2 && size > 8193) {
                    continue;
                }
                byte[] data = content(kind, size, random);
                for (int method = 0; method < methods.length; method++) {
                    List<Spec> specs = twoEntries(data, method, random);
                    String id = "callers/" + kinds[kind] + "/" + size + "/" + methods[method];
                    emit(vectors, id, archive(specs, true), CONSUMERS);
                }
            }
        }
        // Damaged entries: each consumer meets the failure, then the next getNextEntry.
        for (int size : new int[] {0, 100, 8192, 70000}) {
            for (int method = 0; method < methods.length; method++) {
                for (String damage : new String[] {"crc", "size"}) {
                    List<Spec> specs = twoEntries(content(0, size, random), method, random);
                    specs.get(0).badCrc = damage.equals("crc");
                    specs.get(0).badSize = damage.equals("size");
                    String id = "damaged/" + damage + "/" + size + "/" + methods[method];
                    emit(vectors, id, archive(specs, true), CONSUMERS);
                }
            }
        }
        // Truncation: the source ends inside the first entry, its descriptor, or the next header.
        for (int method = 0; method < methods.length; method++) {
            List<Spec> specs = twoEntries(content(1, 3000, random), method, random);
            byte[] whole = archive(specs, true);
            for (int cut = 0; cut <= whole.length; cut += Math.max(1, whole.length / 60)) {
                byte[] data = java.util.Arrays.copyOf(whole, cut);
                emit(vectors, "truncated/" + methods[method] + "/" + cut, data, CONSUMERS);
            }
        }
        // Mark/reset/skip grids on the Tika stream over each fill pattern.
        String grid = String.join("/",
            "a:D,F", "a:D,F,A,M100,R50,R50,R50,Z,R200", "a:M8192,R8192,R1,Z,R8193", "a:M10,R5000,Z",
            "a:K100000,A,R10,A", "a:D,K65536,R1,K1000000,A", "a:M65536,R65536,R65536,Z,K70000",
            "a:A,R1,A,R8191,A,R1,A", "a:S524288.100,S524288.100", "a:D,F,S8192.0,S8192.0,S8192.0", "a:F,F,F",
            "a:Z", "a:M0,R1,Z", "a:" + ANPA);
        for (int size : new int[] {0, 1, 600, 8192, 8193, 65536, 65537, 100000, 524288, 600000}) {
            for (int method = 0; method < methods.length; method++) {
                for (boolean damaged : new boolean[] {false, true}) {
                    int kind = size > 100000 ? 3 : 1;
                    List<Spec> specs = twoEntries(content(kind, size, random), method, random);
                    specs.get(0).badCrc = damaged;
                    String id = "scripts/" + size + "/" + methods[method] + (damaged ? "/crc" : "");
                    emit(vectors, id, archive(specs, true), grid);
                }
            }
        }
    }

    /** The entry under test, then a small STORED one. */
    static List<Spec> twoEntries(byte[] data, int method, SplittableRandom random) {
        Spec first = new Spec();
        first.name = "content.xml";
        first.data = data;
        first.method = method == 0 ? STORED : DEFLATED;
        first.descriptor = method == 2 ? 1 : method == 3 ? 2 : 0;
        first.level = 1 + random.nextInt(9);
        Spec second = new Spec();
        second.name = "mimetype";
        second.method = STORED;
        second.data = "application/vnd.oasis.opendocument.text".getBytes(StandardCharsets.US_ASCII);
        List<Spec> specs = new ArrayList<>();
        specs.add(first);
        specs.add(second);
        return specs;
    }

    // -------------------------------------------------------------- fuzz

    static void callersFuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            int entries = 1 + random.nextInt(4);
            List<Spec> specs = new ArrayList<>();
            for (int entry = 0; entry < entries; entry++) {
                Spec spec = new Spec();
                spec.name = "e" + entry + (random.nextBoolean() ? ".xml" : "");
                int roll = random.nextInt(100);
                int size = roll < 50 ? random.nextInt(600) : roll < 85 ? random.nextInt(600, 8000)
                    : roll < 98 ? random.nextInt(8000, 70000) : random.nextInt(70000, 140000);
                int kind = random.nextInt(4);
                if (kind == 2) {
                    size = Math.min(size, 2000);
                }
                spec.data = content(kind, size, random);
                spec.method = random.nextInt(3) == 0 ? STORED : DEFLATED;
                spec.level = random.nextInt(10);
                spec.descriptor = spec.method == DEFLATED && random.nextInt(3) == 0 ? 1 + random.nextInt(2) : 0;
                spec.badCrc = random.nextInt(12) == 0;
                spec.badSize = random.nextInt(20) == 0;
                specs.add(spec);
            }
            byte[] data = archive(specs, random.nextBoolean());
            if (random.nextInt(5) == 0) {
                data = java.util.Arrays.copyOf(data, random.nextInt(data.length + 1));
            }
            StringBuilder runs = new StringBuilder();
            int count2 = 1 + random.nextInt(3);
            for (int run = 0; run < count2; run++) {
                if (run > 0) {
                    runs.append('/');
                }
                StringBuilder actions = new StringBuilder();
                String script = "";
                for (int entry = 0; entry < entries; entry++) {
                    char action = "nmtxd".charAt(random.nextInt(5));
                    if (random.nextInt(3) == 0) {
                        action = 'a';
                        script = randomScript(random);
                        actions.append(action);
                        break;
                    }
                    actions.append(action);
                }
                runs.append(actions).append(':').append(script);
            }
            emit(vectors, "callers-fuzz/" + index, data, runs.toString());
        }
    }

    static String randomScript(SplittableRandom random) {
        StringBuilder script = new StringBuilder(random.nextBoolean() ? "D,F" : "D");
        int ops = random.nextInt(12);
        for (int op = 0; op < ops; op++) {
            script.append(',');
            int size = random.nextInt(4) == 0 ? random.nextInt(70000) : random.nextInt(9000);
            switch (random.nextInt(8)) {
                case 0 -> script.append('A');
                case 1 -> script.append('M').append(size);
                case 2 -> script.append('R').append(size);
                case 3 -> script.append('Z');
                case 4 -> script.append('K').append(size);
                default -> script.append('S').append(random.nextBoolean() ? 8192 : 524288).append('.')
                    .append(random.nextInt(4) == 0 ? 0 : random.nextInt(101));
            }
        }
        return script.toString();
    }

    // ----------------------------------------------------- past 4 GiB

    static final long HUGE = 0x1_0000_0000L + 1000;

    static void large(Vectors vectors) throws IOException {
        byte[] deflated = deflateZeros(HUGE);
        long crc = crcZeros(HUGE);
        byte[] mimetype = "application/vnd.oasis.opendocument.text".getBytes(StandardCharsets.US_ASCII);
        // DEFLATED with a data descriptor: past 4 GiB of output Java reads the 24-byte form.
        for (int signature = 0; signature < 2; signature++) {
            for (String damage : new String[] {"", "size", "csize", "crc", "short-form"}) {
                ByteArrayOutputStream out = new ByteArrayOutputStream();
                header(out, DEFLATED, 8, 0, 0, 0, "big", null);
                out.writeBytes(deflated);
                if (signature == 1) {
                    int32(out, 0x08074b50);
                }
                int32(out, crc ^ (damage.equals("crc") ? 1 : 0));
                if (damage.equals("short-form")) {
                    int32(out, deflated.length);
                    int32(out, HUGE);
                } else {
                    int64(out, deflated.length + (damage.equals("csize") ? 1 : 0));
                    int64(out, HUGE + (damage.equals("size") ? 1 : 0));
                }
                header(out, STORED, 0, crc32(mimetype), mimetype.length, mimetype.length, "mimetype", null);
                out.writeBytes(mimetype);
                byte[] data = out.toByteArray();
                String name = "large/deflated-descriptor" + (signature == 1 ? "-signed" : "")
                    + (damage.isEmpty() ? "" : "/" + damage);
                largeCase(vectors, name, data, "dd:/nd:", 0, 0);
            }
        }
        // DEFLATED with its sizes in a ZIP64 extra field.
        for (String damage : new String[] {"", "size", "csize"}) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            ByteArrayOutputStream extra = new ByteArrayOutputStream();
            int16(extra, 1);
            int16(extra, 16);
            int64(extra, HUGE + (damage.equals("size") ? 1 : 0));
            int64(extra, deflated.length + (damage.equals("csize") ? 1 : 0));
            header(out, DEFLATED, 0, crc, 0xFFFFFFFFL, 0xFFFFFFFFL, "big", extra.toByteArray());
            out.writeBytes(deflated);
            header(out, STORED, 0, crc32(mimetype), mimetype.length, mimetype.length, "mimetype", null);
            out.writeBytes(mimetype);
            byte[] data = out.toByteArray();
            String name = "large/deflated-zip64-extra" + (damage.isEmpty() ? "" : "/" + damage);
            largeCase(vectors, name, data, "dd:", 0, 0);
        }
        // STORED past 4 GiB: the zeros come from the sparse source.
        for (String damage : new String[] {"", "crc", "short"}) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            ByteArrayOutputStream extra = new ByteArrayOutputStream();
            int16(extra, 1);
            int16(extra, 16);
            int64(extra, HUGE);
            int64(extra, HUGE);
            header(out, STORED, 0, crc ^ (damage.equals("crc") ? 1 : 0), 0xFFFFFFFFL, 0xFFFFFFFFL, "big",
                extra.toByteArray());
            long at = out.size();
            long run = damage.equals("short") ? HUGE - 7 : HUGE;
            header(out, STORED, 0, crc32(mimetype), mimetype.length, mimetype.length, "mimetype", null);
            out.writeBytes(mimetype);
            byte[] data = out.toByteArray();
            String name = "large/stored-zip64-extra" + (damage.isEmpty() ? "" : "/" + damage);
            largeCase(vectors, name, data, "dd:/nd:", at, run);
        }
    }

    static void largeCase(Vectors vectors, String name, byte[] data, String runs, long at, long run) {
        String sparse = run == 0 ? "-" : at + "," + run;
        vectors.run(name, input(data, runs, sparse), () -> runs(data, runs, at, run));
    }

    static void header(ByteArrayOutputStream out, int method, int flags, long crc, long csize, long size,
                       String name, byte[] extra) {
        byte[] bytes = name.getBytes(StandardCharsets.UTF_8);
        int32(out, 0x04034b50);
        int16(out, 45);
        int16(out, flags);
        int16(out, method);
        int16(out, 0);
        int16(out, 0x21);
        int32(out, crc);
        int32(out, csize);
        int32(out, size);
        int16(out, bytes.length);
        int16(out, extra == null ? 0 : extra.length);
        out.writeBytes(bytes);
        if (extra != null) {
            out.writeBytes(extra);
        }
    }

    static long crc32(byte[] bytes) {
        CRC32 crc = new CRC32();
        crc.update(bytes);
        return crc.getValue();
    }

    static byte[] deflateZeros(long length) {
        Deflater deflater = new Deflater(1, true);
        byte[] zeros = new byte[1 << 20];
        byte[] buffer = new byte[1 << 16];
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        long left = length;
        while (left > 0) {
            int chunk = (int) Math.min(zeros.length, left);
            deflater.setInput(zeros, 0, chunk);
            left -= chunk;
            while (!deflater.needsInput()) {
                out.write(buffer, 0, deflater.deflate(buffer));
            }
        }
        deflater.finish();
        while (!deflater.finished()) {
            out.write(buffer, 0, deflater.deflate(buffer));
        }
        deflater.end();
        return out.toByteArray();
    }

    static long crcZeros(long length) {
        CRC32 crc = new CRC32();
        byte[] zeros = new byte[1 << 20];
        long left = length;
        while (left > 0) {
            int chunk = (int) Math.min(zeros.length, left);
            crc.update(zeros, 0, chunk);
            left -= chunk;
        }
        return crc.getValue();
    }

    // ------------------------------------------------------ harness TSV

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

        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
