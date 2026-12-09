import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Calendar;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.TimeZone;
import java.util.TreeMap;
import java.util.zip.Deflater;

import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSBase;
import org.apache.pdfbox.cos.COSBoolean;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSNull;
import org.apache.pdfbox.cos.COSObject;
import org.apache.pdfbox.cos.COSObjectKey;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.io.IOUtils;
import org.apache.pdfbox.io.MemoryUsageSetting;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDDocumentInformation;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageContentStream;
import org.apache.pdfbox.pdmodel.encryption.AccessPermission;
import org.apache.pdfbox.pdmodel.encryption.StandardProtectionPolicy;
import org.apache.pdfbox.pdmodel.font.PDType1Font;

/**
 * Inputs and expected results for froe's port of PDFBox 2.0.35's
 * pdfparser package (crates/froe/src/tika/pdf/parser).
 *
 * generate <dir>: hand-made PDFs (xref tables, xref streams, object
 * streams, hybrid files, incremental updates, damaged offsets, lengths,
 * keywords, headers, truncations), PDFBox-written ones (plain and
 * encrypted with the empty user password) and byte mutations of them, from
 * fixed seeds.
 *
 * dump <dir>: for every NNNN.pdf, NNNN.expected: what
 * PDDocument.load(stream, "", MemoryUsageSetting.setupMainMemoryOnly())
 * (Tika 1.28.5's call) leaves: the header version, the access permission
 * bytes, the trailer and every parsed object of the pool, canonically; or
 * the exception's kind and class.
 *
 * hashmap <file>: random put/remove/clear/putAll sequences on
 * HashMap<Long, Long> and HashMap<COSObjectKey, Long>, each followed by
 * the map's iteration order (the repairs' results depend on it).
 *
 * reals <file>: number tokens and what new COSFloat(token) holds
 * (floatValue bits, doubleValue bits, longValue) or IO for an IOException.
 */
public class GenPdfParser {
    public static void main(String[] args) throws Exception {
        File dir = new File(args[1]);
        if (args[0].equals("generate")) {
            dir.mkdirs();
            generate(dir);
        } else if (args[0].equals("hashmap")) {
            hashmaps(dir);
        } else if (args[0].equals("reals")) {
            reals(dir);
        } else {
            dump(dir);
        }
    }

    // ------------------------------------------------------------- hashmap

    static String keyText(Object key) {
        if (key instanceof COSObjectKey) {
            COSObjectKey k = (COSObjectKey) key;
            return k.getNumber() + "." + k.getGeneration();
        }
        return key.toString();
    }

    static Object randomKey(Random random, boolean objectKeys, int style, int range, List<Object> used) {
        if (!used.isEmpty() && random.nextInt(4) == 0) {
            return used.get(random.nextInt(used.size()));
        }
        long value;
        switch (style) {
            case 0:
                value = random.nextInt(range);
                break;
            case 1:
                value = random.nextInt(range) * 16L;
                break;
            case 2:
                value = (long) random.nextInt(range) << 32 | random.nextInt(8);
                break;
            default:
                value = random.nextLong() % (range * 1000L);
                break;
        }
        Object key = objectKeys
                ? new COSObjectKey(Math.abs(value) % 100000, random.nextInt(10) < 8 ? 0 : random.nextInt(4))
                : (Object) Long.valueOf(value);
        used.add(key);
        return key;
    }

    static void hashmaps(File file) throws IOException {
        Random random = new Random(20261209L);
        StringBuilder out = new StringBuilder();
        for (int scenario = 0; scenario < 400; scenario++) {
            boolean objectKeys = scenario % 2 == 1;
            int style = random.nextInt(4);
            int range = new int[] {40, 200, 1000, 100000}[random.nextInt(4)];
            int length = 10 + random.nextInt(scenario % 5 == 0 ? 2000 : 300);
            int removals = random.nextInt(5);
            HashMap<Object, Long> map = new HashMap<Object, Long>();
            HashMap<Object, Long> source = new HashMap<Object, Long>();
            List<Object> used = new ArrayList<Object>();
            StringBuilder operations = new StringBuilder(objectKeys ? "K" : "L");
            long counter = 0;
            for (int i = 0; i < length; i++) {
                counter++;
                int choice = random.nextInt(100);
                Object key = randomKey(random, objectKeys, style, range, used);
                if (choice < 60 - removals * 8) {
                    map.put(key, counter);
                    operations.append(" p").append(keyText(key));
                } else if (choice < 80) {
                    map.remove(key);
                    operations.append(" r").append(keyText(key));
                } else if (choice < 94) {
                    source.put(key, counter);
                    operations.append(" s").append(keyText(key));
                } else if (choice < 97) {
                    map.putAll(source);
                    source = new HashMap<Object, Long>();
                    operations.append(" a");
                } else if (choice < 98) {
                    map.clear();
                    operations.append(" c");
                } else if (choice < 99) {
                    map = new HashMap<Object, Long>();
                    operations.append(" n");
                } else {
                    // a burst of puts: deep tree bins
                    for (int j = 0; j < 60; j++) {
                        Object burst = randomKey(random, objectKeys, style, range, used);
                        map.put(burst, counter);
                        operations.append(" p").append(keyText(burst));
                    }
                }
            }
            out.append(operations).append('\n').append('=');
            for (Object key : map.keySet()) {
                out.append(' ').append(keyText(key));
            }
            out.append('\n');
        }
        Files.write(file.toPath(), out.toString().getBytes(StandardCharsets.UTF_8));
    }

    // --------------------------------------------------------------- reals

    static void reals(File file) throws IOException {
        List<String> tokens = new ArrayList<String>(Arrays.asList(
            "0", "1.5", "-1.5", "4.5", "-4.5", "4.99999999", "5.", ".5", "-.5", "+.5", "+1.5", "1e5", "1E5", "1e+5",
            "1e-5", "-0.0", "-0", "0.0", "00.000", "-1e-400", "1e-400", "-1e-50", "1e-50", "1e-40", "-1e-40",
            "1e400", "-1e400", "3.4028235e38", "3.4028236e38", "3.40282357e38", "-3.4028236e38", "1e38", "1e39",
            "9223372036854775807.9", "9223372036854775808", "-9223372036854775809.5", "18446744073709551616.25",
            "123456789012345678901234567890.5", "1e10", "1e19", "1e20", "-1e30", "1.5e30", "2147483648.7",
            "4294967296.1", "-2147483649.9", "1e2147483647", "1e2147483648", "1e-2147483648", "1e-2147483647",
            "0.5e-2147483647", "1e00000000001", "1e000000000001", "1e12345678901", "1e", "1e+", "e5", ".", "-.",
            "1.2.3", "--16.33", "---1", "--", "0.00000-33917698", "0.00-35095424", "0.-262", "0.-", "-12.-1",
            "-12.-", "12.-1", "1-2", "1.5-", "0.0.-1", "1e5.5", "1.e5", "-1.e-5", "0e999999999", "-0e-5",
            "1.00000000000000000000000000001", "0.1", "0.2", "0.3", "16777217", "16777217.0", "33554435.5",
            "1.1754942e-38", "1.17549435e-38", "1.4e-45", "7e-46", "-7.1e-46", "1.401298464324817e-45",
            "2.7182818284590452353602874713527", "1.0000000596046447753906250000000001", "1.00000005960464477539062"));
        Random random = new Random(424242L);
        String alphabet = "0123456789.-+eE";
        for (int i = 0; i < 3000; i++) {
            StringBuilder token = new StringBuilder();
            int length = 1 + random.nextInt(i % 10 == 0 ? 40 : 10);
            for (int j = 0; j < length; j++) {
                char c = j == 0 || random.nextInt(4) > 0 ? alphabet.charAt(random.nextInt(10))
                        : alphabet.charAt(random.nextInt(alphabet.length()));
                token.append(c);
            }
            tokens.add(token.toString());
        }
        StringBuilder out = new StringBuilder();
        for (String token : tokens) {
            out.append(token).append('\t');
            try {
                COSFloat real = new COSFloat(token);
                out.append(Integer.toHexString(Float.floatToRawIntBits(real.floatValue()))).append(' ')
                        .append(Long.toHexString(Double.doubleToRawLongBits(real.doubleValue()))).append(' ')
                        .append(real.longValue());
            } catch (IOException e) {
                out.append("IO");
            } catch (RuntimeException e) {
                out.append("RUNTIME ").append(e.getClass().getName());
            }
            out.append('\n');
        }
        Files.write(file.toPath(), out.toString().getBytes(StandardCharsets.UTF_8));
    }

