import java.io.*;
import java.lang.reflect.Field;
import java.nio.ByteBuffer;
import java.nio.charset.*;
import java.util.zip.*;

/**
 * Dumps the decoding tables of the image's JDK charsets that
 * src/tika/xml's decoder tests use, into decoders.zip:
 *
 *   NAME.sbcs  256 UTF-16BE units: each byte's character as the JDK's
 *              REPLACE decoder gives it (a single-byte charset).
 *   NAME.dbcs  a DoubleByte.Decoder's own fields, read by reflection:
 *              b2Min, b2Max (one byte each), b2cSB (256 units), one byte
 *              per lead byte (1 when b2c[b1] is not the shared
 *              B2C_UNMAPPABLE row), then each such row's b2Max-b2Min+1
 *              units.
 *
 * EUC-JP is dumped as its three parts EUC-JP.0201.sbcs (SingleByte
 * JIS_X_0201), EUC-JP.0208.dbcs and EUC-JP.0212.dbcs.
 *
 * java --add-opens java.base/sun.nio.cs=ALL-UNNAMED Decoders.java OUT.zip
 */
public class Decoders {
    static final String[] SBCS = {"IBM037", "IBM1047", "IBM500", "ISO-8859-2", "ISO-8859-5",
        "ISO-8859-7", "ISO-8859-15", "KOI8-R", "TIS-620"};
    static final String[] DBCS = {"Shift_JIS", "windows-31j", "GBK", "GB2312", "Big5", "EUC-KR"};

    public static void main(String[] args) throws Exception {
        try (ZipOutputStream zip = new ZipOutputStream(new FileOutputStream(args[0]))) {
            zip.setLevel(9);
            for (String name : SBCS) {
                put(zip, name + ".sbcs", sbcs(Charset.forName(name).newDecoder()));
            }
            for (String name : DBCS) {
                CharsetDecoder decoder = Charset.forName(name).newDecoder();
                check(decoder, "sun.nio.cs.DoubleByte$Decoder");
                put(zip, name + ".dbcs", dbcs(decoder));
            }
            CharsetDecoder euc = Charset.forName("EUC-JP").newDecoder();
            check(euc, "sun.nio.cs.EUC_JP$Decoder");
            put(zip, "EUC-JP.0201.sbcs", sbcs((CharsetDecoder) field(euc, "dec0201")));
            put(zip, "EUC-JP.0208.dbcs", dbcs(field(euc, "dec0208")));
            put(zip, "EUC-JP.0212.dbcs", dbcs(field(euc, "dec0212")));
        }
    }

    static void check(Object decoder, String type) {
        if (!decoder.getClass().getName().equals(type)) {
            throw new IllegalStateException(decoder.getClass().getName());
        }
    }

    static Object field(Object object, String name) throws Exception {
        Class<?> type = object.getClass();
        while (type != null) {
            try {
                Field field = type.getDeclaredField(name);
                field.setAccessible(true);
                return field.get(object);
            } catch (NoSuchFieldException e) {
                type = type.getSuperclass();
            }
        }
        throw new NoSuchFieldException(name);
    }

    static byte[] sbcs(CharsetDecoder decoder) throws Exception {
        decoder.onMalformedInput(CodingErrorAction.REPLACE)
            .onUnmappableCharacter(CodingErrorAction.REPLACE);
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        DataOutputStream data = new DataOutputStream(out);
        for (int b = 0; b < 256; b++) {
            String s = decoder.reset().decode(ByteBuffer.wrap(new byte[] {(byte) b})).toString();
            if (s.length() != 1) throw new IllegalStateException(decoder + " " + b);
            data.writeChar(s.charAt(0));
        }
        return out.toByteArray();
    }

    static byte[] dbcs(Object decoder) throws Exception {
        char[][] b2c = (char[][]) field(decoder, "b2c");
        char[] b2cSB = (char[]) field(decoder, "b2cSB");
        int min = (Integer) field(decoder, "b2Min");
        int max = (Integer) field(decoder, "b2Max");
        Class<?> db = Class.forName("sun.nio.cs.DoubleByte");
        Field unmappable = db.getDeclaredField("B2C_UNMAPPABLE");
        unmappable.setAccessible(true);
        char[] none = (char[]) unmappable.get(null);
        if (b2c.length != 256 || b2cSB.length != 256) throw new IllegalStateException();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        DataOutputStream data = new DataOutputStream(out);
        data.writeByte(min);
        data.writeByte(max);
        for (char c : b2cSB) data.writeChar(c);
        for (char[] row : b2c) data.writeByte(row == none ? 0 : 1);
        for (char[] row : b2c) {
            if (row == none) continue;
            if (row.length != max - min + 1) throw new IllegalStateException();
            for (char c : row) data.writeChar(c);
        }
        return out.toByteArray();
    }

    static void put(ZipOutputStream zip, String name, byte[] bytes) throws IOException {
        ZipEntry entry = new ZipEntry(name);
        entry.setTime(0);
        zip.putNextEntry(entry);
        zip.write(bytes);
        zip.closeEntry();
    }
}
