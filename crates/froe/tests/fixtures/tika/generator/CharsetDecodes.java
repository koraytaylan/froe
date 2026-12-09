import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.Charset;
import java.nio.charset.CharsetDecoder;
import java.nio.charset.CoderResult;
import java.nio.charset.CodingErrorAction;
import java.nio.file.Files;
import java.nio.file.Paths;

/**
 * Decodes, in the image's JDK, every (charset, bytes) request froe's RTF
 * parser made over the multi-byte vectors (the file the tests write when
 * FROE_RECORD_CHARSETS is set: "<canonical charset> <bytes as hex>" per
 * line) exactly as Tika 1.28.5's RTF TextExtractor.pushBytes does: one
 * decoder per charset with CodingErrorAction.REPLACE for malformed and
 * unmappable input, decode(bytes, out, true) into a 128-char buffer until
 * UNDERFLOW, then flush, then reset. Prints
 * "<charset> <bytes as hex> <UTF-16 units as hex>" ("-" for none).
 *
 * Usage: java CharsetDecodes <requests-file> > charset-decodes.txt
 */
public class CharsetDecodes {
    public static void main(String[] args) throws Exception {
        java.util.Map<String, CharsetDecoder> decoders = new java.util.HashMap<>();
        for (String line : Files.readAllLines(Paths.get(args[0]))) {
            if (line.isEmpty()) {
                continue;
            }
            String[] fields = line.split(" ");
            CharsetDecoder decoder = decoders.computeIfAbsent(fields[0], name -> {
                CharsetDecoder created = Charset.forName(name).newDecoder();
                created.onMalformedInput(CodingErrorAction.REPLACE);
                created.onUnmappableCharacter(CodingErrorAction.REPLACE);
                return created;
            });
            byte[] bytes = new byte[fields[1].length() / 2];
            for (int i = 0; i < bytes.length; i++) {
                bytes[i] = (byte) Integer.parseInt(fields[1].substring(2 * i, 2 * i + 2), 16);
            }
            ByteBuffer input = ByteBuffer.wrap(bytes);
            char[] array = new char[128];
            CharBuffer output = CharBuffer.wrap(array);
            StringBuilder units = new StringBuilder();
            while (true) {
                CoderResult result = decoder.decode(input, output, true);
                append(units, array, output);
                if (result == CoderResult.UNDERFLOW) {
                    break;
                }
            }
            while (true) {
                CoderResult result = decoder.flush(output);
                append(units, array, output);
                if (result == CoderResult.UNDERFLOW) {
                    break;
                }
            }
            decoder.reset();
            System.out.println(fields[0] + " " + fields[1] + " " + (units.length() == 0 ? "-" : units));
        }
    }

    static void append(StringBuilder units, char[] array, CharBuffer output) {
        for (int i = 0; i < output.position(); i++) {
            units.append(String.format("%04x", (int) array[i]));
        }
        output.position(0);
    }
}