    // ---------------------------------------------------------------- dump

    static void dump(File dir) throws IOException {
        File[] files = dir.listFiles((d, name) -> name.endsWith(".pdf"));
        Arrays.sort(files);
        for (File file : files) {
            byte[] bytes = Files.readAllBytes(file.toPath());
            String result = describe(bytes);
            String name = file.getName().replace(".pdf", ".expected");
            Files.write(new File(dir, name).toPath(), result.getBytes(StandardCharsets.UTF_8));
        }
    }

    static String describe(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        PDDocument document = null;
        try {
            document = PDDocument.load(new ByteArrayInputStream(bytes), "",
                    MemoryUsageSetting.setupMainMemoryOnly());
            out.append("OK\n");
            out.append("version ").append(Integer.toHexString(
                    Float.floatToRawIntBits(document.getDocument().getVersion()))).append('\n');
            out.append("encrypted ").append(document.isEncrypted()).append('\n');
            out.append("permissions ").append(
                    document.getCurrentAccessPermission().getPermissionBytes()).append('\n');
            out.append("trailer ").append(serialize(document.getDocument().getTrailer())).append('\n');
            TreeMap<String, String> objects = new TreeMap<String, String>();
            for (COSObject object : document.getDocument().getObjects()) {
                if (object.getObject() == null) {
                    continue;
                }
                String key = String.format("%020d %010d", object.getObjectNumber(),
                        object.getGenerationNumber() & 0xffffffffL);
                objects.put(key, "obj " + object.getObjectNumber() + " "
                        + object.getGenerationNumber() + " " + serialize(object.getObject()));
            }
            for (String line : objects.values()) {
                out.append(line).append('\n');
            }
        } catch (Throwable e) {
            out.setLength(0);
            String kind = e instanceof IOException ? "IO" : e instanceof RuntimeException ? "RUNTIME" : "ERROR";
            out.append("ERROR ").append(kind).append(' ').append(e.getClass().getName()).append('\n');
        } finally {
            if (document != null) {
                try {
                    document.close();
                } catch (IOException ignored) {
                    // nothing
                }
            }
        }
        return out.toString();
    }

    static String serialize(COSBase base) throws IOException {
        StringBuilder out = new StringBuilder();
        serialize(base, out);
        return out.toString();
    }

    static void serialize(COSBase base, StringBuilder out) throws IOException {
        if (base == null) {
            out.append("missing");
        } else if (base instanceof COSObject) {
            COSObject object = (COSObject) base;
            out.append('R').append(object.getObjectNumber()).append(',').append(object.getGenerationNumber());
        } else if (base instanceof COSNull) {
            out.append("null");
        } else if (base instanceof COSBoolean) {
            out.append(((COSBoolean) base).getValue());
        } else if (base instanceof COSInteger) {
            out.append('i').append(((COSInteger) base).longValue());
        } else if (base instanceof COSFloat) {
            out.append('f').append(Integer.toHexString(Float.floatToRawIntBits(((COSFloat) base).floatValue())));
        } else if (base instanceof COSName) {
            out.append('/').append(escape(((COSName) base).getName()));
        } else if (base instanceof COSString) {
            out.append('<').append(hex(((COSString) base).getBytes())).append('>');
        } else if (base instanceof COSArray) {
            out.append('[');
            for (COSBase element : (COSArray) base) {
                out.append(' ');
                serialize(element, out);
            }
            out.append(" ]");
        } else if (base instanceof COSDictionary) {
            out.append("<<");
            for (Map.Entry<COSName, COSBase> entry : ((COSDictionary) base).entrySet()) {
                out.append(" /").append(escape(entry.getKey().getName())).append(' ');
                serialize(entry.getValue(), out);
            }
            out.append(" >>");
            if (base instanceof COSStream) {
                InputStream raw = ((COSStream) base).createRawInputStream();
                out.append(" stream ").append(hex(IOUtils.toByteArray(raw)));
                raw.close();
            }
        } else {
            out.append("?").append(base.getClass().getName());
        }
    }

    static String escape(String text) {
        StringBuilder out = new StringBuilder();
        for (char c : text.toCharArray()) {
            if (c > 0x20 && c < 0x7f && c != '\\') {
                out.append(c);
            } else {
                out.append(String.format("\\u%04x", (int) c));
            }
        }
        return out.toString();
    }

    static String hex(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        for (byte b : bytes) {
            out.append(String.format("%02x", b & 0xff));
        }
        return out.toString();
    }

    // ------------------------------------------------------------ generate

    static int counter = 0;

    static void write(File dir, byte[] bytes) throws IOException {
        Files.write(new File(dir, String.format("%04d.pdf", counter++)).toPath(), bytes);
    }

    static byte[] latin1(String text) {
        return text.getBytes(StandardCharsets.ISO_8859_1);
    }

    /** A hand-made PDF: objects at recorded offsets, then an xref section. */
    static class Builder {
        final ByteArrayOutputStream out = new ByteArrayOutputStream();
        final TreeMap<Integer, Integer> offsets = new TreeMap<Integer, Integer>();

        Builder raw(String text) {
            byte[] bytes = latin1(text);
            out.write(bytes, 0, bytes.length);
            return this;
        }

        Builder raw(byte[] bytes) {
            out.write(bytes, 0, bytes.length);
            return this;
        }

        int size() {
            return out.size();
        }

        Builder object(int number, String body) {
            offsets.put(number, size());
            return raw(number + " 0 obj\n" + body + "\nendobj\n");
        }

        Builder stream(int number, String dictionary, byte[] data) {
            offsets.put(number, size());
            raw(number + " 0 obj\n<< " + dictionary + " /Length " + data.length + " >>\nstream\n");
            raw(data);
            return raw("\nendstream\nendobj\n");
        }

