import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import java.util.zip.Deflater;

import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSBase;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSNull;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.filter.Filter;
import org.apache.pdfbox.filter.FilterFactory;

/**
 * Writes the PDFBox 2.0.35 stream-filter vectors: every vector is a
 * COSStream (a /Filter value, further dictionary entries, the encoded bytes)
 * decoded by COSStream.createInputStream() in the image's JVM.
 * Deterministic: java.util.Random with a fixed seed.
 *
 * Output lines:
 *   B|id|hex                          a base input other vectors refer to
 *   V|filter|entries|input|result     a vector
 * filter and entries are PDF syntax (names, integers, reals, booleans, null, arrays,
 * dictionaries); input is hex, or @id followed by ;tN (truncate to N bytes)
 * and ;xP,V (xor byte P with hex V) applied in order; result is
 * OK:<length>:<md5 hex>, IO:<IOException message> or RT:<Throwable.toString()>.
 *
 * The image filters: CCITTFax inputs come from PDFBox's own Group 4
 * encoder and from a Modified Huffman / Group 3 encoder over the
 * decoder's own code tables; DCT inputs carry no JPEG start-of-image at
 * the two places libjpeg looks (see filter/mod.rs); JPX and JBIG2 fail
 * before reading.
 *
 * Usage: java -cp .:$CP GenPdfFilter <out-file>
 */
public class GenPdfFilter {
    static final Random RANDOM = new Random(20261209L);
    static PrintWriter out;
    static int baseCount = 0;
    static int vectorCount = 0;
    static final String[] WORDS = {"BT", "ET", "Tj", "TJ", "/F1", "12", "Tf", "(Hello)", "q", "Q", "cm", "re",
        "f", "0.5", "1 0 0 1", "[", "]", "<<", ">>", "endstream", "text", "PDF", "stream", "\n", " "};

    public static void main(String[] args) throws Exception {
        out = new PrintWriter(args[0], "UTF-8");
        flateValid();
        flateCrafted();
        flateGarbage();
        predictors();
        lzw();
        asciiHex();
        ascii85();
        runLength();
        chains();
        ccitt();
        images();
        out.close();
        System.out.println("bases " + baseCount + " vectors " + vectorCount);
    }

    // ---- helpers -------------------------------------------------------

    static String hex(byte[] bytes) {
        StringBuilder builder = new StringBuilder();
        for (byte b : bytes) {
            builder.append(String.format("%02x", b & 0xff));
        }
        return builder.toString();
    }

    static String base(byte[] bytes) {
        int id = baseCount++;
        out.println("B|" + id + "|" + hex(bytes));
        return "@" + id;
    }

    static int tokenPosition;
    static String[] tokens;

    static COSBase parseValue() {
        String token = tokens[tokenPosition++];
        if (token.equals("<<")) {
            COSDictionary dictionary = new COSDictionary();
            while (!tokens[tokenPosition].equals(">>")) {
                String key = tokens[tokenPosition++].substring(1);
                COSBase value = parseValue();
                dictionary.setItem(COSName.getPDFName(key), value);
            }
            tokenPosition++;
            return dictionary;
        }
        if (token.equals("[")) {
            COSArray array = new COSArray();
            while (!tokens[tokenPosition].equals("]")) {
                array.add(parseValue());
            }
            tokenPosition++;
            return array;
        }
        if (token.equals("null")) {
            return COSNull.NULL;
        }
        if (token.equals("true") || token.equals("false")) {
            return org.apache.pdfbox.cos.COSBoolean.getBoolean(token.equals("true"));
        }
        if (token.startsWith("/")) {
            return COSName.getPDFName(token.substring(1));
        }
        if (token.contains(".")) {
            return new COSFloat(Float.parseFloat(token));
        }
        return COSInteger.get(Long.parseLong(token));
    }

    static void tokenize(String text) {
        tokens = text.trim().isEmpty() ? new String[0] : text.trim().split("\\s+");
        tokenPosition = 0;
    }

    static String run(String filter, String entries, byte[] input) {
        try {
            COSStream stream = new COSStream();
            OutputStream raw = stream.createRawOutputStream();
            raw.write(input);
            raw.close();
            tokenize(filter);
            if (tokens.length > 0) {
                stream.setItem(COSName.FILTER, parseValue());
            }
            tokenize(entries);
            while (tokenPosition < tokens.length) {
                String key = tokens[tokenPosition++].substring(1);
                stream.setItem(COSName.getPDFName(key), parseValue());
            }
            InputStream decoded = stream.createInputStream();
            ByteArrayOutputStream collected = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int count;
            while ((count = decoded.read(buffer)) != -1) {
                collected.write(buffer, 0, count);
            }
            byte[] result = collected.toByteArray();
            MessageDigest md5 = MessageDigest.getInstance("MD5");
            return "OK:" + result.length + ":" + hex(md5.digest(result));
        } catch (IOException e) {
            return "IO:" + clean(e.getMessage());
        } catch (RuntimeException e) {
            return "RT:" + clean(e.toString());
        } catch (Exception e) {
            throw new IllegalStateException(e);
        }
    }

