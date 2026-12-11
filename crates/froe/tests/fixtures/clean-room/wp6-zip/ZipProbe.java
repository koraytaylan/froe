// WP6 probe: java.util.zip as froe uses it (docs/clean-room/spec-java-zip.md):
// ZipInputStream over a recording source, Inflater and Deflater call by call,
// BufferedInputStream over a scripted source, and ZIP entry-name decoding.
//
// Public API only (process.md §2.1.5): ZipInputStream, ZipEntry, Inflater,
// Deflater, CRC32, BufferedInputStream and a recording InputStream subclass.
//
//   java ZipProbe.java zip                       hand-built archives, truncations
//   java ZipProbe.java zip-fuzz SEED COUNT       seeded random archives
//   java ZipProbe.java names                     entry-name decoding sweep
//   java ZipProbe.java inflater                  hand-picked inflater call sequences
//   java ZipProbe.java inflater-fuzz SEED COUNT  seeded random streams and chunkings
//   java ZipProbe.java deflater                  hand-picked deflater scripts
//   java ZipProbe.java deflater-fuzz SEED COUNT  seeded random deflater scripts
//   java ZipProbe.java buffered                  hand-picked BufferedInputStream scripts
//   java ZipProbe.java buffered-fuzz SEED COUNT  seeded random BufferedInputStream scripts
//
// Columns (harness.md §3). Every result is a trace of ';'-separated tokens;
// runs of one repeated token are written TOKEN*COUNT. Past 300 such tokens
// the rest are hashed: the trace ends HCOUNT,CRC (CRC-32 of their text).
// Exceptions inside a trace are !CLASS (null message) or !CLASS:MESSAGE.
//
// zip, zip-fuzz, names: input = ARCHIVE_HEX/READ_SIZES/MASK. The archive is
//   read by `new ZipInputStream(source)` where source is a byte-array stream
//   logging each call: sLEN:RET for read(b, off, LEN), b:RET for read(),
//   kN:RET for skip(N), a:RET for available(). Trace tokens: vN available()
//   of the zip stream; E<name utf-8 hex>,METHOD,SIZE,CSIZE,CRC for an entry;
//   END for null; rN for a read's count, r-1,CRC at the end of an entry's
//   data (CRC-32 of all its delivered bytes), rNaV for any other read
//   (V: available() after it); an exception in a read is followed by @CRC
//   of the bytes delivered before it. Every END and exception is followed
//   by vN. Entries are read with
//   the READ_SIZES (comma list, cycled) when bit (index mod 64) of MASK
//   (hex) is set, else skipped. After 3 exceptions the trace stops. The
//   final token is P<source position>.
// inflater, inflater-fuzz: input = STREAM_HEX/NOWRAP/IN_SIZES/OUT_SIZES/RESETS.
//   Tokens: I<n> setInput of the next n bytes; per inflate call
//   COUNT/REMAINING/BYTES_READ/BYTES_WRITTEN/FLAGS (f finished, n
//   needsInput, d needsDictionary) or X<message>/REMAINING/READ/WRITTEN;
//   E when the input is used up; R for reset(); A<adler hex>; C<crc of
//   output>.
// deflater, deflater-fuzz: input = INPUT_HEX/SCRIPT (script tokens joined by
//   ' '): nL,S,W new Deflater(L, W==1) then setStrategy(S) unless S is -1;
//   iA-B setInput(input, A, B-A); lL setLevel; sS setStrategy; f finish; r
//   reset; dLEN,FLUSH one deflate call; DLEN,FLUSH calls until needsInput and
//   a call returns less than LEN, or finished; FLEN calls until finished.
//   Tokens: per d call COUNT/READ/WRITTEN/FLAGS (f finished, n needsInput);
//   per loop D/F CALLS/TOTAL/READ/WRITTEN/FLAGS; exceptions; finally O<hex>
//   of all output (or O<len>,<crc> past 256 bytes).
// buffered, buffered-fuzz: input = LENGTH/SOURCE/BUFFER/OPS. SOURCE is
//   MODE,AVAIL,THROW,LIST: MODE c (each read returns at most the next LIST
//   entry, cycled) or f (LIST holds boundaries: a read stops at the next
//   boundary past its start); AVAIL r (bytes left), z (always 0), o (1 until
//   a read returned -1, then 0), w (always 1); THROW 1: a read at the end
//   throws IOException("end") instead of returning -1. Data byte i is
//   (i * 31 + 7) mod 256. OPS (' '-joined): rN read(new byte[N]) -> rRET[,CRC];
//   b read() -> bRET; mN mark(N); R reset() -> R or exception; kN skip(N) ->
//   kRET; a available() -> aRET. Source calls are logged as for zip.
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedInputStream;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.SplittableRandom;
import java.util.zip.CRC32;
import java.util.zip.DataFormatException;
import java.util.zip.Deflater;
import java.util.zip.Inflater;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

public class ZipProbe {
    public static void main(String[] arguments) throws IOException {
        String mode = arguments.length > 0 ? arguments[0] : "";
        try (Vectors vectors = new Vectors("ZipProbe")) {
            if (arguments.length == 3) {
                long seed = Long.parseLong(arguments[1]);
                int count = Integer.parseInt(arguments[2]);
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", mode + "/SplittableRandom");
                SplittableRandom random = new SplittableRandom(seed);
                switch (mode) {
                    case "zip-fuzz" -> zipFuzz(vectors, random, count);
                    case "inflater-fuzz" -> inflaterFuzz(vectors, random, count);
                    case "deflater-fuzz" -> deflaterFuzz(vectors, random, count);
                    case "buffered-fuzz" -> bufferedFuzz(vectors, random, count);
                    default -> throw new IllegalArgumentException("unknown mode " + mode);
                }
            } else {
                switch (mode) {
                    case "zip" -> zipHandPicked(vectors);
                    case "names" -> names(vectors);
                    case "inflater" -> inflaterHandPicked(vectors);
                    case "deflater" -> deflaterHandPicked(vectors);
                    case "buffered" -> bufferedHandPicked(vectors);
                    default -> throw new IllegalArgumentException("unknown mode " + mode);
                }
            }
        }
    }

    // ---- traces ----

    /**
     * Joins tokens, folding runs of one token into TOKEN*COUNT. Past the
     * first LIMIT (folded) tokens the rest are only hashed: the trace ends
     * with HCOUNT,CRC, the CRC-32 of their text (each with its ';').
     */
    static final class Trace {
        static final int LIMIT = 300;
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
        String message = thrown.getMessage();
        return "!" + thrown.getClass().getName() + (message == null ? "" : ":" + message);
    }

    static String crc(byte[] bytes, int length) {
        CRC32 crc = new CRC32();
        crc.update(bytes, 0, length);
        return Long.toHexString(crc.getValue());
    }

    static int[] ints(String list) {
        return Arrays.stream(list.split(",")).mapToInt(Integer::parseInt).toArray();
    }

    static String list(int[] values) {
        StringBuilder text = new StringBuilder();
        for (int value : values) {
            if (text.length() > 0) {
                text.append(',');
            }
            text.append(value);
        }
        return text.toString();
    }

    static byte[] unhex(String hex) {
        byte[] bytes = new byte[hex.length() / 2];
        for (int index = 0; index < bytes.length; index++) {
            bytes[index] = (byte) Integer.parseInt(hex.substring(2 * index, 2 * index + 2), 16);
        }
        return bytes;
    }

    /**
     * A byte-array stream that logs every call. Optionally scripted: reads
     * capped by a cycled chunk list or by boundaries, a chosen available()
     * answer, and a throw at the end.
     */
    static final class Source extends InputStream {
        final byte[] data;
        final Trace trace;
        int position;
        char mode = 'c';
        int[] list;
        int listIndex;
        char available = 'r';
        boolean throwAtEnd;
        boolean endSeen;

        Source(byte[] data, Trace trace) {
            this.data = data;
            this.trace = trace;
        }