        int xrefTable() {
            int position = size();
            int count = offsets.lastKey() + 1;
            raw("xref\n0 " + count + "\n0000000000 65535 f \n");
            for (int i = 1; i < count; i++) {
                Integer offset = offsets.get(i);
                raw(offset == null ? "0000000000 65535 f \n" : String.format("%010d 00000 n \n", offset));
            }
            return position;
        }

        void trailer(String dictionary, int startxref) {
            raw("trailer\n<< " + dictionary + " >>\nstartxref\n" + startxref + "\n%%EOF\n");
        }

        byte[] bytes() {
            return out.toByteArray();
        }
    }

    static final String CONTENT = "BT /F1 12 Tf 72 700 Td (Hello, world) Tj ET";

    /** The usual five objects: catalog, pages, page, content, font. */
    static void basicObjects(Builder b) {
        b.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
        b.object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        b.object(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R "
                + "/Resources << /Font << /F1 5 0 R >> >> >>");
        b.stream(4, "", latin1(CONTENT));
        b.object(5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    }

    static byte[] classic(String header, String extraObjects) {
        Builder b = new Builder();
        b.raw(header);
        basicObjects(b);
        if (extraObjects != null) {
            b.raw(extraObjects);
        }
        int xref = b.xrefTable();
        b.trailer("/Size " + (b.offsets.lastKey() + 1) + " /Root 1 0 R", xref);
        return b.bytes();
    }

    static byte[] deflate(byte[] data) {
        Deflater deflater = new Deflater();
        deflater.setInput(data);
        deflater.finish();
        byte[] buffer = new byte[data.length * 2 + 64];
        int length = deflater.deflate(buffer);
        deflater.end();
        return Arrays.copyOf(buffer, length);
    }

    static byte[] be(long value, int width) {
        byte[] bytes = new byte[width];
        for (int i = width - 1; i >= 0; i--) {
            bytes[i] = (byte) value;
            value >>= 8;
        }
        return bytes;
    }

    /**
     * Objects 2, 3 and 5 in an object stream (6), the rest plain, indexed
     * by an xref stream (7); variants: compressed or not, hybrid.
     */
    static byte[] objectStreams(boolean compress, boolean hybrid, String objStmExtra, int[] widths) throws IOException {
        Builder b = new Builder();
        b.raw("%PDF-1.5\n%âãÏÓ\n");
        b.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
        b.stream(4, "", latin1(CONTENT));
        String[] bodies = {"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Name (n\\051) >>"};
        int[] numbers = {2, 3, 5};
        StringBuilder head = new StringBuilder();
        StringBuilder body = new StringBuilder();
        for (int i = 0; i < 3; i++) {
            head.append(numbers[i]).append(' ').append(body.length()).append(' ');
            body.append(bodies[i]).append('\n');
        }
        byte[] data = latin1(head.toString() + body);
        int first = head.length();
        byte[] encoded = compress ? deflate(data) : data;
        b.stream(6, "/Type /ObjStm /N 3 /First " + first + (compress ? " /Filter /FlateDecode" : "")
                + (objStmExtra == null ? "" : objStmExtra), encoded);
        int xrefPosition = b.size();
        int[] w = widths == null ? new int[] {1, 2, 1} : widths;
        ByteArrayOutputStream rows = new ByteArrayOutputStream();
        for (int number = 0; number <= 7; number++) {
            int type;
            long field2;
            long field3;
            if (number == 0) {
                type = 0; field2 = 0; field3 = 255;
            } else if (number == 2 || number == 3 || number == 5) {
                type = 2; field2 = 6; field3 = number == 2 ? 0 : number == 3 ? 1 : 2;
            } else if (number == 7) {
                type = 1; field2 = xrefPosition; field3 = 0;
            } else {
                type = 1; field2 = b.offsets.get(number); field3 = 0;
            }
            rows.write(be(type, w[0]));
            rows.write(be(field2, w[1]));
            rows.write(be(field3, w[2]));
        }
        byte[] table = compress ? deflate(rows.toByteArray()) : rows.toByteArray();
        if (hybrid) {
            b.offsets.put(7, xrefPosition);
            b.raw("7 0 obj\n<< /Type /XRef /Size 8 /W [" + w[0] + " " + w[1] + " " + w[2] + "] /Root 1 0 R"
                    + (compress ? " /Filter /FlateDecode" : "") + " /Length " + table.length + " >>\nstream\n");
            b.raw(table).raw("\nendstream\nendobj\n");
            // the table lists only the uncompressed objects; /XRefStm adds the rest
            int tablePosition = b.size();
            b.raw("xref\n0 8\n0000000000 65535 f \n" + String.format("%010d 00000 n \n", b.offsets.get(1))
                    + "0000000000 65535 f \n0000000000 65535 f \n"
                    + String.format("%010d 00000 n \n", b.offsets.get(4))
                    + "0000000000 65535 f \n"
                    + String.format("%010d 00000 n \n", b.offsets.get(6))
                    + String.format("%010d 00000 n \n", xrefPosition));
            b.trailer("/Size 8 /Root 1 0 R /XRefStm " + xrefPosition, tablePosition);
        } else {
            b.raw("7 0 obj\n<< /Type /XRef /Size 8 /W [" + w[0] + " " + w[1] + " " + w[2] + "] /Root 1 0 R"
                    + " /ID [<0123456789abcdef0123456789abcdef> <0123456789abcdef0123456789abcdef>]"
                    + (compress ? " /Filter /FlateDecode" : "") + " /Length " + table.length + " >>\nstream\n");
            b.raw(table).raw("\nendstream\nendobj\nstartxref\n" + xrefPosition + "\n%%EOF\n");
        }
        return b.bytes();
    }

    /** An incremental update: page content replaced, info added, /Prev chain. */
    static byte[] incremental(String prevValue) {
        byte[] base = classic("%PDF-1.4\n", null);
        Builder b = new Builder();
        b.raw(base);
        int firstXref = new String(base, StandardCharsets.ISO_8859_1).lastIndexOf("xref\n0 ");
        b.stream(4, "", latin1("BT /F1 10 Tf 72 650 Td (Updated) Tj ET"));
        b.object(6, "<< /Title (Updated title) /Producer (froe) >>");
        int xref = b.size();
        b.raw("xref\n0 1\n0000000000 65535 f \n4 1\n" + String.format("%010d 00000 n \n", b.offsets.get(4))
                + "6 1\n" + String.format("%010d 00000 n \n", b.offsets.get(6)));
        b.trailer("/Size 7 /Root 1 0 R /Info 6 0 R /Prev " + (prevValue == null ? String.valueOf(firstXref) : prevValue),
                xref);
        return b.bytes();
    }

    static byte[] pdfbox(int pages, boolean info, StandardProtectionPolicy policy) throws IOException {
        PDDocument document = new PDDocument();
        for (int i = 0; i < pages; i++) {
            PDPage page = new PDPage();
            document.addPage(page);
            PDPageContentStream content = new PDPageContentStream(document, page);
            content.beginText();
            content.setFont(i % 2 == 0 ? PDType1Font.HELVETICA : PDType1Font.TIMES_ROMAN, 12);
            content.newLineAtOffset(72, 700);
            content.showText("Page " + (i + 1) + " says hello (with parentheses) and \\ backslash");
            content.endText();
            content.close();
        }
        if (info) {
            PDDocumentInformation information = document.getDocumentInformation();
            information.setTitle("A title");
            information.setAuthor("An author");
            Calendar date = Calendar.getInstance(TimeZone.getTimeZone("UTC"));
            date.setTimeInMillis(1700000000000L);
            information.setCreationDate(date);
        }
        if (policy != null) {
            document.protect(policy);
        }
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        document.save(out);
        document.close();
        return out.toByteArray();
    }

    static StandardProtectionPolicy policy(int keyLength, boolean aes) {
        AccessPermission permission = new AccessPermission();
        permission.setCanPrint(false);
        StandardProtectionPolicy policy = new StandardProtectionPolicy("owner", "", permission);
        policy.setEncryptionKeyLength(keyLength);
        policy.setPreferAES(aes);
        return policy;
    }

    static byte[] replace(byte[] bytes, String from, String to) {
        String text = new String(bytes, StandardCharsets.ISO_8859_1);
        return latin1(text.replace(from, to));
    }

    static byte[] replaceFirst(byte[] bytes, String from, String to) {
        String text = new String(bytes, StandardCharsets.ISO_8859_1);
        int index = text.indexOf(from);
        if (index < 0) {
            return bytes;
        }
        return latin1(text.substring(0, index) + to + text.substring(index + from.length()));
    }

    static byte[] concat(byte[] a, byte[] b) {
        byte[] out = Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, out, a.length, b.length);
        return out;
    }