    static String clean(String message) {
        return String.valueOf(message).replace("\n", "\\n").replace("|", "\\x7c");
    }

    static void vector(String filter, String entries, byte[] input, String inputSpec) {
        String result = run(filter, entries, input);
        out.println("V|" + filter + "|" + entries + "|" + inputSpec + "|" + result);
        vectorCount++;
    }

    static void vector(String filter, String entries, byte[] input) {
        vector(filter, entries, input, hex(input));
    }

    /** The base, then truncations and corruptions of it. */
    static void mutations(String filter, String entries, byte[] input, int truncations, int corruptions) {
        String id = base(input);
        vector(filter, entries, input, id);
        for (int i = 0; i < truncations && input.length > 0; i++) {
            int length = RANDOM.nextInt(input.length);
            byte[] truncated = new byte[length];
            System.arraycopy(input, 0, truncated, 0, length);
            vector(filter, entries, truncated, id + ";t" + length);
        }
        for (int i = 0; i < corruptions && input.length > 0; i++) {
            byte[] corrupt = input.clone();
            StringBuilder spec = new StringBuilder(id);
            int count = 1 + (RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(4) : 0);
            for (int j = 0; j < count; j++) {
                int position = RANDOM.nextInt(input.length);
                int value = 1 + RANDOM.nextInt(255);
                corrupt[position] ^= (byte) value;
                spec.append(";x").append(position).append(',').append(String.format("%02x", value));
            }
            vector(filter, entries, corrupt, spec.toString());
        }
    }

    static byte[] randomData(int length) {
        ByteArrayOutputStream data = new ByteArrayOutputStream();
        int kind = RANDOM.nextInt(5);
        int alphabet = 2 + RANDOM.nextInt(30);
        while (data.size() < length) {
            switch (kind) {
                case 0:
                    data.write(RANDOM.nextInt(256));
                    break;
                case 1:
                    data.write('a' + RANDOM.nextInt(alphabet));
                    break;
                case 2:
                    byte[] word = WORDS[RANDOM.nextInt(WORDS.length)].getBytes(StandardCharsets.ISO_8859_1);
                    data.write(word, 0, word.length);
                    data.write(' ');
                    break;
                case 3: {
                    int value = RANDOM.nextInt(256);
                    int run = 1 + RANDOM.nextInt(300);
                    for (int i = 0; i < run; i++) {
                        data.write(value);
                    }
                    break;
                }
                default: {
                    byte[] sofar = data.toByteArray();
                    if (sofar.length > 10 && RANDOM.nextBoolean()) {
                        int from = RANDOM.nextInt(sofar.length);
                        int run = Math.min(sofar.length - from, 3 + RANDOM.nextInt(200));
                        data.write(sofar, from, run);
                    } else {
                        data.write(RANDOM.nextInt(256));
                    }
                }
            }
        }
        byte[] all = data.toByteArray();
        byte[] result = new byte[length];
        System.arraycopy(all, 0, result, 0, length);
        return result;
    }

    static byte[] deflate(byte[] data, int level, int strategy, boolean nowrap, boolean flushes) {
        Deflater deflater = new Deflater(level, nowrap);
        deflater.setStrategy(strategy);
        ByteArrayOutputStream result = new ByteArrayOutputStream();
        byte[] buffer = new byte[4096];
        int position = 0;
        while (position < data.length) {
            int count = Math.min(data.length - position, 1 + RANDOM.nextInt(3000));
            deflater.setInput(data, position, count);
            position += count;
            int mode = flushes && RANDOM.nextInt(3) == 0
                    ? (RANDOM.nextBoolean() ? Deflater.SYNC_FLUSH : Deflater.FULL_FLUSH) : Deflater.NO_FLUSH;
            int written;
            if (mode == Deflater.NO_FLUSH) {
                while (!deflater.needsInput()) {
                    written = deflater.deflate(buffer, 0, buffer.length, mode);
                    result.write(buffer, 0, written);
                }
            } else {
                do {
                    written = deflater.deflate(buffer, 0, buffer.length, mode);
                    result.write(buffer, 0, written);
                } while (written == buffer.length);
            }
        }
        deflater.finish();
        while (!deflater.finished()) {
            int written = deflater.deflate(buffer);
            result.write(buffer, 0, written);
        }
        deflater.end();
        return result.toByteArray();
    }

    static byte[] deflate(byte[] data) {
        return deflate(data, Deflater.DEFAULT_COMPRESSION, Deflater.DEFAULT_STRATEGY, false, false);
    }