        private int cap(int length) {
            int left = data.length - position;
            int count = Math.min(length, left);
            if (list != null && list.length > 0) {
                if (mode == 'c') {
                    count = Math.min(count, list[listIndex++ % list.length]);
                } else {
                    int boundary = data.length;
                    for (int value : list) {
                        if (value > position && value < boundary) {
                            boundary = value;
                        }
                    }
                    count = Math.min(count, boundary - position);
                }
            }
            return count;
        }

        @Override
        public int read() throws IOException {
            int result;
            if (position >= data.length) {
                if (throwAtEnd) {
                    trace.add("b:!");
                    throw new IOException("end");
                }
                endSeen = true;
                result = -1;
            } else {
                result = data[position++] & 0xff;
            }
            trace.add("b:" + result);
            return result;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) throws IOException {
            int result;
            if (length == 0) {
                result = 0;
            } else if (position >= data.length) {
                if (throwAtEnd) {
                    trace.add("s" + length + ":!");
                    throw new IOException("end");
                }
                endSeen = true;
                result = -1;
            } else {
                int count = Math.max(1, cap(length));
                System.arraycopy(data, position, buffer, offset, count);
                position += count;
                result = count;
            }
            trace.add("s" + length + ":" + result);
            return result;
        }

        @Override
        public long skip(long count) {
            long skipped = Math.max(0, Math.min(count, data.length - position));
            position += (int) skipped;
            trace.add("k" + count + ":" + skipped);
            return skipped;
        }

        @Override
        public int available() {
            int result = switch (available) {
                case 'z' -> 0;
                case 'o' -> endSeen ? 0 : 1;
                case 'w' -> 1;
                default -> data.length - position;
            };
            trace.add("a:" + result);
            return result;
        }
    }

    // ---- ZipInputStream ----

    static String zipTrace(byte[] archive, int[] sizes, long mask) {
        Trace trace = new Trace();
        Source source = new Source(archive, trace);
        ZipInputStream zip = new ZipInputStream(source);
        int errors = 0;
        int sizeIndex = 0;
        int entryIndex = 0;
        int steps = 0;
        try {
            trace.add("v" + zip.available());
        } catch (Throwable failure) {
            trace.add(thrown(failure));
        }
        outer:
        while (steps++ < 200000) {
            ZipEntry entry;
            try {
                entry = zip.getNextEntry();
            } catch (Throwable failure) {
                trace.add(thrown(failure));
                trace.add("v" + available(zip));
                if (++errors >= 3) {
                    break;
                }
                continue;
            }
            if (entry == null) {
                trace.add("END");
                trace.add("v" + available(zip));
                break;
            }
            trace.add("E" + Vectors.hex(entry.getName().getBytes(StandardCharsets.UTF_8)) + ","
                + entry.getMethod() + "," + entry.getSize() + "," + entry.getCompressedSize() + ","
                + (entry.getCrc() == -1 ? "-1" : Long.toHexString(entry.getCrc())));
            trace.add("v" + available(zip));
            boolean read = ((mask >>> (entryIndex & 63)) & 1) != 0;
            entryIndex++;
            if (!read) {
                continue;
            }
            CRC32 crc = new CRC32();
            while (steps++ < 200000) {
                int length = sizes[sizeIndex++ % sizes.length];
                byte[] buffer = new byte[length];
                int count;
                try {
                    count = zip.read(buffer, 0, length);
                } catch (Throwable failure) {
                    trace.add(thrown(failure) + "@" + Long.toHexString(crc.getValue()));
                    trace.add("v" + available(zip));
                    if (++errors >= 3) {
                        break outer;
                    }
                    continue outer;
                }
                if (count == -1) {
                    trace.add("r-1," + Long.toHexString(crc.getValue()));
                    trace.add("v" + available(zip));
                    break;
                }
                crc.update(buffer, 0, count);
                trace.add("r" + count + "a" + available(zip));
            }
        }
        trace.add("P" + source.position);
        return trace.toString();
    }

    static String available(ZipInputStream zip) {
        try {
            return Integer.toString(zip.available());
        } catch (Throwable failure) {
            return thrown(failure);
        }
    }

    static void zipCase(Vectors vectors, String id, byte[] archive, int[] sizes, long mask) {
        String input = Vectors.hex(archive) + "/" + list(sizes) + "/" + Long.toHexString(mask);
        vectors.run(id, input, () -> zipTrace(archive, sizes, mask));
    }

    /** One local entry as the generators lay it out. */
    static final class Entry {
        byte[] name = "a.txt".getBytes(StandardCharsets.UTF_8);
        int flags;
        int method = 8;
        byte[] data = new byte[0];
        int level = 6;
        byte[] extra = new byte[0];
        Long crc;
        Long size;
        Long compressedSize;
        int descriptor; // 0 none, 1 with signature, 2 without, 3 zip64 with signature
        Long descriptorCrc;
        Long descriptorSize;
        Long descriptorCompressedSize;
        byte[] trailing = new byte[0];
        byte[] payload; // overrides the compressed data
    }

    static byte[] deflateRaw(byte[] data, int level) {
        Deflater deflater = new Deflater(level, true);
        deflater.setInput(data);
        deflater.finish();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buffer = new byte[4096];
        while (!deflater.finished()) {
            int count = deflater.deflate(buffer);
            out.write(buffer, 0, count);
        }
        deflater.end();
        return out.toByteArray();
    }

    static void le(ByteArrayOutputStream out, long value, int bytes) {
        for (int index = 0; index < bytes; index++) {
            out.write((int) (value >>> (8 * index)) & 0xff);
        }
    }

