import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;
import java.util.stream.Collectors;
import java.util.stream.Stream;

/**
 * Writes RTF documents whose pictures carry data of every kind the default
 * detector tells apart, for the rtf-pict corpus (names pNNNN.rtf):
 *
 * <pre>
 * java GenRtfPictures &lt;out&gt; &lt;count&gt; &lt;detect vector dir&gt; &lt;pdf dir&gt;
 * </pre>
 *
 * Each document holds one to three pictures between text, paragraphs and
 * table cells; a picture's data is a detection vector (gen_detect_vectors.py),
 * a small PDF of the pdf corpus, an RTF document from GenRtf.document() (some
 * holding pictures and objects of their own), or plain or structured text.
 * Pictures may have a wzDescription (empty or not), sit inside \object,
 * and use hex or \bin data. java.util.Random(20261213); GenRtf's own
 * generator for the inner RTF documents.
 */
public class GenRtfPictures {
    static final Random RANDOM = new Random(20261213L);

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        int count = Integer.parseInt(args[1]);
        List<byte[]> vectors = read(Paths.get(args[2]), ".bin", 2048);
        List<byte[]> pdfs = read(Paths.get(args[3]), ".pdf", 12000);
        for (int index = 0; index < count; index++) {
            StringBuilder rtf = new StringBuilder("{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Arial;}}");
            int pictures = 1 + RANDOM.nextInt(3);
            for (int picture = 0; picture < pictures; picture++) {
                rtf.append(pick("text before ", "\\pard cell one\\cell ", "{\\b bold} ", "", "\\par "));
                picture(rtf, data(vectors, pdfs));
                rtf.append(pick(" after", "\\cell\\row ", "\\par", "", " \\line tail"));
            }
            rtf.append(RANDOM.nextInt(8) == 0 ? "" : "}");
            Files.write(out.resolve(String.format("p%04d.rtf", index)),
                    rtf.toString().getBytes(StandardCharsets.ISO_8859_1));
        }
    }

    /** The files in a directory ending in suffix and at most limit bytes, in name order. */
    static List<byte[]> read(Path directory, String suffix, int limit) throws IOException {
        List<byte[]> files = new ArrayList<>();
        try (Stream<Path> paths = Files.list(directory)) {
            for (Path path : paths.sorted().collect(Collectors.toList())) {
                if (path.toString().endsWith(suffix) && Files.size(path) <= limit) {
                    files.add(Files.readAllBytes(path));
                }
            }
        }
        return files;
    }

    /** A picture's data. */
    static byte[] data(List<byte[]> vectors, List<byte[]> pdfs) {
        switch (RANDOM.nextInt(10)) {
            case 0: case 1: case 2:
                return vectors.get(RANDOM.nextInt(vectors.size()));
            case 3: case 4:
                return pdfs.get(RANDOM.nextInt(pdfs.size()));
            case 5: case 6: case 7:
                return GenRtf.document().getBytes(StandardCharsets.ISO_8859_1);
            case 8:
                return ("{\\rtf1 " + pick("a\\tab b", "{\\pict\\pngblip " + hex("{\\rtf1 deep\\par x}") + "}",
                        "\\trowd\\cellx100 c1\\cell c2\\cell\\row", "{\\object{\\*\\objdata 0105}}",
                        "{\\field{\\*\\fldinst HYPERLINK \"http://x\"}{\\fldrslt link}}", "\\par\\par")
                        + "}").getBytes(StandardCharsets.ISO_8859_1);
            default:
                return pick("plain text\n", "", "<?xml version=\"1.0\"?><r>x</r>", "%PDF-1.4 broken",
                        "{\\rtf1", "\u0000\u0001").getBytes(StandardCharsets.ISO_8859_1);
        }
    }

    /** One \pict group holding data. */
    static void picture(StringBuilder rtf, byte[] data) {
        String properties = pick("", "", "{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv }}}",
                "{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv d.png}}}",
                "{\\*\\picprop{\\sp{\\sn shapeType}{\\sv 75}}{\\sp{\\sn wzDescription}{\\sv }}}");
        StringBuilder picture = new StringBuilder("{\\pict").append(properties).append("\\pngblip ");
        boolean binary = RANDOM.nextInt(5) == 0 && data.length > 0;
        if (binary) {
            picture.append("\\bin").append(data.length).append(' ')
                    .append(new String(data, StandardCharsets.ISO_8859_1));
        } else {
            picture.append(hex(data));
        }
        picture.append('}');
        if (RANDOM.nextInt(4) == 0) {
            rtf.append("{\\object\\objemb{\\*\\objclass Paint}{\\result {\\*\\shppict").append(picture)
                    .append("}}}");
        } else {
            rtf.append("{\\*\\shppict").append(picture).append('}');
        }
    }

    static String hex(String text) {
        return hex(text.getBytes(StandardCharsets.ISO_8859_1));
    }

    static String hex(byte[] bytes) {
        StringBuilder hex = new StringBuilder();
        for (int i = 0; i < bytes.length; i++) {
            if (i > 0 && i % 64 == 0) {
                hex.append('\n');
            }
            hex.append(String.format("%02x", bytes[i] & 0xff));
        }
        return hex.toString();
    }

    @SafeVarargs
    static <T> T pick(T... values) {
        return values[RANDOM.nextInt(values.length)];
    }
}