    static byte[] encode(COSName name, byte[] data) throws IOException {
        Filter filter = FilterFactory.INSTANCE.getFilter(name);
        ByteArrayOutputStream result = new ByteArrayOutputStream();
        filter.encode(new ByteArrayInputStream(data), result, new COSDictionary(), 0);
        return result.toByteArray();
    }

    static byte[] randomBytes(int length) {
        byte[] bytes = new byte[length];
        RANDOM.nextBytes(bytes);
        return bytes;
    }

    // ---- a deflate bit writer for crafted streams ------------------------

    static class Bits {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        int buffer;
        int count;

        Bits header() {
            bytes.write(0x78);
            bytes.write(0x9c);
            return this;
        }

        Bits put(int value, int length) {
            for (int i = 0; i < length; i++) {
                buffer |= ((value >> i) & 1) << count;
                count++;
                if (count == 8) {
                    bytes.write(buffer);
                    buffer = 0;
                    count = 0;
                }
            }
            return this;
        }

        /** A Huffman code: most significant bit first. */
        Bits code(int value, int length) {
            for (int i = length - 1; i >= 0; i--) {
                put((value >> i) & 1, 1);
            }
            return this;
        }

        Bits literal(int symbol) {
            if (symbol < 144) {
                return code(0x30 + symbol, 8);
            }
            if (symbol < 256) {
                return code(0x190 + symbol - 144, 9);
            }
            if (symbol < 280) {
                return code(symbol - 256, 7);
            }
            return code(0xc0 + symbol - 280, 8);
        }

        Bits align() {
            if (count > 0) {
                put(0, 8 - count);
            }
            return this;
        }

        Bits stored(boolean last, int length, int lengthComplement, int fill) {
            put(last ? 1 : 0, 1).put(0, 2).align();
            put(length, 16).put(lengthComplement, 16);
            for (int i = 0; i < length; i++) {
                put(fill + i, 8);
            }
            return this;
        }

        byte[] finish() {
            ByteArrayOutputStream copy = new ByteArrayOutputStream();
            byte[] done = bytes.toByteArray();
            copy.write(done, 0, done.length);
            if (count > 0) {
                copy.write(buffer);
            }
            return copy.toByteArray();
        }
    }

    // ---- the vector families ---------------------------------------------

    static void flateValid() {
        int[] strategies = {Deflater.DEFAULT_STRATEGY, Deflater.FILTERED, Deflater.HUFFMAN_ONLY};
        for (int i = 0; i < 70; i++) {
            int length = RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(40) : RANDOM.nextInt(14000);
            byte[] data = randomData(length);
            boolean nowrap = RANDOM.nextInt(10) == 0;
            byte[] encoded = deflate(data, RANDOM.nextInt(11) - 1, strategies[RANDOM.nextInt(3)], nowrap,
                    RANDOM.nextBoolean());
            mutations("/FlateDecode", "", encoded, 6, 10);
        }
        vector("/FlateDecode", "", new byte[0]);
        vector("/FlateDecode", "", new byte[] {0x78});
        vector("/FlateDecode", "", new byte[] {0x78, (byte) 0x9c});
        vector("/Fl", "", new byte[] {0x78, (byte) 0x9c, 0x03, 0x00});
        vector("/Fl", "", new byte[] {0x78, (byte) 0x9c, 0x03});
    }