    static byte[] build(List<Entry> entries, boolean central) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Entry entry : entries) {
            byte[] payload = entry.payload != null ? entry.payload
                : entry.method == 8 ? deflateRaw(entry.data, entry.level) : entry.data;
            CRC32 crc = new CRC32();
            crc.update(entry.data);
            long realCrc = crc.getValue();
            boolean ext = (entry.flags & 8) != 0;
            le(out, 0x04034b50L, 4);
            le(out, 20, 2);
            le(out, entry.flags, 2);
            le(out, entry.method, 2);
            le(out, 0, 4);
            le(out, entry.crc != null ? entry.crc : ext ? 0 : realCrc, 4);
            le(out, entry.compressedSize != null ? entry.compressedSize : ext ? 0 : payload.length, 4);
            le(out, entry.size != null ? entry.size : ext ? 0 : entry.data.length, 4);
            le(out, entry.name.length, 2);
            le(out, entry.extra.length, 2);
            out.writeBytes(entry.name);
            out.writeBytes(entry.extra);
            out.writeBytes(payload);
            if (entry.descriptor != 0) {
                if (entry.descriptor != 2) {
                    le(out, 0x08074b50L, 4);
                }
                le(out, entry.descriptorCrc != null ? entry.descriptorCrc : realCrc, 4);
                int width = entry.descriptor == 3 ? 8 : 4;
                le(out, entry.descriptorCompressedSize != null ? entry.descriptorCompressedSize : payload.length, width);
                le(out, entry.descriptorSize != null ? entry.descriptorSize : entry.data.length, width);
            }
            out.writeBytes(entry.trailing);
        }
        if (central) {
            le(out, 0x02014b50L, 4);
            out.writeBytes(new byte[42]);
            le(out, 0x06054b50L, 4);
            out.writeBytes(new byte[18]);
        }
        return out.toByteArray();
    }

    static byte[] text(int length, long seed) {
        SplittableRandom random = new SplittableRandom(seed);
        String[] words = {"the", "zip", "entry", "content", "jcr:data", "Überprüfung", "日本語", "\n", "  "};
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        while (out.size() < length) {
            out.writeBytes(words[random.nextInt(words.length)].getBytes(StandardCharsets.UTF_8));
            out.write(' ');
        }
        return Arrays.copyOf(out.toByteArray(), length);
    }

    static byte[] noise(int length, long seed) {
        SplittableRandom random = new SplittableRandom(seed);
        byte[] bytes = new byte[length];
        random.nextBytes(bytes);
        return bytes;
    }

    static final int[][] READ_SIZES = {{512}, {1}, {7}, {8192}, {3, 1000}, {511, 513, 2}};

    static void zipHandPicked(Vectors vectors) {
        List<Object[]> archives = new ArrayList<>();
        // name, entries, central
        Entry stored = new Entry();
        stored.method = 0;
        stored.data = text(300, 1);
        Entry deflated = new Entry();
        deflated.name = "b/c.xml".getBytes(StandardCharsets.UTF_8);
        deflated.data = text(5000, 2);
        Entry described = new Entry();
        described.name = "described".getBytes(StandardCharsets.UTF_8);
        described.flags = 8;
        described.descriptor = 1;
        described.data = text(1200, 3);
        Entry bare = new Entry();
        bare.name = "bare".getBytes(StandardCharsets.UTF_8);
        bare.flags = 8;
        bare.descriptor = 2;
        bare.data = noise(700, 4);
        archives.add(new Object[] {"basic", List.of(stored, deflated, described, bare), true});
        archives.add(new Object[] {"stored-only", List.of(stored), true});
        archives.add(new Object[] {"deflated-only", List.of(deflated), false});
        archives.add(new Object[] {"described-only", List.of(described), true});
        archives.add(new Object[] {"bare-only", List.of(bare), true});

        Entry empty = new Entry();
        empty.name = "empty".getBytes(StandardCharsets.UTF_8);
        Entry emptyStored = new Entry();
        emptyStored.method = 0;
        emptyStored.name = "dir/".getBytes(StandardCharsets.UTF_8);
        Entry emptyDescribed = new Entry();
        emptyDescribed.flags = 8;
        emptyDescribed.descriptor = 1;
        archives.add(new Object[] {"empties", List.of(empty, emptyStored, emptyDescribed, stored), true});

        // Entries whose size is a multiple of common read sizes.
        Entry exact = new Entry();
        exact.name = "exact".getBytes(StandardCharsets.UTF_8);
        exact.data = noise(1024, 5);
        exact.level = 0;
        Entry exactText = new Entry();
        exactText.name = "exact-text".getBytes(StandardCharsets.UTF_8);
        exactText.data = text(8192, 6);
        Entry exactDescribed = new Entry();
        exactDescribed.flags = 8;
        exactDescribed.descriptor = 1;
        exactDescribed.data = text(512, 7);
        archives.add(new Object[] {"exact-multiples", List.of(exact, exactText, exactDescribed, exact, stored), true});

        Entry storedDescribed = new Entry();
        storedDescribed.method = 0;
        storedDescribed.flags = 8;
        storedDescribed.descriptor = 1;
        storedDescribed.data = text(20, 8);
        archives.add(new Object[] {"stored-with-descriptor", List.of(storedDescribed), true});

        Entry encrypted = new Entry();
        encrypted.flags = 1;
        encrypted.data = text(20, 9);
        archives.add(new Object[] {"encrypted", List.of(encrypted, stored), true});
        Entry encryptedBadName = new Entry();
        encryptedBadName.flags = 1;
        encryptedBadName.name = new byte[] {(byte) 0xff};
        archives.add(new Object[] {"encrypted-bad-name", List.of(encryptedBadName), true});
        Entry describedBadName = new Entry();
        describedBadName.flags = 8;
        describedBadName.method = 0;
        describedBadName.name = new byte[] {(byte) 0xc3};
        archives.add(new Object[] {"stored-descriptor-bad-name", List.of(describedBadName), true});

        Entry unknown = new Entry();
        unknown.method = 12;
        unknown.payload = noise(40, 10);
        unknown.data = new byte[0];
        archives.add(new Object[] {"unknown-method", List.of(unknown, stored), true});
        Entry unknownDescribed = new Entry();
        unknownDescribed.method = 14;
        unknownDescribed.flags = 8;
        unknownDescribed.payload = noise(40, 11);
        archives.add(new Object[] {"unknown-method-descriptor", List.of(unknownDescribed, stored), true});

        Entry badStoredCrc = new Entry();
        badStoredCrc.method = 0;
        badStoredCrc.data = text(1500, 12);
        badStoredCrc.crc = 0x12345678L;
        archives.add(new Object[] {"stored-bad-crc", List.of(badStoredCrc, stored), true});
        Entry badDeflatedCrc = new Entry();
        badDeflatedCrc.data = text(1500, 13);
        badDeflatedCrc.crc = 0xdeadbeefL;
        archives.add(new Object[] {"deflated-bad-crc", List.of(badDeflatedCrc, stored), true});
        Entry badSize = new Entry();
        badSize.data = text(1500, 14);
        badSize.size = 1499L;
        archives.add(new Object[] {"deflated-bad-size", List.of(badSize, stored), true});
        Entry badCompressedSize = new Entry();
        badCompressedSize.data = text(1500, 15);
        badCompressedSize.compressedSize = 3L;
        archives.add(new Object[] {"deflated-bad-csize", List.of(badCompressedSize, stored), true});
        Entry badStoredSize = new Entry();
        badStoredSize.method = 0;
        badStoredSize.data = text(100, 16);
        badStoredSize.size = 90L;
        archives.add(new Object[] {"stored-short-size", List.of(badStoredSize, stored), true});
        Entry longStoredSize = new Entry();
        longStoredSize.method = 0;
        longStoredSize.data = text(100, 17);
        longStoredSize.size = 5000L;
        archives.add(new Object[] {"stored-long-size", List.of(longStoredSize), true});
        Entry badDescriptorCrc = new Entry();
        badDescriptorCrc.flags = 8;
        badDescriptorCrc.descriptor = 1;
        badDescriptorCrc.data = text(900, 18);
        badDescriptorCrc.descriptorCrc = 7L;
        archives.add(new Object[] {"descriptor-bad-crc", List.of(badDescriptorCrc, stored), true});
        Entry badDescriptorSize = new Entry();
        badDescriptorSize.flags = 8;
        badDescriptorSize.descriptor = 2;
        badDescriptorSize.data = text(900, 19);
        badDescriptorSize.descriptorSize = 901L;
        archives.add(new Object[] {"descriptor-bad-size", List.of(badDescriptorSize, stored), true});
        Entry badDescriptorCompressed = new Entry();
        badDescriptorCompressed.flags = 8;
        badDescriptorCompressed.descriptor = 1;
        badDescriptorCompressed.data = text(900, 20);
        badDescriptorCompressed.descriptorCompressedSize = 1L;
        archives.add(new Object[] {"descriptor-bad-csize", List.of(badDescriptorCompressed, stored), true});
        Entry zip64Descriptor = new Entry();
        zip64Descriptor.flags = 8;
        zip64Descriptor.descriptor = 3;
        zip64Descriptor.data = text(900, 21);
        archives.add(new Object[] {"descriptor-zip64-small", List.of(zip64Descriptor, stored), true});
        Entry descriptorWithTrailing = new Entry();
        descriptorWithTrailing.flags = 8;
        descriptorWithTrailing.descriptor = 1;
        descriptorWithTrailing.data = text(100, 22);
        descriptorWithTrailing.trailing = noise(9, 23);
        archives.add(new Object[] {"descriptor-trailing-garbage", List.of(descriptorWithTrailing, stored), true});
        Entry deflatedTrailing = new Entry();
        deflatedTrailing.data = text(100, 24);
        deflatedTrailing.trailing = "PK\u0003\u0004".getBytes(StandardCharsets.ISO_8859_1);
        archives.add(new Object[] {"deflated-trailing-signature", List.of(deflatedTrailing), false});

        // ZIP64 extra fields.
        for (int variant = 0; variant < 10; variant++) {
            Entry zip64 = new Entry();
            zip64.method = variant % 2 == 0 ? 0 : 8;
            zip64.data = text(200, 30 + variant);
            byte[] payload = zip64.method == 8 ? deflateRaw(zip64.data, 6) : zip64.data;
            ByteArrayOutputStream extra = new ByteArrayOutputStream();
            switch (variant / 2) {
                case 0 -> { // well-formed
                    le(extra, 1, 2);
                    le(extra, 16, 2);
                    le(extra, zip64.data.length, 8);
                    le(extra, payload.length, 8);
                    zip64.size = 0xffffffffL;
                    zip64.compressedSize = 0xffffffffL;
                }
                case 1 -> { // only the size is flagged; a foreign record first
                    le(extra, 0x5455, 2);
                    le(extra, 5, 2);
                    extra.writeBytes(new byte[5]);
                    le(extra, 1, 2);
                    le(extra, 16, 2);
                    le(extra, zip64.data.length, 8);
                    le(extra, payload.length, 8);
                    zip64.size = 0xffffffffL;
                }
                case 2 -> { // record shorter than 16
                    le(extra, 1, 2);
                    le(extra, 8, 2);
                    le(extra, zip64.data.length, 8);
                    zip64.size = 0xffffffffL;
                    zip64.compressedSize = 0xffffffffL;
                }
                case 3 -> { // record overrunning the extra field
                    le(extra, 1, 2);
                    le(extra, 40, 2);
                    le(extra, zip64.data.length, 8);
                    le(extra, payload.length, 8);
                    zip64.size = 0xffffffffL;
                }
                default -> { // wrong values
                    le(extra, 1, 2);
                    le(extra, 16, 2);
                    le(extra, zip64.data.length + 1, 8);
                    le(extra, payload.length + 7, 8);
                    zip64.size = 0xffffffffL;
                    zip64.compressedSize = 0xffffffffL;
                }
            }
            zip64.extra = extra.toByteArray();
            archives.add(new Object[] {"zip64-extra-" + variant, List.of(zip64, stored), true});
        }
        Entry oddExtra = new Entry();
        oddExtra.data = text(50, 40);
        oddExtra.extra = new byte[] {1, 0, 2};
        oddExtra.size = 0xffffffffL;
        archives.add(new Object[] {"extra-three-bytes", List.of(oddExtra, stored), true});

        // Names.
        Entry utf8Name = new Entry();
        utf8Name.name = "Überprüfung/日本語/😀.txt".getBytes(StandardCharsets.UTF_8);
        utf8Name.flags = 0x800;
        utf8Name.data = text(10, 41);
        Entry latinName = new Entry();
        latinName.name = new byte[] {'a', (byte) 0xe9, 'b'};
        latinName.data = text(10, 42);
        archives.add(new Object[] {"names", List.of(utf8Name, latinName, stored), true});

        // Damaged deflate data.
        Entry damaged = new Entry();
        damaged.data = text(3000, 43);
        byte[] damagedPayload = deflateRaw(damaged.data, 6);
        damagedPayload[damagedPayload.length / 2] ^= 0x55;
        damaged.payload = damagedPayload;
        archives.add(new Object[] {"deflated-damaged", List.of(damaged, stored), true});
        Entry badBlock = new Entry();
        badBlock.payload = new byte[] {7, 0, 0, 0};
        archives.add(new Object[] {"deflated-bad-block-type", List.of(badBlock, stored), true});

        // Other leading bytes.
        archives.add(new Object[] {"nothing", List.of(), false});
        archives.add(new Object[] {"central-only", List.of(), true});

        for (Object[] archive : archives) {
            @SuppressWarnings("unchecked")
            List<Entry> entries = (List<Entry>) archive[1];
            byte[] bytes = build(entries, (Boolean) archive[2]);
            for (int[] sizes : READ_SIZES) {
                zipCase(vectors, "zip/" + archive[0] + "/" + list(sizes), bytes, sizes, -1L);
            }
            zipCase(vectors, "zip/" + archive[0] + "/skip-all", bytes, new int[] {512}, 0L);
            zipCase(vectors, "zip/" + archive[0] + "/skip-odd", bytes, new int[] {512}, 0x5555555555555555L);
        }

        // Raw byte inputs.
        String[] raw = {"", "50", "504b", "504b03", "504b0304", "504b0506", "504b0102", "00000000000000000000",
            "504b030414000000000000000000000000000000000000000000000000"};
        for (int index = 0; index < raw.length; index++) {
            zipCase(vectors, "zip/raw/" + index, unhex(raw[index]), new int[] {512}, -1L);
        }

        // Truncation at every byte and a damaged byte at every offset.
        byte[] basic = build(List.of(stored, described, bare), true);
        for (int cut = 0; cut <= basic.length; cut++) {
            byte[] truncated = Arrays.copyOf(basic, cut);
            zipCase(vectors, "zip/truncated/" + cut + "/512", truncated, new int[] {512}, -1L);
            zipCase(vectors, "zip/truncated/" + cut + "/7", truncated, new int[] {7}, -1L);
            zipCase(vectors, "zip/truncated/" + cut + "/skip", truncated, new int[] {512}, 0L);
        }
        byte[] small = build(List.of(storedSmall(), describedSmall(), deflatedSmall()), true);
        for (int offset = 0; offset < small.length; offset++) {
            for (int xor : new int[] {0x01, 0x80, 0xff}) {
                byte[] damagedBytes = small.clone();
                damagedBytes[offset] ^= (byte) xor;
                zipCase(vectors, "zip/flip/" + offset + "/" + xor, damagedBytes, new int[] {64}, -1L);
            }
        }
    }

    static Entry storedSmall() {
        Entry entry = new Entry();
        entry.method = 0;
        entry.name = "s".getBytes(StandardCharsets.UTF_8);
        entry.data = text(30, 50);
        return entry;
    }

    static Entry describedSmall() {
        Entry entry = new Entry();
        entry.name = "d".getBytes(StandardCharsets.UTF_8);
        entry.flags = 8;
        entry.descriptor = 1;
        entry.data = text(60, 51);
        return entry;
    }

    static Entry deflatedSmall() {
        Entry entry = new Entry();
        entry.name = "f".getBytes(StandardCharsets.UTF_8);
        entry.data = text(80, 52);
        return entry;
    }

    static void zipFuzz(Vectors vectors, SplittableRandom random, int count) {
        int[] sizeChoices = {1, 2, 7, 31, 64, 512, 513, 1024, 4096, 8192};
        for (int index = 0; index < count; index++) {
            int entryCount = random.nextInt(0, 5);
            List<Entry> entries = new ArrayList<>();
            for (int entryIndex = 0; entryIndex < entryCount; entryIndex++) {
                entries.add(randomEntry(random));
            }
            byte[] archive = build(entries, random.nextInt(3) != 0);
            int damage = random.nextInt(8);
            if (damage == 1 && archive.length > 0) {
                archive = Arrays.copyOf(archive, random.nextInt(archive.length));
            } else if (damage == 2 && archive.length > 0) {
                int flips = random.nextInt(1, 4);
                for (int flip = 0; flip < flips; flip++) {
                    archive[random.nextInt(archive.length)] ^= (byte) random.nextInt(1, 256);
                }
            } else if (damage == 3 && archive.length > 0) {
                archive[random.nextInt(archive.length)] = (byte) random.nextInt(256);
                archive = Arrays.copyOf(archive, random.nextInt(archive.length + 1));
            }
            int[] sizes = new int[random.nextInt(1, 4)];
            for (int sizeIndex = 0; sizeIndex < sizes.length; sizeIndex++) {
                sizes[sizeIndex] = sizeChoices[random.nextInt(sizeChoices.length)];
            }
            long mask = random.nextInt(4) == 0 ? random.nextLong() : -1L;
            zipCase(vectors, "zip-fuzz/" + index, archive, sizes, mask);
        }
    }

    static Entry randomEntry(SplittableRandom random) {
        Entry entry = new Entry();
        int nameKind = random.nextInt(10);
        if (nameKind < 6) {
            entry.name = ("e" + random.nextInt(1000) + (random.nextBoolean() ? ".xml" : "/")).getBytes(StandardCharsets.UTF_8);
        } else if (nameKind < 8) {
            entry.name = text(random.nextInt(1, 20), random.nextLong());
        } else {
            entry.name = noise(random.nextInt(0, 6), random.nextLong());
        }
        if (random.nextInt(4) == 0) {
            entry.flags |= 0x800;
        }
        int method = random.nextInt(20);
        entry.method = method < 7 ? 0 : method < 19 ? 8 : random.nextInt(1, 20);
        int length = random.nextInt(4) == 0 ? random.nextInt(0, 1500) : random.nextInt(0, 400);
        entry.data = random.nextBoolean() ? text(length, random.nextLong()) : noise(length, random.nextLong());
        entry.level = random.nextInt(-1, 10);
        if (entry.method != 0 && entry.method != 8) {
            entry.payload = noise(random.nextInt(0, 50), random.nextLong());
        }
        if (random.nextInt(3) == 0) {
            entry.flags |= 8;
            entry.descriptor = random.nextInt(8) == 0 ? 3 : random.nextInt(4) == 0 ? 2 : 1;
            if (random.nextInt(8) == 0) {
                entry.descriptor = 0;
            }
        }
        if (random.nextInt(10) == 0) {
            entry.flags |= 1;
        }
        int lie = random.nextInt(16);
        if (lie == 0) {
            entry.crc = random.nextLong(0, 1L << 32);
        } else if (lie == 1) {
            entry.size = random.nextLong(0, 4000);
        } else if (lie == 2) {
            entry.compressedSize = random.nextLong(0, 4000);
        } else if (lie == 3) {
            entry.descriptorCrc = random.nextLong(0, 1L << 32);
        } else if (lie == 4) {
            entry.descriptorSize = random.nextLong(0, 4000);
        } else if (lie == 5) {
            entry.descriptorCompressedSize = random.nextLong(0, 4000);
        } else if (lie == 6) {
            entry.size = 0xffffffffL;
        } else if (lie == 7) {
            entry.compressedSize = 0xffffffffL;
        }
        if (random.nextInt(8) == 0) {
            ByteArrayOutputStream extra = new ByteArrayOutputStream();
            int records = random.nextInt(1, 3);
            for (int record = 0; record < records; record++) {
                int tag = random.nextBoolean() ? 1 : random.nextInt(0, 0x10000);
                int size = random.nextInt(3) == 0 ? random.nextInt(0, 40) : 16;
                le(extra, tag, 2);
                le(extra, size, 2);
                int written = random.nextInt(3) == 0 ? random.nextInt(0, size + 1) : size;
                if (tag == 1 && written >= 16 && random.nextBoolean()) {
                    le(extra, entry.data.length, 8);
                    le(extra, random.nextInt(0, 3000), 8);
                    written -= 16;
                }
                extra.writeBytes(noise(written, random.nextLong()));
            }
            entry.extra = extra.toByteArray();
        }
        if (random.nextInt(12) == 0) {
            entry.trailing = noise(random.nextInt(1, 20), random.nextLong());
        }
        return entry;
    }

    // ---- entry names ----

    static byte[] nameArchive(byte[] name, boolean utf8Flag) {
        Entry entry = new Entry();
        entry.method = 0;
        entry.name = name;
        entry.flags = utf8Flag ? 0x800 : 0;
        entry.data = new byte[] {'x'};
        return build(List.of(entry), false);
    }

    static String nameResult(byte[] archive) {
        try {
            ZipEntry entry = new ZipInputStream(new java.io.ByteArrayInputStream(archive)).getNextEntry();
            return entry == null ? "null" : "E" + Vectors.hex(entry.getName().getBytes(StandardCharsets.UTF_8));
        } catch (Throwable failure) {
            return thrown(failure);
        }
    }

    static void nameCase(Vectors vectors, String id, byte[] name, boolean utf8Flag) {
        byte[] archive = nameArchive(name, utf8Flag);
        vectors.run(id, Vectors.hex(name) + "/" + (utf8Flag ? 1 : 0), () -> nameResult(archive));
    }

    static void names(Vectors vectors) {
        for (int first = 0; first < 256; first++) {
            nameCase(vectors, "names/1/" + first, new byte[] {(byte) first}, false);
            for (int second = 0; second < 256; second++) {
                nameCase(vectors, "names/2/" + first + "/" + second, new byte[] {(byte) first, (byte) second}, false);
            }
        }
        int[] leads = {0x41, 0x7f, 0x80, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec, 0xed, 0xee, 0xef,
            0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xf8, 0xfe, 0xff};
        int[] tails = {0x00, 0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc3, 0xe2, 0xf0, 0xff};
        for (int lead : leads) {
            for (int second : tails) {
                for (int third : tails) {
                    byte[] three = {(byte) lead, (byte) second, (byte) third};
                    nameCase(vectors, "names/3/" + lead + "/" + second + "/" + third, three, false);
                    for (int fourth : tails) {
                        byte[] four = {(byte) lead, (byte) second, (byte) third, (byte) fourth};
                        nameCase(vectors, "names/4/" + lead + "/" + second + "/" + third + "/" + fourth, four, false);
                    }
                }
            }
        }
        String[] prefixes = {"", "A", "AB", "ABC", "é", "日", "😀", "ABCDEFGH"};
        String[] tailsText = {"ff", "fe", "80", "c3", "e282", "f09f98", "c0af", "eda080", "f4908080", "f888808080",
            "e08080", "c341", "e28241", "f09f9841", "f09f41", "e2", "f0", "edbfbf", "f4", "c2a9", "e282ac", "f09f9880"};
        String[] suffixes = {"", "Z", "ZZ", "é", "ff", "c3"};
        int mixed = 0;
        for (String prefix : prefixes) {
            for (String tail : tailsText) {
                for (String suffix : suffixes) {
                    byte[] head = prefix.getBytes(StandardCharsets.UTF_8);
                    byte[] middle = unhex(tail);
                    byte[] end = suffix.length() == 2 && suffix.matches("[0-9a-f]{2}") ? unhex(suffix) : suffix.getBytes(StandardCharsets.UTF_8);
                    byte[] name = new byte[head.length + middle.length + end.length];
                    System.arraycopy(head, 0, name, 0, head.length);
                    System.arraycopy(middle, 0, name, head.length, middle.length);
                    System.arraycopy(end, 0, name, head.length + middle.length, end.length);
                    String id = "names/mixed/" + mixed++ + "/" + Vectors.hex(name);
                    nameCase(vectors, id + "/0", name, false);
                    nameCase(vectors, id + "/1", name, true);
                }
            }
        }
        SplittableRandom random = new SplittableRandom(20261211L);
        for (int index = 0; index < 20000; index++) {
            byte[] name = new byte[random.nextInt(1, 12)];
            for (int position = 0; position < name.length; position++) {
                int kind = random.nextInt(4);
                name[position] = (byte) (kind == 0 ? random.nextInt(0x20, 0x7f) : kind == 1 ? random.nextInt(0x80, 0xc0)
                    : random.nextInt(0xc0, 0x100));
            }
            nameCase(vectors, "names/random/" + index, name, random.nextBoolean());
        }
    }

    // ---- Inflater ----

    static String inflaterTrace(byte[] input, boolean nowrap, int[] inSizes, int[] outSizes, int resets) {
        Trace trace = new Trace();
        Inflater inflater = new Inflater(nowrap);
        for (int round = 0; round <= resets; round++) {
            if (round > 0) {
                inflater.reset();
                trace.add("R");
                trace.add("0/" + inflater.getRemaining() + "/" + inflater.getBytesRead() + "/"
                    + inflater.getBytesWritten() + "/" + flags(inflater));
            }
            int position = 0;
            int inIndex = 0;
            int outIndex = 0;
            int calls = 0;
            CRC32 crc = new CRC32();
            boolean failed = false;
            while (calls++ < 100000) {
                if (inflater.needsInput()) {
                    if (position >= input.length && calls > 1) {
                        trace.add("E");
                        break;
                    }
                    int count = Math.min(inSizes[inIndex++ % inSizes.length], input.length - position);
                    inflater.setInput(input, position, count);
                    position += count;
                    trace.add("I" + count);
                }
                int length = outSizes[outIndex++ % outSizes.length];
                byte[] output = new byte[length];
                int count;
                try {
                    count = inflater.inflate(output, 0, length);
                } catch (DataFormatException failure) {
                    trace.add("X" + failure.getMessage() + "/" + inflater.getRemaining() + "/"
                        + inflater.getBytesRead() + "/" + inflater.getBytesWritten());
                    if (failed) {
                        break;
                    }
                    failed = true;
                    continue;
                }
                crc.update(output, 0, count);
                trace.add(count + "/" + inflater.getRemaining() + "/" + inflater.getBytesRead() + "/"
                    + inflater.getBytesWritten() + "/" + flags(inflater));
                if (inflater.finished() || inflater.needsDictionary()) {
                    break;
                }
                if (count == 0 && length > 0 && position >= input.length && inflater.needsInput()) {
                    trace.add("E");
                    break;
                }
            }
            trace.add("A" + Integer.toHexString(inflater.getAdler()));
            trace.add("C" + Long.toHexString(crc.getValue()));
        }
        return trace.toString();
    }

    static String flags(Inflater inflater) {
        return (inflater.finished() ? "f" : "") + (inflater.needsInput() ? "n" : "") + (inflater.needsDictionary() ? "d" : "");
    }

    static void inflaterCase(Vectors vectors, String id, byte[] input, boolean nowrap, int[] in, int[] out, int resets) {
        String column = Vectors.hex(input) + "/" + (nowrap ? 1 : 0) + "/" + list(in) + "/" + list(out) + "/" + resets;
        vectors.run(id, column, () -> inflaterTrace(input, nowrap, in, out, resets));
    }

    static byte[] deflate(byte[] data, int level, int strategy, boolean nowrap) {
        Deflater deflater = new Deflater(level, nowrap);
        deflater.setStrategy(strategy);
        deflater.setInput(data);
        deflater.finish();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buffer = new byte[1024];
        while (!deflater.finished()) {
            out.write(buffer, 0, deflater.deflate(buffer));
        }
        return out.toByteArray();
    }

    static void inflaterHandPicked(Vectors vectors) {
        byte[] textData = text(3000, 60);
        byte[] noiseData = noise(700, 61);
        List<Object[]> streams = new ArrayList<>();
        for (boolean nowrap : new boolean[] {true, false}) {
            streams.add(new Object[] {"text6", deflate(textData, 6, 0, nowrap), nowrap});
            streams.add(new Object[] {"text0", deflate(textData, 0, 0, nowrap), nowrap});
            streams.add(new Object[] {"noise9", deflate(noiseData, 9, 0, nowrap), nowrap});
            streams.add(new Object[] {"huffman", deflate(textData, 1, 2, nowrap), nowrap});
            streams.add(new Object[] {"empty", deflate(new byte[0], 6, 0, nowrap), nowrap});
        }
        int[][] inChoices = {{1 << 20}, {1}, {7}, {512}, {0, 5}};
        int[][] outChoices = {{1}, {7}, {512}, {1024}, {65536}, {0, 3}, {3000}};
        for (Object[] stream : streams) {
            byte[] bytes = (byte[]) stream[1];
            boolean nowrap = (Boolean) stream[2];
            String name = stream[0] + "/" + (nowrap ? "raw" : "zlib");
            for (int[] in : inChoices) {
                for (int[] out : outChoices) {
                    inflaterCase(vectors, "inflater/" + name + "/" + list(in) + "/" + list(out), bytes, nowrap, in, out, 1);
                }
            }
            byte[] tail = Arrays.copyOf(bytes, bytes.length + 5);
            inflaterCase(vectors, "inflater/" + name + "/tail", tail, nowrap, new int[] {1 << 20}, new int[] {512}, 0);
            for (int cut = 0; cut < Math.min(bytes.length, 40); cut++) {
                byte[] truncated = Arrays.copyOf(bytes, cut);
                inflaterCase(vectors, "inflater/" + name + "/cut/" + cut, truncated, nowrap, new int[] {1 << 20}, new int[] {512}, 0);
            }
            for (int offset = 0; offset < bytes.length; offset += Math.max(1, bytes.length / 60)) {
                for (int[] out : new int[][] {{1}, {7}, {512}, {1024}, {65536}}) {
                    byte[] damaged = bytes.clone();
                    damaged[offset] ^= 0x5a;
                    inflaterCase(vectors, "inflater/" + name + "/flip/" + offset + "/" + list(out), damaged, nowrap,
                        new int[] {1 << 20}, out, 0);
                }
            }
        }
        String[] headers = {"7801", "785e", "789c", "78da", "7800", "7820", "78bb", "7f01", "8801", "0800", "38c4",
            "78f9", "78bb00000001", "7cdd", "48c7"};
        for (String header : headers) {
            for (boolean nowrap : new boolean[] {false, true}) {
                inflaterCase(vectors, "inflater/header/" + header + "/" + nowrap, unhex(header + "0300"), nowrap,
                    new int[] {1 << 20}, new int[] {64}, 1);
                inflaterCase(vectors, "inflater/header/" + header + "/" + nowrap + "/bytewise", unhex(header + "0300"),
                    nowrap, new int[] {1}, new int[] {64}, 0);
            }
        }
        String[] raw = {"", "03", "0300", "01", "0100", "010000ffff", "010100fffe41", "07", "ff", "05", "fd", "edc1",
            "0a", "ecbd07601c499625262f6dca7b7f4af54ad7e074a10880601324d8904010ecc188cde692ec1d69472329ab2a81ca6556655d661640cced9dbcf7de7befbdf7de7befbdf7ba3b9d4e27f7dfff3f5c6664016cf6ce4adac99e2180aac81f3f7e7c1f3f22"};
        for (int index = 0; index < raw.length; index++) {
            for (int[] out : new int[][] {{1}, {512}, {0, 1}}) {
                inflaterCase(vectors, "inflater/raw/" + index + "/" + list(out), unhex(raw[index]), true,
                    new int[] {1 << 20}, out, 1);
            }
        }
    }

    static void inflaterFuzz(Vectors vectors, SplittableRandom random, int count) {
        int[] inChoices = {1, 2, 3, 7, 64, 512, 2048, 1 << 20};
        int[] outChoices = {0, 1, 2, 7, 64, 512, 1024, 2048, 65536};
        for (int index = 0; index < count; index++) {
            boolean nowrap = random.nextBoolean();
            int length = random.nextInt(4) == 0 ? random.nextInt(0, 4000) : random.nextInt(0, 600);
            byte[] data = random.nextInt(3) != 0 ? text(length, random.nextLong()) : noise(length, random.nextLong());
            byte[] stream = deflate(data, random.nextInt(-1, 10), random.nextInt(3), nowrap);
            switch (random.nextInt(6)) {
                case 1 -> stream = Arrays.copyOf(stream, random.nextInt(stream.length + 1));
                case 2 -> {
                    int flips = random.nextInt(1, 4);
                    for (int flip = 0; flip < flips; flip++) {
                        stream[random.nextInt(stream.length)] ^= (byte) random.nextInt(1, 256);
                    }
                }
                case 3 -> {
                    byte[] extra = noise(random.nextInt(1, 30), random.nextLong());
                    byte[] joined = Arrays.copyOf(stream, stream.length + extra.length);
                    System.arraycopy(extra, 0, joined, stream.length, extra.length);
                    stream = joined;
                }
                case 4 -> stream = noise(random.nextInt(0, 60), random.nextLong());
                default -> { }
            }
            int[] in = new int[random.nextInt(1, 3)];
            for (int slot = 0; slot < in.length; slot++) {
                in[slot] = inChoices[random.nextInt(inChoices.length)];
            }
            int[] out = new int[random.nextInt(1, 3)];
            for (int slot = 0; slot < out.length; slot++) {
                out[slot] = outChoices[random.nextInt(outChoices.length)];
            }
            if (Arrays.stream(out).allMatch(value -> value == 0)) {
                out[0] = 1;
            }
            inflaterCase(vectors, "inflater-fuzz/" + index, stream, nowrap, in, out, random.nextInt(4) == 0 ? 1 : 0);
        }
    }

    // ---- Deflater ----

    static String deflaterTrace(byte[] input, String script) {
        Trace trace = new Trace();
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        Deflater deflater = null;
        for (String token : script.split(" ")) {
            char op = token.charAt(0);
            String argument = token.substring(1);
            try {
                switch (op) {
                    case 'n' -> {
                        int[] values = ints(argument);
                        deflater = new Deflater(values[0], values[2] == 1);
                        if (values[1] != -1) {
                            deflater.setStrategy(values[1]);
                        }
                        trace.add("n");
                    }
                    case 'i' -> {
                        String[] range = argument.split("-");
                        int from = Integer.parseInt(range[0]);
                        int to = Integer.parseInt(range[1]);
                        deflater.setInput(input, from, to - from);
                    }
                    case 'l' -> deflater.setLevel(Integer.parseInt(argument));
                    case 's' -> deflater.setStrategy(Integer.parseInt(argument));
                    case 'f' -> deflater.finish();
                    case 'r' -> deflater.reset();
                    case 'd' -> {
                        int[] values = ints(argument);
                        byte[] buffer = new byte[values[0]];
                        int count = deflater.deflate(buffer, 0, values[0], values[1]);
                        output.write(buffer, 0, count);
                        trace.add(count + "/" + deflater.getBytesRead() + "/" + deflater.getBytesWritten() + "/" + flags(deflater));
                    }
                    case 'D', 'F' -> {
                        int[] values = ints(argument);
                        int flush = op == 'D' ? values[1] : Deflater.NO_FLUSH;
                        byte[] buffer = new byte[values[0]];
                        int calls = 0;
                        long total = 0;
                        while (calls < 20000) {
                            if (op == 'F' && deflater.finished()) {
                                break;
                            }
                            int count = deflater.deflate(buffer, 0, values[0], flush);
                            calls++;
                            total += count;
                            output.write(buffer, 0, count);
                            if (op == 'D' && (deflater.finished() || (deflater.needsInput() && count < values[0]))) {
                                break;
                            }
                        }
                        trace.add(op + "" + calls + "/" + total + "/" + deflater.getBytesRead() + "/"
                            + deflater.getBytesWritten() + "/" + flags(deflater));
                    }
                    default -> throw new IllegalArgumentException("bad token " + token);
                }
            } catch (IllegalArgumentException | InternalError | NullPointerException | IndexOutOfBoundsException failure) {
                trace.add(thrown(failure));
            }
        }
        byte[] bytes = output.toByteArray();
        trace.add(bytes.length <= 256 ? "O" + Vectors.hex(bytes) : "O" + bytes.length + "," + crc(bytes, bytes.length));
        return trace.toString();
    }

    static String flags(Deflater deflater) {
        return (deflater.finished() ? "f" : "") + (deflater.needsInput() ? "n" : "");
    }

    static void deflaterCase(Vectors vectors, String id, byte[] input, String script) {
        vectors.run(id, Vectors.hex(input) + "/" + script, () -> deflaterTrace(input, script));
    }

    static void deflaterHandPicked(Vectors vectors) {
        byte[] data = text(2000, 70);
        int n = data.length;
        List<String> scripts = new ArrayList<>();
        for (int level = -2; level <= 10; level++) {
            boolean valid = level >= -1 && level <= 9;
            scripts.add(valid ? "n" + level + ",-1,0 i0-" + n + " f F512" : "n" + level + ",-1,0");
            scripts.add("n6,-1,1 l" + level + " i0-100 f F512");
        }
        for (int strategy = -1; strategy <= 4; strategy++) {
            scripts.add("n6,-1,0 s" + strategy + " i0-" + n + " f F512");
            scripts.add("n6,-1,0 s" + strategy + " i0-" + n + " d512,0 d512,0 f F512");
        }
        for (int flush = -1; flush <= 5; flush++) {
            scripts.add("n6,-1,0 i0-300 d512," + flush + " i300-600 d512," + flush + " f F512");
        }
        // Parameter changes before first use, the same value again, mid-stream.
        scripts.add("n6,-1,0 l6 i0-100 d64,0 f F64");
        scripts.add("n6,-1,0 s0 i0-100 d64,0 f F64");
        scripts.add("n6,0,0 i0-100 d64,0 f F64");
        scripts.add("n6,-1,0 l9 i0-100 d64,0 d64,0 f F64");
        scripts.add("n6,-1,0 l6 l7 l6 i0-100 d64,0 d64,0 f F64");
        scripts.add("n6,-1,0 s1 s0 i0-100 d64,0 d64,0 f F64");
        for (int length : new int[] {1, 2, 6, 7, 37, 512}) {
            for (String change : new String[] {"l0", "l1", "l9", "s1", "s2", "l4", "l0 s2", "l6"}) {
                scripts.add("n6,-1,0 i0-1000 d" + length + ",0 d" + length + ",0 " + change + " d" + length + ",0 d"
                    + length + ",0 d" + length + ",0 i1000-" + n + " D" + length + ",0 f F" + length);
                scripts.add("n1,-1,1 i0-1000 D" + length + ",0 " + change + " D" + length + ",0 i1000-" + n
                    + " D" + length + ",2 f F" + length);
            }
        }
        // After finish.
        scripts.add("n6,-1,0 i0-100 f F512 l1 d512,0");
        scripts.add("n6,-1,0 i0-100 f F512 s1 d512,0");
        scripts.add("n6,-1,0 i0-100 f F512 l9 d512,0");
        scripts.add("n6,-1,0 i0-100 f d10,0 l1 d512,0 d512,0");
        scripts.add("n6,-1,0 i0-100 f F512 d512,0 d512,2");
        // Reset reuse.
        scripts.add("n9,-1,0 i0-1000 f F64 r i1000-2000 f F64");
        scripts.add("n9,-1,0 i0-1000 d64,0 r i1000-2000 f F64");
        scripts.add("n0,-1,1 i0-1000 f F100 r s2 i0-1000 f F100");
        scripts.add("n6,-1,0 r r d10,0 f F10");
        // Flushes.
        for (int length : new int[] {8, 9, 16, 300}) {
            scripts.add("n6,-1,0 i0-500 D" + length + ",2 d" + length + ",2 d" + length + ",2 i500-900 D" + length
                + ",3 d" + length + ",3 f F" + length);
        }
        // Zero-length buffers and inputs.
        scripts.add("n6,-1,0 d0,0 i0-0 d10,0 i0-10 d0,0 d10,0 f d0,0 F10");
        scripts.add("n6,-1,0 f d10,0 d10,0");
        scripts.add("n6,-1,1 f F1");
        for (int index = 0; index < scripts.size(); index++) {
            deflaterCase(vectors, "deflater/" + index, data, scripts.get(index));
        }
    }

    static void deflaterFuzz(Vectors vectors, SplittableRandom random, int count) {
        int[] lengths = {1, 2, 5, 6, 7, 8, 13, 37, 64, 300, 512, 4096};
        for (int index = 0; index < count; index++) {
            int size = random.nextInt(4) == 0 ? random.nextInt(0, 6000) : random.nextInt(0, 1200);
            byte[] data = random.nextInt(3) != 0 ? text(size, random.nextLong()) : noise(size, random.nextLong());
            StringBuilder script = new StringBuilder();
            script.append('n').append(random.nextInt(-1, 10)).append(',').append(random.nextInt(-1, 3)).append(',')
                .append(random.nextInt(2));
            int length = lengths[random.nextInt(lengths.length)];
            int position = 0;
            int ops = random.nextInt(1, 12);
            boolean finished = false;
            for (int op = 0; op < ops && !finished; op++) {
                switch (random.nextInt(9)) {
                    case 0, 1 -> {
                        int next = Math.min(size, position + random.nextInt(0, Math.max(1, size / 3 + 1)));
                        script.append(" i").append(position).append('-').append(next);
                        position = next;
                    }
                    case 2 -> script.append(" l").append(random.nextInt(-1, 10));
                    case 3 -> script.append(" s").append(random.nextInt(0, 3));
                    case 4 -> script.append(" d").append(lengths[random.nextInt(lengths.length)]).append(',')
                        .append(new int[] {0, 0, 2, 3}[random.nextInt(4)]);
                    case 5, 6 -> {
                        int flush = new int[] {0, 0, 2, 3}[random.nextInt(4)];
                        int loopLength = flush == 0 ? length : Math.max(8, length);
                        script.append(" D").append(loopLength).append(',').append(flush);
                    }
                    case 7 -> {
                        if (random.nextInt(4) == 0) {
                            script.append(" r");
                            position = 0;
                        }
                    }
                    default -> {
                        script.append(" f F").append(length);
                        finished = random.nextInt(3) != 0;
                    }
                }
            }
            if (!finished) {
                if (position < size) {
                    script.append(" i").append(position).append('-').append(size);
                }
                script.append(" f F").append(length);
            }
            deflaterCase(vectors, "deflater-fuzz/" + index, data, script.toString());
        }
    }

    // ---- BufferedInputStream ----

    static String bufferedTrace(int length, String sourceSpec, int bufferSize, String ops) {
        Trace trace = new Trace();
        byte[] data = new byte[length];
        for (int index = 0; index < length; index++) {
            data[index] = (byte) (index * 31 + 7);
        }
        Source source = new Source(data, trace);
        String[] parts = sourceSpec.split(",", 4);
        source.mode = parts[0].charAt(0);
        source.available = parts[1].charAt(0);
        source.throwAtEnd = parts[2].equals("1");
        source.list = parts[3].isEmpty() ? new int[0] : Arrays.stream(parts[3].split(":")).mapToInt(Integer::parseInt).toArray();
        BufferedInputStream stream = new BufferedInputStream(source, bufferSize);
        for (String token : ops.split(" ")) {
            if (token.isEmpty()) {
                continue;
            }
            char op = token.charAt(0);
            String argument = token.substring(1);
            try {
                switch (op) {
                    case 'r' -> {
                        int size = Integer.parseInt(argument);
                        byte[] buffer = new byte[size];
                        int count = stream.read(buffer, 0, size);
                        trace.add("r" + count + (count > 0 ? "," + crc(buffer, count) : ""));
                    }
                    case 'b' -> trace.add("b" + stream.read());
                    case 'm' -> stream.mark(Integer.parseInt(argument));
                    case 'R' -> {
                        stream.reset();
                        trace.add("R");
                    }
                    case 'k' -> trace.add("k" + stream.skip(Long.parseLong(argument)));
                    case 'a' -> trace.add("a" + stream.available());
                    default -> throw new IllegalArgumentException("bad token " + token);
                }
            } catch (IOException failure) {
                trace.add(thrown(failure));
            }
        }
        trace.add("P" + source.position);
        return trace.toString();
    }

    static void bufferedCase(Vectors vectors, String id, int length, String source, int bufferSize, String ops) {
        String column = length + "/" + source + "/" + bufferSize + "/" + ops;
        vectors.run(id, column, () -> bufferedTrace(length, source, bufferSize, ops));
    }

    static void bufferedHandPicked(Vectors vectors) {
        String[] sources = {"c,r,0,", "c,o,0,512", "c,o,1,512", "f,o,0,300:700:5000:9000", "c,z,0,100", "c,w,0,1000",
            "f,o,1,8192:16384", "c,r,0,1"};
        String[] scripts = {
            "r100 r100 r10000 r1",
            "r8192 r8192 r8192 r8192 r8192 r8192 r8192",
            "r10000 r10000 r10000 r10000",
            "m65536 r65536 R r100 r65536 r65536",
            "m100 r50 R r50 r50 R r200 R",
            "R",
            "m10 r20 R",
            "m10 r8192 r8192 R",
            "r5 m10 r5 R r10 r10 R",
            "m20000 r4096 r4096 r4096 r4096 r4096 R a r65536 a",
            "k100 k10000 k100000 a r1 b b b",
            "m5 k100 R k3 r10",
            "a b a r0 a",
            "m524288 r524288 R m8192 r8192 R k10 r4096 r4096 r4096",
            "r4096 r4096 r4096 r4096 r4096 r4096 r4096 r4096 r4096 r4096 r4096",
            "m0 r1 R",
            "m-1 r1 R",
            "b b m3 b b b b R b",
        };
        int[] lengths = {0, 1, 100, 8191, 8192, 8193, 20000, 70000};
        int[] bufferSizes = {8192, 1, 16, 100};
        int index = 0;
        for (String source : sources) {
            for (String script : scripts) {
                for (int length : lengths) {
                    for (int bufferSize : bufferSizes) {
                        if (bufferSize != 8192 && (length > 20000 || index % 3 != 0)) {
                            index++;
                            continue;
                        }
                        bufferedCase(vectors, "buffered/" + index++, length, source, bufferSize, script);
                    }
                }
            }
        }
    }

    static void bufferedFuzz(Vectors vectors, SplittableRandom random, int count) {
        int[] sizes = {0, 1, 2, 7, 100, 511, 512, 4096, 8191, 8192, 8193, 16384, 65536, 524288};
        int[] bufferSizes = {8192, 8192, 8192, 1, 2, 16, 1000};
        for (int index = 0; index < count; index++) {
            int length = random.nextInt(4) == 0 ? random.nextInt(0, 140000) : random.nextInt(0, 20000);
            char mode = random.nextBoolean() ? 'c' : 'f';
            char available = "rzow".charAt(random.nextInt(4));
            boolean throwAtEnd = random.nextInt(4) == 0;
            int[] list = new int[random.nextInt(0, 6)];
            for (int slot = 0; slot < list.length; slot++) {
                list[slot] = mode == 'c' ? random.nextInt(1, 3000) : random.nextInt(0, Math.max(1, length));
            }
            StringBuilder listText = new StringBuilder();
            for (int value : list) {
                if (listText.length() > 0) {
                    listText.append(':');
                }
                listText.append(value);
            }
            String source = mode + "," + available + "," + (throwAtEnd ? 1 : 0) + "," + listText;
            StringBuilder ops = new StringBuilder();
            int opCount = random.nextInt(1, 30);
            for (int op = 0; op < opCount; op++) {
                if (op > 0) {
                    ops.append(' ');
                }
                switch (random.nextInt(10)) {
                    case 0, 1, 2, 3 -> ops.append('r').append(sizes[random.nextInt(sizes.length)]);
                    case 4 -> ops.append('b');
                    case 5 -> ops.append('m').append(sizes[random.nextInt(sizes.length)]);
                    case 6 -> ops.append('R');
                    case 7 -> ops.append('k').append(sizes[random.nextInt(sizes.length)]);
                    case 8 -> ops.append('a');
                    default -> ops.append('r').append(random.nextInt(0, 20000));
                }
            }
            int bufferSize = bufferSizes[random.nextInt(bufferSizes.length)];
            bufferedCase(vectors, "buffered-fuzz/" + index, length, source, bufferSize, ops.toString());
        }
    }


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