    static List<byte[]> handMade() throws IOException {
        List<byte[]> cases = new ArrayList<byte[]>();
        byte[] plain = classic("%PDF-1.4\n", null);
        cases.add(plain);
        // headers
        for (String header : new String[] {"%PDF-1.7\n", "%PDF-2.0\n", "%PDF-1.4abc\n", "%PDF-\n", "%PDF-NaN\n",
            "%PDF-1e5\n", "%PDF-1-4\n", "%PDF--.5\n", "garbage%PDF-1.3\n", "junk line\n%PDF-1.6\n",
            "\n\n%PDF-1.1\n", "%FDF-1.2\n", "no header\n1 2\n", "%PDF-12.3\n", "%PDF-1.\u0085\n", "%PDF-+1.\n",
            "%PDF-1.4\r\n%âãÏÓ\r\n", "%PDF-1.4\r"}) {
            cases.add(classic(header, null));
        }
        // wrong startxref values
        String text = new String(plain, StandardCharsets.ISO_8859_1);
        int startxref = Integer.parseInt(text.substring(text.lastIndexOf("startxref\n") + 10, text.lastIndexOf("\n%%EOF")));
        for (int delta : new int[] {-1, 1, -7, 5, 100, -200, 100000}) {
            cases.add(replace(plain, "startxref\n" + startxref, "startxref\n" + (startxref + delta)));
        }
        cases.add(replace(plain, "startxref\n" + startxref, "startxref\n0"));
        cases.add(replace(plain, "startxref\n" + startxref, "startxref\n-5"));
        cases.add(replace(plain, "startxref\n" + startxref, "startxref\nabc"));
        cases.add(replace(plain, "startxref", "startXref"));
        cases.add(replace(plain, "%%EOF", ""));
        cases.add(replace(plain, "%%EOF", "%%EOF\n%%EOF\ngarbage"));
        // xref entries off by some bytes
        for (int delta : new int[] {-1, 1, 2, -3, 10}) {
            String shifted = String.format("%010d", Integer.parseInt(text.substring(text.indexOf("0000000000 65535 f \n") + 20,
                    text.indexOf("0000000000 65535 f \n") + 30)) + delta);
            cases.add(replaceFirst(plain, text.substring(text.indexOf("0000000000 65535 f \n") + 20,
                    text.indexOf("0000000000 65535 f \n") + 30), shifted));
        }
        cases.add(replace(plain, " 00000 n ", " 00001 n "));
        cases.add(replace(plain, "0 6\n", "0 7\n"));
        cases.add(replace(plain, "0 6\n", "0 5\n"));
        cases.add(replace(plain, "0 6\n", "1 6\n"));
        cases.add(replace(plain, "0 6\n", "0 6 junk\n"));
        cases.add(replace(plain, "65535 f \n", "65535 x \n"));
        cases.add(replace(plain, "trailer\n", "trailer"));
        cases.add(replace(plain, "trailer\n", ""));
        cases.add(replace(plain, "/Root 1 0 R", ""));
        cases.add(replace(plain, "/Root 1 0 R", "/Root 9 0 R"));
        cases.add(replace(plain, "/Root 1 0 R", "/Root 5 0 R"));
        cases.add(replace(plain, "/Root 1 0 R", "/Root null"));
        cases.add(replace(plain, "/Root 1 0 R", "/Root << /Type /Catalog >>"));
        // stream lengths
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length " + (CONTENT.length() - 5)));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length " + (CONTENT.length() + 5)));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length 0"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length -3"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length 99999"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), ""));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length 9 0 R"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length 4.5"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length (x)"));
        cases.add(replace(plain, "/Length " + CONTENT.length(), "/Length 1 0 R"));
        cases.add(replace(plain, "\nendstream", "endstream"));
        cases.add(replace(plain, "\nendstream", "\r\nendstream"));
        cases.add(replace(plain, "\nendstream", "\rendstream"));
        cases.add(replace(plain, "\nendstream\nendobj", "\nendobj"));
        cases.add(replace(plain, "\nendstream\nendobj", "\nendstreamendobj"));
        cases.add(replace(plain, "\nendstream\nendobj", "\nendstream\nendstream\nendobj"));
        cases.add(replace(replace(plain, "/Length " + CONTENT.length(), "/Length 3"), "\nendstream\nendobj", "\nendobj"));
        cases.add(replace(plain, "stream\nBT", "stream\r\nBT"));
        cases.add(replace(plain, "stream\nBT", "stream  \nBT"));
        cases.add(replace(plain, "stream\nBT", "stream\rBT"));
        // indirect length, defined later in the file
        Builder b = new Builder();
        b.raw("%PDF-1.4\n");
        b.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
        b.object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        b.object(3, "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>");
        b.offsets.put(4, b.size());
        b.raw("4 0 obj\n<< /Length 5 0 R >>\nstream\n" + CONTENT + "\nendstream\nendobj\n");
        b.object(5, String.valueOf(CONTENT.length()));
        int xref = b.xrefTable();
        b.trailer("/Size 6 /Root 1 0 R", xref);
        byte[] indirect = b.bytes();
        cases.add(indirect);
        cases.add(replace(indirect, "5 0 obj\n" + CONTENT.length(), "5 0 obj\nnull"));
        cases.add(replace(indirect, "5 0 obj\n" + CONTENT.length(), "5 0 obj\n/Name"));
        // missing endobj, garbage between objects, wrong object numbers
        cases.add(replaceFirst(plain, "endobj\n", ""));
        cases.add(replace(plain, "endobj\n", "endobj\ngarbage % comment\n"));
        cases.add(replaceFirst(plain, "2 0 obj", "7 0 obj"));
        cases.add(replaceFirst(plain, "2 0 obj", "2 1 obj"));
        cases.add(replaceFirst(plain, "3 0 obj", "3 0 ob"));
        cases.add(replace(plain, "/Kids [3 0 R]", "/Kids [3 0 R 3 0 R 9 0 R 7]"));
        cases.add(replace(plain, "/Kids [3 0 R]", "/Kids 3 0 R"));
        cases.add(replace(plain, "/Type /Pages /Kids", "/Kids"));
        cases.add(replace(plain, "<< /Type /Catalog", "<< /Typ /Catalog"));
        cases.add(replace(plain, "/Pages 2 0 R >>", "/Pages 2 0 R"));
        cases.add(replace(plain, "/Pages 2 0 R", "/Pages 5 0 R"));
        cases.add(replace(plain, "/Pages 2 0 R", "/Pages [2 0 R]"));
        // syntax corners inside objects
        String odd = "6 0 obj\n<< /S (a\\(b\\)c\\\\ \\101\\7\\0123 \\n\\r\\t\\b\\f \\x \\\n end) /H <41 42 4> /H2 <4g1> "
                + "/N /A#42#4 /N2 /#e2#82#ac /N3 /é /I 2147483648 /I2 99999999999999999999 /F -.5 /F2 1.5e3 "
                + "/F3 --2 /F4 0.-5 /F5 1e400 /B true /B2 false /Nu null /A [1 2 R 3 4 0 R /x (y) [<<>>] 5 -6 0 R] "
                + "/Bad 1.5 0 R /Neg -1 0 R /Big 1 70000 R /E [] /D << >> >>\nendobj\n";
        cases.add(replace(plain, "xref\n", odd + "xref\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\n(an unterminated string\nendobj\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\n<< /K [1 2 3 >>\nendobj\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\n<< /K 1 2 /L 3 >>\nendobj\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\n<< /K /V garbage /L 3 >>\nendobj\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\n<41 42\nendobj\n"));
        cases.add(classic("%PDF-1.4\n", "6 0 obj\nfalsy\nendobj\n"));
        cases.add(replace(classic("%PDF-1.4\n", "6 0 obj\n<< /Odd (x) >>\nendobj\n"), "/Root 1 0 R", "/Root 1 0 R /Info 6 0 R"));
        // incremental updates and /Prev problems
        cases.add(incremental(null));
        cases.add(incremental("12345"));
        cases.add(incremental("-4"));
        cases.add(incremental("0"));
        byte[] looped = incremental(null);
        String loopedText = new String(looped, StandardCharsets.ISO_8859_1);
        int lastXref = loopedText.lastIndexOf("xref\n0 1");
        cases.add(replace(looped, "/Prev " + loopedText.substring(loopedText.indexOf("/Prev ") + 6,
                loopedText.indexOf(" >>", loopedText.indexOf("/Prev "))), "/Prev " + lastXref));
        // object streams and xref streams
        cases.add(objectStreams(false, false, null, null));
        cases.add(objectStreams(true, false, null, null));
        cases.add(objectStreams(true, true, null, null));
        cases.add(objectStreams(false, true, null, null));
        cases.add(objectStreams(false, false, null, new int[] {1, 4, 2}));
        cases.add(objectStreams(false, false, null, new int[] {0, 3, 1}));
        byte[] streams = objectStreams(false, false, null, null);
        cases.add(replace(streams, "/W [1 2 1]", "/W [1 2]"));
        cases.add(replace(streams, "/W [1 2 1]", "/W [1 -2 1]"));
        cases.add(replace(streams, "/Size 8 /W", "/Index [0 4 4 4] /Size 8 /W"));
        cases.add(replace(streams, "/Size 8 /W", "/Index [0 3] /Size 8 /W"));
        cases.add(replace(streams, "/Size 8 /W", "/Index [0] /Size 8 /W"));
        cases.add(replace(streams, "/Type /ObjStm /N 3", "/Type /ObjStm /N 2"));
        cases.add(replace(streams, "/Type /ObjStm /N 3", "/Type /ObjStm /N 5"));
        cases.add(replace(streams, "/Type /ObjStm /N 3", "/Type /ObjStm"));
        cases.add(replace(streams, "/First ", "/First 1"));
        cases.add(replace(streams, "/First ", "/Frst "));
        cases.add(replace(streams, "/Type /XRef", "/Type /XReff"));
        byte[] streamText = streams;
        String st = new String(streamText, StandardCharsets.ISO_8859_1);
        int sx = st.lastIndexOf("startxref\n");
        String sxValue = st.substring(sx + 10, st.lastIndexOf("\n%%EOF"));
        cases.add(replace(streams, "startxref\n" + sxValue, "startxref\n" + (Integer.parseInt(sxValue) - 3)));
        cases.add(replace(streams, "startxref\n" + sxValue, "startxref\n" + (Integer.parseInt(sxValue) + 9)));
        cases.add(replace(objectStreams(true, false, null, null), "/Filter /FlateDecode /Length", "/Length"));
        // truncations of each kind of file
        for (byte[] whole : new byte[][] {plain, streams, incremental(null), objectStreams(true, true, null, null)}) {
            for (int cut : new int[] {0, 3, 9, 20, whole.length / 3, whole.length / 2, whole.length - 30, whole.length - 8,
                whole.length - 1}) {
                cases.add(Arrays.copyOf(whole, Math.max(0, cut)));
            }
        }
        // garbage in front, after, no xref at all (rebuilt), duplicates
        cases.add(concat(latin1("JUNK JUNK JUNK\n"), plain));
        cases.add(concat(plain, latin1("\ntrailing garbage 12 0 obj\n")));
        String noXref = text.substring(0, text.indexOf("xref\n"));
        cases.add(latin1(noXref + "trailer\n<< /Size 6 /Root 1 0 R /Info 1 0 R >>\n%%EOF\n"));
        cases.add(latin1(noXref));
        cases.add(latin1(noXref + "6 0 obj\n<< /Title (t) /Author (a) >>\nendobj\ntrailer\n<< /Root 1 0 R /Info 6 0 R >>\n"));
        cases.add(latin1(noXref + "6 0 obj\n<< /Title (t) >>\nendobj\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R /V 2 >>\nendobj\n"));
        cases.add(latin1(noXref.replace("/Type /Pages /Kids [3 0 R] /Count 1", "/Type /Pages /Kids [3 0 R 8 0 R 2 0 R 4] /Count 9")));
        String streamsNoXref = st.substring(0, st.indexOf("7 0 obj\n<< /Type /XRef"));
        cases.add(latin1(streamsNoXref));
        cases.add(latin1(streamsNoXref.replace("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n", "")
                .replace("/Type /Pages", "/Type /Catalog /Pages 2 0 R /Sub /Pages")));
        // PDFBox-written documents
        cases.add(pdfbox(1, false, null));
        cases.add(pdfbox(3, true, null));
        cases.add(pdfbox(2, true, policy(40, false)));
        cases.add(pdfbox(2, true, policy(128, false)));
        cases.add(pdfbox(2, true, policy(128, true)));
        cases.add(pdfbox(2, true, policy(256, true)));
        return cases;
    }

    // ------------------------------------------------------------- repairs

    /** An object with any number and generation, recorded by its key text. */
    static int put(Builder b, Map<String, Integer> at, long number, int generation, String body) {
        int offset = b.size();
        at.put(number + " " + generation, offset);
        b.raw(number + " " + generation + " obj\n" + body + "\nendobj\n");
        return offset;
    }

    /** An xref table from explicit "number generation offset" rows, then the trailer. */
    static void table(Builder b, long[][] rows, String trailer) {
        int position = b.size();
        StringBuilder text = new StringBuilder("xref\n0 1\n0000000000 65535 f \n");
        for (long[] row : rows) {
            text.append(row[0]).append(" 1\n")
                    .append(String.format("%010d %05d n \n", row[2], row[1]));
        }
        b.raw(text.toString());
        b.trailer(trailer, position);
    }

    /** Pages 2, page 3, content 4, font 5 (no catalog). */
    static void pageObjects(Builder b, Map<String, Integer> at) {
        put(b, at, 2, 0, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        put(b, at, 3, 0, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R "
                + "/Resources << /Font << /F1 5 0 R >> >> >>");
        at.put("4 0", b.size());
        b.stream(4, "", latin1(CONTENT));
        put(b, at, 5, 0, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    }

    /**
     * Candidates for the brute-force trailer: fillers first (so the map's
     * table has 128 bins), then catalogs and infos whose keys
     * (k << 28, k) all hash to 0 (a treeified bin), and same-number
     * catalogs whose comparison is not transitive.
     */
    static byte[] ties(int order, boolean table) {
        Builder b = new Builder();
        Map<String, Integer> at = new HashMap<String, Integer>();
        b.raw("%PDF-1.4\n");
        for (int i = 0; i < 60; i++) {
            put(b, at, 1000 + i * 37L, i % 10, "<< /Filler " + i + " >>");
        }
        pageObjects(b, at);
        for (int step = 1; step <= 9; step++) {
            int k = order == 0 ? step : 10 - step;
            long number = ((long) k) << 28;
            put(b, at, number, k, "<< /Type /Catalog /Pages 2 0 R /Mark " + k + " >>");
            put(b, at, number, 0, "<< /Title (info " + k + ") /Mark " + k + " >>");
        }
        put(b, at, 7, 0, "<< /Type /Catalog /Pages 2 0 R /Mark 70 >>");
        put(b, at, 1, 3, "<< /Type /Catalog /Pages 2 0 R /Mark 13 >>");
        put(b, at, 1, 0, "<< /Type /Catalog /Pages 2 0 R /Mark 10 >>");
        put(b, at, 6, 0, "<< /Author (six) >>");
        if (table) {
            // every row points one object further: each key is corrected
            List<String> keys = new ArrayList<String>(at.keySet());
            java.util.Collections.sort(keys);
            long[][] rows = new long[keys.size()][];
            for (int i = 0; i < keys.size(); i++) {
                String[] parts = keys.get(i).split(" ");
                String target = keys.get((i + 1) % keys.size());
                rows[i] = new long[] {Long.parseLong(parts[0]), 0, at.get(target)};
            }
            table(b, rows, "/Size 9 /Root 1 0 R");
        } else {
            b.raw("%%EOF\n");
        }
        return b.bytes();
    }

    /**
     * validateXrefOffsets corrections: rows whose offsets hold other
     * objects (several copies of one object, higher generations), so the
     * corrected pointers depend on the map's iteration order.
     */
    static byte[] corrections(int variant) {
        Builder b = new Builder();
        Map<String, Integer> at = new HashMap<String, Integer>();
        b.raw("%PDF-1.4\n");
        put(b, at, 1, 0, "<< /Type /Catalog /Pages 2 0 R /Refs [6 0 R 7 0 R 8 0 R 9 0 R 10 0 R 10 2 R 11 0 R "
                + "12 0 R 805306368 0 R 805306368 9 R] >>");
        pageObjects(b, at);
        int a = put(b, at, 9, 0, "<< /Copy (A) >>");
        int c = put(b, at, 9, 0, "<< /Copy (B) >>");
        int d = put(b, at, 9, 0, "<< /Copy (C) >>");
        int gen = put(b, at, 10, 2, "<< /Gen 2 >>");
        int[] big = new int[4];
        for (int i = 0; i < 4; i++) {
            big[i] = put(b, at, 805306368L, 9, "<< /Big " + i + " >>");
        }
        List<long[]> rows = new ArrayList<long[]>();
        for (String key : new String[] {"1 0", "2 0", "3 0", "4 0", "5 0"}) {
            rows.add(new long[] {Long.parseLong(key.split(" ")[0]), 0, at.get(key)});
        }
        rows.add(new long[] {6, 0, a});
        rows.add(new long[] {7, 0, c});
        rows.add(new long[] {8, 0, d});
        rows.add(new long[] {10, 0, gen});
        rows.add(new long[] {11, 0, c});
        rows.add(new long[] {12, 0, at.get("3 0")});
        if (variant > 0) {
            rows.add(new long[] {9, 0, variant > 1 ? a : d});
        }
        for (int i = 0; i < 8; i++) {
            rows.add(new long[] {(((long) (i + 1)) << 28), i % 9, big[i % 4]});
        }
        table(b, rows.toArray(new long[0][]), "/Size 13 /Root 1 0 R");
        return b.bytes();
    }

    /** A page tree whose objects are shared, repaired by checkPages after a rebuild. */
    static byte[] aliased(String pages, String extra) {
        Builder b = new Builder();
        Map<String, Integer> at = new HashMap<String, Integer>();
        b.raw("%PDF-1.4\n");
        put(b, at, 1, 0, "<< /Type /Catalog /Pages " + pages + " >>");
        put(b, at, 3, 0, "<< /Type /Page /MediaBox [0 0 612 792] /Contents 4 0 R >>");
        at.put("4 0", b.size());
        b.stream(4, "", latin1(CONTENT));
        if (extra != null) {
            b.raw(extra);
        }
        b.raw("%%EOF\n");
        return b.bytes();
    }

    /** An object stream (6) with the given objects, a plain content stream 4, then the tail. */
    static byte[] streamed(long[] numbers, String[] bodies, String plain, String tail) {
        Builder b = new Builder();
        b.raw("%PDF-1.5\n");
        b.stream(4, "", latin1(CONTENT));
        if (plain != null) {
            b.raw(plain);
        }
        StringBuilder head = new StringBuilder();
        StringBuilder body = new StringBuilder();
        for (int i = 0; i < numbers.length; i++) {
            head.append(numbers[i]).append(' ').append(body.length()).append(' ');
            body.append(bodies[i]).append('\n');
        }
        b.stream(6, "/Type /ObjStm /N " + numbers.length + " /First " + head.length(),
                latin1(head.toString() + body));
        b.raw(tail);
        return b.bytes();
    }

    /** An xref stream (7) for objects 1..max: compressed ones in stream 6, others at their offsets. */
    static String xrefStream(byte[] prefix, long[] compressed, int max) throws IOException {
        String text = new String(prefix, StandardCharsets.ISO_8859_1);
        ByteArrayOutputStream rows = new ByteArrayOutputStream();
        int position = prefix.length;
        for (int number = 0; number <= max; number++) {
            int index = -1;
            for (int i = 0; i < compressed.length; i++) {
                if (compressed[i] == number) {
                    index = i;
                }
            }
            int found = text.indexOf("\n" + number + " 0 obj");
            if (index >= 0) {
                rows.write(be(2, 1));
                rows.write(be(6, 2));
                rows.write(be(index, 1));
            } else if (number == max) {
                rows.write(be(1, 1));
                rows.write(be(position, 2));
                rows.write(be(0, 1));
            } else if (found >= 0) {
                rows.write(be(1, 1));
                rows.write(be(found + 1, 2));
                rows.write(be(0, 1));
            } else {
                rows.write(be(0, 1));
                rows.write(be(0, 2));
                rows.write(be(0, 1));
            }
        }
        byte[] table = rows.toByteArray();
        return max + " 0 obj\n<< /Type /XRef /Size " + (max + 1) + " /W [1 2 1] /Root 1 0 R /Length "
                + table.length + " >>\nstream\n" + new String(table, StandardCharsets.ISO_8859_1)
                + "\nendstream\nendobj\nstartxref\n" + position + "\n%%EOF\n";
    }

    /** Objects 2, 3 and 5 in an uncompressed object stream whose offset of 2 is given. */
    static byte[] skipping(String offsetOfTwo, boolean compress) throws IOException {
        Builder b = new Builder();
        b.raw("%PDF-1.5\n");
        b.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
        b.stream(4, "", latin1(CONTENT));
        String[] bodies = {"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"};
        StringBuilder body = new StringBuilder();
        String[] offsets = new String[3];
        for (int i = 0; i < 3; i++) {
            offsets[i] = String.valueOf(body.length());
            body.append(bodies[i]).append('\n');
        }
        offsets[0] = offsetOfTwo;
        String head = "2 " + offsets[0] + " 3 " + offsets[1] + " 5 " + offsets[2] + " ";
        byte[] data = latin1(head + body);
        b.stream(6, "/Type /ObjStm /N 3 /First " + head.length() + (compress ? " /Filter /FlateDecode" : ""),
                compress ? deflate(data) : data);
        byte[] prefix = b.bytes();
        return concat(prefix, latin1(xrefStream(prefix, new long[] {2, 3, 5}, 7)));
    }

    /**
     * Object streams read again: 9 is listed with the body `endobj`, which
     * parses to Java `null`, so each reference to 9 parses stream 6 again
     * and every object in it (the catalog included) gets a new object.
     */
    static List<byte[]> rereads() throws IOException {
        List<byte[]> cases = new ArrayList<byte[]>();
        String direct = "<< /Type /Catalog /Pages << /Type /Pages /Kids [3 0 R 3 0 R 9 0 R 10 0 R] /Count 9 >> /Z 9 0 R >>";
        String page = "<< /Type /Page /Contents 4 0 R /Again 9 0 R >>";
        long[] numbers = {1, 3, 9};
        cases.add(streamed(numbers, new String[] {direct, page, "endobj"}, null, "%%EOF\n"));
        byte[] prefix = streamed(numbers, new String[] {direct, page, "endobj"}, null, "");
        cases.add(concat(prefix, latin1(xrefStream(prefix, numbers, 7))));
        cases.add(streamed(new long[] {1, 2, 3, 9}, new String[] {"<< /Type /Catalog /Pages 2 0 R /Z 9 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 3 0 R 9 0 R] /Count 5 /Z 9 0 R >>", page, "endobj"}, null, "%%EOF\n"));
        cases.add(streamed(numbers, new String[] {"<< /Type /Catalog /Pages << /Kids [3 0 R] >> /Z 9 0 R >>", page,
            "endobj"}, "10 0 obj\n<< /Title (ten) /Z 9 0 R >>\nendobj\n", "%%EOF\n"));
        cases.add(streamed(numbers, new String[] {direct, "<< /Type /Pages /Kids [3 0 R] >>", "endobj"}, null,
            "%%EOF\n"));
        cases.add(streamed(numbers, new String[] {"<< /Type /Catalog /Pages 9 0 R >>", page, "endobj"}, null,
            "%%EOF\n"));
        return cases;
    }

    static List<byte[]> repairs() throws IOException {
        List<byte[]> cases = new ArrayList<byte[]>();
        // HashMap order: brute-force trailer candidates, corrected xref rows
        cases.add(ties(0, false));
        cases.add(ties(1, false));
        cases.add(ties(0, true));
        cases.add(ties(1, true));
        for (int variant = 0; variant < 3; variant++) {
            cases.add(corrections(variant));
        }
        // object streams found by the brute-force search, several of them
        byte[] two = streamed(new long[] {1, 2, 3}, new String[] {"<< /Type /Catalog /Pages 2 0 R /Mark 1 >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Contents 4 0 R >>"},
            "8 0 obj\n<< /Type /ObjStm /N 2 /First 9 /Length 71 >>\nstream\n1 0 9 42 << /Type /Catalog /Pages 2 0 R /Mark 8 >>\n<< /Title (nine) >>\n\nendstream\nendobj\n",
            "%%EOF\n");
        cases.add(two);
        // checkPages on shared objects (rebuilt trailers)
        cases.add(aliased("2 0 R", "2 0 obj\n<< /Type /Pages /Kids [3 0 R 2 0 R 3 0 R 9 0 R] /Count 7 >>\nendobj\n"));
        cases.add(aliased("2 0 R", "2 0 obj\n<< /Type /Pages /Kids 8 0 R >>\nendobj\n"
                + "8 0 obj\n[9 0 R 3 0 R 10 0 R 3 0 R]\nendobj\n"
                + "9 0 obj\n<< /Type /Pages /Kids 8 0 R /Count 0 >>\nendobj\n"
                + "10 0 obj\n<< /Type /Pages /Kids [3 0 R 9 0 R] >>\nendobj\n"));
        cases.add(aliased("1 0 R", "1 0 obj\n<< /Type /Catalog /Pages 1 0 R /Kids [3 0 R 1 0 R] >>\nendobj\n"));
        cases.add(aliased("<< /Type /Pages /Kids [3 0 R (a) <FEFF0061> (a) 1 1.0 2.5 2.50 /N null [3 0 R] << >> 3 0 R 2147483648 0] >>",
                null));
        cases.add(aliased("2 0 R", "2 0 obj\n<< /Type /Pages /Kids [3 0 R 11 0 R 12 0 R 11 0 R 13 0 R] >>\nendobj\n"
                + "11 0 obj\n<< /Type /Pages /Kids [12 0 R 3 0 R] >>\nendobj\n"
                + "12 0 obj\n<< /Type /Pages /Kids [3 0 R 2 0 R 11 0 R] >>\nendobj\n"
                + "13 0 obj\nnull\nendobj\n"));
        cases.add(aliased("2 0 R", "2 0 obj\n<< /Type 14 0 R /Kids [15 0 R 3 0 R] >>\nendobj\n"
                + "14 0 obj\n/Pages\nendobj\n15 0 obj\n<< /Type /Pages /Kids 16 0 R >>\nendobj\n"
                + "16 0 obj\n[3 0 R 15 0 R]\nendobj\n"));
        // object streams read again over loaded objects (9 is listed but null)
        String reread = "<< /Type /Catalog /Pages << /Type /Pages /Kids [3 0 R 3 0 R 9 0 R] /Count 9 >> /Z 9 0 R >>";
        long[] rereadNumbers = {1, 3, 9};
        String[] rereadBodies = {reread, "<< /Type /Page /Contents 4 0 R >>", "null"};
        cases.add(streamed(rereadNumbers, rereadBodies, null, "%%EOF\n"));
        byte[] rereadPrefix = streamed(rereadNumbers, rereadBodies, null, "");
        cases.add(concat(rereadPrefix, latin1(xrefStream(rereadPrefix, rereadNumbers, 7))));
        String[] rereadPages = {"<< /Type /Catalog /Pages 2 0 R /Z 9 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 5 /Z 9 0 R >>", "<< /Type /Page /Contents 4 0 R >>", "null"};
        cases.add(streamed(new long[] {1, 2, 3, 9}, rereadPages, null, "%%EOF\n"));
        cases.add(streamed(new long[] {1, 3, 9}, new String[] {reread, "<< /Type /Page /Contents 4 0 R /Again 9 0 R >>",
            "<< /Type /Pages >>"}, "9 0 obj\nnull\nendobj\n", "%%EOF\n"));
        // bare R values
        for (String bare : new String[] {"/Extra R", "/Pages R", "/Extra [R 3 0 R]", "/Extra << /Inner R >>"}) {
            String catalog = "<< /Type /Catalog /Pages 2 0 R " + bare + " >>";
            if (bare.equals("/Pages R")) {
                catalog = "<< /Type /Catalog /Pages R >>";
            }
            String zero = "0 0 obj\n<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 4 >>\nendobj\n";
            cases.add(aliased("2 0 R", zero + "1 0 obj\n" + catalog + "\nendobj\n"
                    + "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n"));
            cases.add(replace(classic("%PDF-1.4\n", null), "<< /Type /Catalog /Pages 2 0 R >>", catalog));
            cases.add(replace(classic("%PDF-1.4\n", zero.replace("0 0 obj", "6 0 obj")),
                    "<< /Type /Catalog /Pages 2 0 R >>", catalog));
        }
        cases.add(replace(classic("%PDF-1.4\n", null), "/Root 1 0 R", "/Root R"));
        cases.add(replace(classic("%PDF-1.4\n", null), "/Root 1 0 R", "/Root 1 0 R /Info R"));
        cases.add(replace(classic("%PDF-1.4\n", null), "/Root 1 0 R", "/Root 1 0 R /Encrypt R"));
        // skips inside object streams
        for (String offset : new String[] {"20000000", "300000000", "2147483600", "2147483647", "-5", "16777300"}) {
            cases.add(skipping(offset, false));
            cases.add(skipping(offset, true));
        }
        return cases;
    }

    static byte[] mutate(byte[] base, Random random) {
        byte[] bytes = base.clone();
        int operations = 1 + random.nextInt(3);
        for (int i = 0; i < operations && bytes.length > 0; i++) {
            int position = random.nextInt(bytes.length);
            switch (random.nextInt(7)) {
                case 0:
                    bytes[position] = (byte) random.nextInt(256);
                    break;
                case 1: {
                    int length = Math.min(bytes.length - position, 1 + random.nextInt(20));
                    byte[] shorter = new byte[bytes.length - length];
                    System.arraycopy(bytes, 0, shorter, 0, position);
                    System.arraycopy(bytes, position + length, shorter, position, bytes.length - position - length);
                    bytes = shorter;
                    break;
                }
                case 2: {
                    byte[] insert = new byte[1 + random.nextInt(8)];
                    String alphabet = " \n\r0123456789<>[]()/%endobjstreamR";
                    for (int j = 0; j < insert.length; j++) {
                        insert[j] = (byte) alphabet.charAt(random.nextInt(alphabet.length()));
                    }
                    byte[] longer = new byte[bytes.length + insert.length];
                    System.arraycopy(bytes, 0, longer, 0, position);
                    System.arraycopy(insert, 0, longer, position, insert.length);
                    System.arraycopy(bytes, position, longer, position + insert.length, bytes.length - position);
                    bytes = longer;
                    break;
                }
                case 3:
                    bytes = Arrays.copyOf(bytes, position);
                    break;
                case 4: {
                    // change a digit: shifts an offset, a length or a number
                    for (int j = 0; j < 64; j++) {
                        int at = random.nextInt(bytes.length);
                        if (bytes[at] >= '0' && bytes[at] <= '9') {
                            bytes[at] = (byte) ('0' + random.nextInt(10));
                            break;
                        }
                    }
                    break;
                }
                case 5: {
                    String[] keywords = {"endobj", "endstream", "stream", "obj", "xref", "trailer", "startxref", "R", ">>", "<<"};
                    String keyword = keywords[random.nextInt(keywords.length)];
                    String text = new String(bytes, StandardCharsets.ISO_8859_1);
                    int at = text.indexOf(keyword, position);
                    if (at >= 0) {
                        bytes = latin1(text.substring(0, at) + text.substring(at + keyword.length()));
                    }
                    break;
                }
                default: {
                    int length = Math.min(bytes.length - position, 1 + random.nextInt(40));
                    byte[] copy = Arrays.copyOfRange(bytes, position, position + length);
                    int at = random.nextInt(bytes.length);
                    byte[] longer = new byte[bytes.length + length];
                    System.arraycopy(bytes, 0, longer, 0, at);
                    System.arraycopy(copy, 0, longer, at, length);
                    System.arraycopy(bytes, at, longer, at + length, bytes.length - at);
                    bytes = longer;
                    break;
                }
            }
        }
        return bytes;
    }

    static void generate(File dir) throws IOException {
        List<byte[]> cases = handMade();
        for (byte[] bytes : cases) {
            write(dir, bytes);
        }
        Random random = new Random(20261211L);
        byte[][] bases = {cases.get(0), objectStreams(false, false, null, null), objectStreams(true, true, null, null),
            incremental(null), pdfbox(2, true, null), pdfbox(1, true, policy(128, true)), pdfbox(1, false, policy(128, false))};
        for (int i = 0; i < 360; i++) {
            write(dir, mutate(bases[i % bases.length], random));
        }
        // the repair paths: HashMap order, shared page-tree objects,
        // re-read object streams, bare R values, skips in object streams
        List<byte[]> repairs = repairs();
        for (byte[] bytes : repairs) {
            write(dir, bytes);
        }
        Random repairRandom = new Random(20261209L);
        for (int i = 0; i < 240; i++) {
            write(dir, mutate(repairs.get(i % repairs.size()), repairRandom));
        }
        List<byte[]> rereads = rereads();
        for (byte[] bytes : rereads) {
            write(dir, bytes);
        }
        for (int i = 0; i < 30; i++) {
            write(dir, mutate(rereads.get(i % rereads.size()), repairRandom));
        }
    }
}