    static void flateCrafted() {
        int[] counts = {0, 1, 2, 1023, 1024, 1025, 2047, 2048, 2049, 3071, 3072, 5000};
        for (int count : counts) {
            for (int ending = 0; ending < 9; ending++) {
                Bits bits = new Bits().header().put(ending == 6 || ending == 8 ? 0 : 1, 1).put(1, 2);
                for (int i = 0; i < count; i++) {
                    bits.literal((i * 7) & 0xff);
                }
                switch (ending) {
                    case 0: bits.literal(286); break;
                    case 1: bits.literal(287); break;
                    case 2: bits.literal(257).code(30, 5); break;
                    case 3: bits.literal(257).code(31, 5); break;
                    case 4: bits.literal(258).code(9, 5).put(5, 3); break; // distance 30
                    case 5: bits.literal(256); break;
                    case 6: bits.literal(285).code(0, 5).put(0, 0).literal(256).put(0, 1).put(3, 2); break;
                    case 7: break;
                    default: bits.literal(256).put(1, 1).put(0, 2).align().put(5, 16).put(7, 16); break;
                }
                vector("/FlateDecode", "", bits.finish());
            }
            // stored blocks around the boundaries, then an error or an empty stored block
            Bits stored = new Bits().header().stored(false, count % 65536, ~count & 0xffff, 3);
            stored.stored(false, 0, 0xffff, 0).put(0, 1).put(3, 2);
            vector("/FlateDecode", "", stored.finish());
            Bits storedEnd = new Bits().header().stored(false, count % 65536, ~count & 0xffff, 5);
            storedEnd.stored(true, 0, 0xffff, 0).put(0xab, 8);
            vector("/FlateDecode", "", storedEnd.finish());
            Bits storedBad = new Bits().header().stored(false, count % 65536, ~count & 0xffff, 9);
            storedBad.stored(true, 4, 4, 0);
            vector("/FlateDecode", "", storedBad.finish());
        }
        // dynamic-header errors
        String[] headers = {
            "1 2 1 2 31 5 0 5 0 4", // nlen 288
            "1 2 1 2 0 5 30 5 0 4", // ndist 31
            "1 2 1 2 0 5 0 5 0 4 0 3 0 3 0 3 0 3", // all code-length codes zero
            "1 2 1 2 0 5 0 5 15 4 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3 7 3",
            "1 2 1 2 0 5 0 5 0 4 1 3 1 3 0 3 0 3 0 3 0 3 0 3 0 3 0 3 0 3",
        };
        for (String header : headers) {
            String[] parts = header.split(" ");
            for (int extra = 0; extra < 6; extra++) {
                Bits bits = new Bits().header();
                for (int i = 0; i < parts.length; i += 2) {
                    bits.put(Integer.parseInt(parts[i]), Integer.parseInt(parts[i + 1]));
                }
                for (int i = 0; i < extra * 60; i++) {
                    bits.put(RANDOM.nextInt(2), 1);
                }
                vector("/FlateDecode", "", bits.finish());
            }
        }
    }

    static void flateGarbage() {
        for (int i = 0; i < 400; i++) {
            byte[] bytes = randomBytes(RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(8) : RANDOM.nextInt(400));
            if (bytes.length > 2 && RANDOM.nextBoolean()) {
                bytes[0] = 0x78;
                bytes[1] = (byte) 0x9c;
            }
            if (bytes.length > 2 && RANDOM.nextInt(3) == 0) {
                // a dynamic block, so the code-length machinery runs on random bits
                bytes[2] = (byte) ((bytes[2] & ~7) | 5);
            }
            vector("/FlateDecode", "", bytes);
        }
    }

    static void predictors() {
        int[] predictorValues = {1, 2, 2, 2, 3, 9, 10, 11, 12, 13, 14, 15, 15, 15, 0, -1, 16};
        int[] colorValues = {1, 1, 1, 2, 3, 4, 0, -1, 33, 5};
        int[] bitValues = {8, 8, 8, 1, 2, 4, 16, 3, 5, 0, 12, 32, -8, 7};
        int[] columnValues = {1, 1, 2, 3, 4, 5, 7, 8, 13, 100, 0, -1};
        int produced = 0;
        while (produced < 450) {
            int predictor = predictorValues[RANDOM.nextInt(predictorValues.length)];
            int colors = colorValues[RANDOM.nextInt(colorValues.length)];
            int bits = bitValues[RANDOM.nextInt(bitValues.length)];
            int columns = columnValues[RANDOM.nextInt(columnValues.length)];
            boolean hasColors = RANDOM.nextInt(6) > 0;
            boolean hasBits = RANDOM.nextInt(6) > 0;
            boolean hasColumns = RANDOM.nextInt(8) > 0;
            int effectiveColors = Math.min(hasColors ? colors : 1, 32);
            int effectiveBits = hasBits ? bits : 8;
            int effectiveColumns = hasColumns ? columns : 1;
            int rowLength = (effectiveColumns * (effectiveColors * effectiveBits) + 7) / 8;
            byte[] data = randomBytes(RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(10) : RANDOM.nextInt(700));
            if (predictor >= 10 && RANDOM.nextInt(3) > 0 && rowLength > 0) {
                for (int i = 0; i < data.length; i += rowLength + 1) {
                    data[i] = (byte) (RANDOM.nextInt(8) == 0 ? RANDOM.nextInt(256) : RANDOM.nextInt(5));
                }
            }
            if (predictor > 1 && predictor < 10 && rowLength == 0 && data.length > 0) {
                continue; // PDFBox never returns: PredictorOutputStream.write loops forever
            }
            StringBuilder entries = new StringBuilder("/DecodeParms << /Predictor " + predictor);
            if (hasColors) {
                entries.append(" /Colors ").append(colors);
            }
            if (hasBits) {
                entries.append(" /BitsPerComponent ").append(bits);
            }
            if (hasColumns) {
                entries.append(" /Columns ").append(columns);
            }
            entries.append(" >>");
            String filter = RANDOM.nextInt(5) == 0 ? "/LZWDecode" : "/FlateDecode";
            try {
                byte[] encoded = filter.equals("/LZWDecode") ? encode(COSName.LZW_DECODE, data) : deflate(data);
                vector(filter, entries.toString(), encoded);
            } catch (IOException e) {
                throw new IllegalStateException(e);
            }
            produced++;
        }
        vector("/FlateDecode", "/DecodeParms << /Predictor 12.7 /Columns 3.9 /Colors 1.2 >>",
                deflate(randomBytes(50)));
        vector("/FlateDecode", "/DP << /Predictor 12 /Columns 3 >>", deflate(randomBytes(50)));
        vector("/FlateDecode", "/DecodeParms [ << /Predictor 12 /Columns 3 >> ]", deflate(randomBytes(50)));
        vector("/FlateDecode", "/DecodeParms /Foo", deflate(randomBytes(50)));
        vector("/FlateDecode", "/F /x /DecodeParms << /Predictor 12 /Columns 3 >>", deflate(randomBytes(50)));
        vector("/FlateDecode", "/DecodeParms << /Predictor 2 /Columns -9 >>", deflate(randomBytes(50)));
        vector("/FlateDecode", "/DecodeParms << /Predictor 12 /Colors -9 >>", deflate(new byte[0]));
    }

    static void lzw() throws IOException {
        String[] earlyChanges = {"", "", "", " /DecodeParms << /EarlyChange 0 >>", " /DecodeParms << /EarlyChange 1 >>",
            " /DecodeParms << /EarlyChange 2 >>", " /DecodeParms << /EarlyChange 0.5 >>"};
        for (int i = 0; i < 60; i++) {
            int length = RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(30) : RANDOM.nextInt(12000);
            byte[] encoded = encode(COSName.LZW_DECODE, randomData(length));
            String entries = earlyChanges[RANDOM.nextInt(earlyChanges.length)].trim();
            mutations(RANDOM.nextBoolean() ? "/LZWDecode" : "/LZW", entries, encoded, 4, 6);
        }
        for (int i = 0; i < 150; i++) {
            byte[] bytes = randomBytes(RANDOM.nextInt(60));
            if (bytes.length > 0 && RANDOM.nextBoolean()) {
                bytes[0] = (byte) (RANDOM.nextInt(2) * 128); // a clear-table code first
            }
            vector("/LZWDecode", RANDOM.nextInt(3) == 0 ? "/DecodeParms << /EarlyChange 0 >>" : "", bytes);
        }
        // a hand-written early-change-0 stream: codes 65 66 258 260 257
        vector("/LZWDecode", "/DecodeParms << /EarlyChange 0 >>", new byte[] {0x20, (byte) 0x90, (byte) 0x88,
            0x08, 0x10, 0x10});
    }

    static void asciiHex() {
        String alphabet = "0123456789abcdefABCDEF  \n\r\t\f\0>>gGzZ~-.";
        for (int i = 0; i < 300; i++) {
            int length = RANDOM.nextInt(60);
            byte[] bytes = new byte[length];
            for (int j = 0; j < length; j++) {
                bytes[j] = RANDOM.nextInt(12) == 0 ? (byte) RANDOM.nextInt(256)
                        : (byte) alphabet.charAt(RANDOM.nextInt(alphabet.length()));
            }
            vector(RANDOM.nextBoolean() ? "/ASCIIHexDecode" : "/AHx", "", bytes);
        }
    }

    static void ascii85() throws IOException {
        String noise = "  \n\r\t\f\0zuvwxyz{|}~~>!\u0080ÿ";
        for (int i = 0; i < 400; i++) {
            byte[] data = RANDOM.nextInt(5) == 0 ? new byte[RANDOM.nextInt(12)] : randomBytes(RANDOM.nextInt(40));
            byte[] encoded = encode(COSName.ASCII85_DECODE, data);
            ByteArrayOutputStream mutated = new ByteArrayOutputStream();
            int mode = RANDOM.nextInt(4);
            for (int j = 0; j < encoded.length; j++) {
                if (mode > 0 && RANDOM.nextInt(12) == 0) {
                    mutated.write((byte) noise.charAt(RANDOM.nextInt(noise.length())));
                }
                if (mode > 1 && RANDOM.nextInt(20) == 0) {
                    continue;
                }
                mutated.write(encoded[j]);
            }
            byte[] bytes = mutated.toByteArray();
            if (RANDOM.nextInt(3) == 0 && bytes.length > 0) {
                int length = RANDOM.nextInt(bytes.length);
                byte[] truncated = new byte[length];
                System.arraycopy(bytes, 0, truncated, 0, length);
                bytes = truncated;
            }
            vector(RANDOM.nextBoolean() ? "/ASCII85Decode" : "/A85", "", bytes);
        }
        String[] fixed = {"", "~>", "z", "zz", "z~>", "!!", "!!!!!", "!!!!!!", "87cURD]i,\"Ebo80~>", "87cURD]i,\"Ebo80",
            "87cURD]i,\"Ebo8", "s8W-!s8W-!", "s8W-\"", "uuuuu", "}}}}}", "~", "a~", "ab~", "abc~", "abcd~", "abcde~",
            "ab\tcd", "ab\0cd", "ab cd\ne\r", "ÿ", "abcdeÿ", "abcdefghÿij", "zabc"};
        for (String text : fixed) {
            vector("/ASCII85Decode", "", text.getBytes(StandardCharsets.ISO_8859_1));
        }
    }

    static void runLength() throws IOException {
        for (int i = 0; i < 250; i++) {
            byte[] bytes;
            if (RANDOM.nextBoolean()) {
                bytes = encode(COSName.RUN_LENGTH_DECODE, randomData(RANDOM.nextInt(600)));
                if (RANDOM.nextBoolean() && bytes.length > 0) {
                    bytes[RANDOM.nextInt(bytes.length)] ^= (byte) (1 + RANDOM.nextInt(255));
                }
            } else {
                bytes = randomBytes(RANDOM.nextInt(200));
            }
            if (RANDOM.nextInt(3) == 0 && bytes.length > 0) {
                int length = RANDOM.nextInt(bytes.length);
                byte[] truncated = new byte[length];
                System.arraycopy(bytes, 0, truncated, 0, length);
                bytes = truncated;
            }
            vector(RANDOM.nextBoolean() ? "/RunLengthDecode" : "/RL", "", bytes);
        }
    }

    static void chains() throws IOException {
        byte[] text = randomData(3000);
        byte[] flate = deflate(text);
        byte[] hexFlate = hex(flate).getBytes(StandardCharsets.ISO_8859_1);
        byte[] a85Flate = encode(COSName.ASCII85_DECODE, flate);
        vector("[ /ASCIIHexDecode /FlateDecode ]", "", hexFlate);
        vector("[ /AHx /Fl ]", "", hexFlate);
        vector("[ /AHx /Fl /AHx ]", "", hexFlate);
        vector("[ /AHx /ASCIIHexDecode /Fl ]", "", hexFlate);
        vector("[ /A85 /Fl ]", "", a85Flate);
        vector("[ /A85 /Fl ]", "/DecodeParms [ null << /Predictor 12 /Columns 4 >> ]", a85Flate);
        vector("[ /A85 /A85 /Fl ]", "/DecodeParms [ null << /Predictor 12 /Columns 4 >> ]", a85Flate);
        vector("[ /A85 /Fl ]", "/DecodeParms << /Predictor 12 /Columns 4 >>", a85Flate);
        vector("[ /A85 /Fl ]", "/DP [ null << /Predictor 12 /Columns 4 >> ]", a85Flate);
        vector("[ /A85 /Fl ]", "/DP [ null 5 ] /DecodeParms [ null << /Predictor 12 /Columns 4 >> ]", a85Flate);
        vector("[ ]", "", flate);
        vector("", "", flate);
        vector("5", "", flate);
        vector("[ /Fl 5 ]", "", flate);
        vector("[ /Fl null ]", "", flate);
        vector("/Foo", "", flate);
        vector("[ /Fl /Foo ]", "", flate);
        vector("/Crypt", "", flate);
        vector("/Crypt", "/Name /Identity", flate);
        vector("/Crypt", "/Name /StdCF", flate);
        vector("/Crypt", "/Name 5", flate);
        vector("[ /Crypt /Fl ]", "/DecodeParms [ << /Name /StdCF >> null ]", flate);
        vector("[ /Crypt /Fl ]", "/Name /Foo", flate);
        vector("[ /Fl /Crypt ]", "/Name /Foo", new byte[] {1, 2});
        vector("/FlateDecode", "/F /Foo /DecodeParms << /Predictor 12 /Columns 4 >>", flate);
        vector("/FlateDecode", "/F [ /Fl ] /DecodeParms << /Predictor 12 /Columns 4 >>", flate);
        vector("/FlateDecode", "/F [ /Fl ] /DecodeParms [ << /Predictor 12 /Columns 4 >> ]", flate);
        vector("[ /FlateDecode ]", "/DecodeParms << /Predictor 12 /Columns 4 >>", flate);
        vector("[ /FlateDecode ]", "/DecodeParms [ << /Predictor 12 /Columns 4 >> ]", flate);
        vector("[ /FlateDecode ]", "/DecodeParms [ ]", flate);
        vector("[ /RL /AHx ]", "", new byte[] {2, '4', '1', '>', (byte) 0x80});
        vector("[ /AHx /RL /A85 /LZW /Fl ]", "", "41>".getBytes(StandardCharsets.ISO_8859_1));
    }

    // ---- CCITT -----------------------------------------------------------

    static short[][] table(String name) throws Exception {
        java.lang.reflect.Field field =
                Class.forName("org.apache.pdfbox.filter.CCITTFaxDecoderStream").getDeclaredField(name);
        field.setAccessible(true);
        return (short[][]) field.get(null);
    }

    /** run length to {bits, code}, from the decoder's own tables. */
    static java.util.Map<Integer, int[]> codes(String codes, String lengths, int firstLength) throws Exception {
        short[][] code = table(codes);
        short[][] run = table(lengths);
        java.util.Map<Integer, int[]> map = new java.util.HashMap<>();
        for (int i = 0; i < code.length; i++) {
            for (int j = 0; j < code[i].length; j++) {
                map.put((int) run[i][j], new int[] {i + firstLength, code[i][j]});
            }
        }
        return map;
    }

    static void putRun(Bits bits, java.util.Map<Integer, int[]> map, int run) {
        while (run > 2560) {
            int[] c = map.get(2560);
            bits.code(c[1], c[0]);
            run -= 2560;
        }
        if (run >= 64) {
            int[] c = map.get(run / 64 * 64);
            bits.code(c[1], c[0]);
            run %= 64;
        }
        int[] c = map.get(run);
        bits.code(c[1], c[0]);
    }

    /** Most significant bit first, as CCITT data is packed. */
    static final class MsbBits extends Bits {
        @Override
        Bits put(int value, int length) {
            for (int i = 0; i < length; i++) {
                buffer |= ((value >> i) & 1) << (7 - count);
                count++;
                if (count == 8) {
                    bytes.write(buffer);
                    buffer = 0;
                    count = 0;
                }
            }
            return this;
        }
    }

    /** Modified Huffman (eol false) or Group 3 rows of random runs. */
    static byte[] oneDimensional(int columns, int rows, boolean eol, boolean tag, boolean align) throws Exception {
        java.util.Map<Integer, int[]> white = codes("WHITE_CODES", "WHITE_RUN_LENGTHS", 4);
        java.util.Map<Integer, int[]> black = codes("BLACK_CODES", "BLACK_RUN_LENGTHS", 2);
        Bits bits = new MsbBits();
        for (int row = 0; row < rows; row++) {
            if (align) {
                bits.align();
            }
            if (eol) {
                bits.code(1, 12);
                if (tag) {
                    bits.code(1, 1);
                }
            }
            int index = 0;
            boolean isWhite = true;
            while (index < columns) {
                int run = Math.min(columns - index, RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(columns + 1)
                        : RANDOM.nextInt(12));
                putRun(bits, isWhite ? white : black, run);
                index += run;
                isWhite = !isWhite;
            }
        }
        return bits.finish();
    }

    static void ccittVector(String entries, byte[] input) {
        vector(RANDOM.nextBoolean() ? "/CCITTFaxDecode" : "/CCF", entries, input);
        if (input.length > 0) {
            for (int i = 0; i < 2; i++) {
                byte[] corrupt = input.clone();
                corrupt[RANDOM.nextInt(corrupt.length)] ^= (byte) (1 + RANDOM.nextInt(255));
                vector("/CCITTFaxDecode", entries, corrupt);
            }
            vector("/CCITTFaxDecode", entries, java.util.Arrays.copyOf(input, RANDOM.nextInt(input.length)));
        }
    }

    static void ccitt() throws Exception {
        int[] columnValues = {1, 7, 8, 9, 16, 33, 100, 1728, 0, -1, -2, -3, -9};
        for (int i = 0; i < 120; i++) {
            int columns = 1 + RANDOM.nextInt(300);
            int rows = 1 + RANDOM.nextInt(30);
            BufferedImageData image = new BufferedImageData(columns, rows);
            COSDictionary parameters = new COSDictionary();
            parameters.setInt(COSName.COLUMNS, columns);
            parameters.setInt(COSName.ROWS, rows);
            Filter filter = FilterFactory.INSTANCE.getFilter(COSName.CCITTFAX_DECODE);
            ByteArrayOutputStream encoded = new ByteArrayOutputStream();
            filter.encode(new ByteArrayInputStream(image.bytes), encoded, parameters, 0);
            int declaredRows = RANDOM.nextInt(4) == 0 ? rows + RANDOM.nextInt(5) - 2 : rows;
            String entries = "/DecodeParms << /K -1 /Columns " + columns + " /Rows " + declaredRows
                    + (RANDOM.nextBoolean() ? " /BlackIs1 true" : "") + " >>"
                    + (RANDOM.nextInt(4) == 0 ? " /Height " + (rows + RANDOM.nextInt(3)) : "");
            ccittVector(entries, encoded.toByteArray());
        }
        for (int i = 0; i < 150; i++) {
            int columns = 1 + RANDOM.nextInt(300);
            int rows = 1 + RANDOM.nextInt(20);
            int mode = RANDOM.nextInt(3);
            boolean align = RANDOM.nextInt(3) == 0;
            byte[] encoded = oneDimensional(columns, rows, mode > 0, mode == 2, align);
            String entries = "/DecodeParms << /K " + (mode == 2 ? 1 + RANDOM.nextInt(3) : 0) + " /Columns " + columns
                    + " /Rows " + rows + (align ? " /EncodedByteAlign true" : "")
                    + (RANDOM.nextBoolean() ? " /BlackIs1 true" : "") + " >>";
            ccittVector(entries, encoded);
        }
        int[] kValues = {0, 0, 1, -1, 4};
        for (int i = 0; i < 150; i++) {
            int columns = columnValues[RANDOM.nextInt(columnValues.length)];
            String entries = "/DecodeParms << /K " + kValues[RANDOM.nextInt(kValues.length)] + " /Columns " + columns
                    + " /Rows " + RANDOM.nextInt(6) + " >>" + (RANDOM.nextBoolean() ? " /H " + RANDOM.nextInt(6) : "");
            byte[] bytes = randomBytes(RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(3) : RANDOM.nextInt(60));
            if (bytes.length > 2 && RANDOM.nextBoolean()) {
                bytes[0] = 0;
                bytes[1] = (byte) (RANDOM.nextBoolean() ? 1 : 0x10 + RANDOM.nextInt(16));
            }
            vector("/CCITTFaxDecode", entries, bytes);
        }
        vector("/CCITTFaxDecode", "", new byte[0]);
        vector("/CCITTFaxDecode", "", new byte[] {0, 1, 2, 3});
        vector("/CCITTFaxDecode", "/DecodeParms << /K -1 >>", new byte[0]);
        vector("/CCITTFaxDecode", "/DecodeParms << /K -1 /Columns 0 /Rows 4 >>", new byte[] {(byte) 0x80});
    }

    /** A random 1-bit bitmap, rows padded to bytes. */
    static final class BufferedImageData {
        final byte[] bytes;

        BufferedImageData(int columns, int rows) {
            int stride = (columns + 7) / 8;
            bytes = new byte[stride * rows];
            int kind = RANDOM.nextInt(3);
            for (int i = 0; i < bytes.length; i++) {
                bytes[i] = kind == 0 ? (byte) RANDOM.nextInt(256)
                        : (byte) (RANDOM.nextInt(6) == 0 ? RANDOM.nextInt(256) : (kind == 1 ? 0 : 0xff));
            }
        }
    }

    static void images() {
        for (int i = 0; i < 60; i++) {
            int length = RANDOM.nextInt(3) == 0 ? 4090 + RANDOM.nextInt(12) : RANDOM.nextInt(9000);
            byte[] bytes = RANDOM.nextBoolean() ? randomBytes(length) : randomData(length);
            if (bytes.length > 0 && RANDOM.nextInt(4) == 0) {
                bytes[0] = 10;
            }
            int start = bytes.length > 0 && bytes[0] == 10 ? 1 : 0;
            for (int at : new int[] {start, start + 4096}) {
                if (at + 1 < bytes.length && bytes[at] == (byte) 0xff && bytes[at + 1] == (byte) 0xd8) {
                    bytes[at + 1] = 0;
                }
            }
            if (bytes.length > 300 && RANDOM.nextBoolean()) {
                int at = RANDOM.nextInt(bytes.length - 2);
                if (at != start && at != start + 4096) {
                    bytes[at] = (byte) 0xff;
                    bytes[at + 1] = (byte) 0xd8;
                }
            }
            vector(RANDOM.nextBoolean() ? "/DCTDecode" : "/DCT", "", bytes);
        }
        vector("/DCTDecode", "", new byte[0]);
        vector("/DCTDecode", "", new byte[] {10});
        vector("[ /AHx /DCT ]", "", "4142>".getBytes(StandardCharsets.ISO_8859_1));
        for (String name : new String[] {"/JPXDecode", "/JBIG2Decode"}) {
            vector(name, "", new byte[0]);
            vector(name, "", randomBytes(50));
            vector("[ /AHx " + name + " ]", "", "4142>".getBytes(StandardCharsets.ISO_8859_1));
            vector("[ /AHx " + name + " ]", "", "zz".getBytes(StandardCharsets.ISO_8859_1));
        }
        vector("[ /A85 /JBIG2Decode ]", "", "!!!!!".getBytes(StandardCharsets.ISO_8859_1));
        vector("[ /A85 /JBIG2Decode ]", "", "\t".getBytes(StandardCharsets.ISO_8859_1));
    }
}
