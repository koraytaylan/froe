import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.text.BreakIterator;
import java.util.*;

/**
 * Writes String.toLowerCase vectors over capital-sigma contexts with the word boundaries of each
 * input, through public API only. (The public-API half of the former WordBreakData.java, whose
 * reflective break-data dump was removed after the WP8 review.)
 *
 * Usage: java SigmaVectors.java <inputs file> <vectors file>
 * The inputs file holds one escaped string per line (\\uXXXX for every unit outside printable ASCII
 * and for the backslash); each vector line is: input, toLowerCase(nl_NL), toLowerCase(fr_FR), the
 * offsets where the nl_NL word instance's isBoundary holds (comma separated), all tab separated.
 */
public class SigmaVectors {
    public static void main(String[] args) throws Exception {
        System.out.println("java " + System.getProperty("java.version") + " " + System.getProperty("java.vendor"));
        Locale dutch = new Locale("nl", "NL");
        Locale french = new Locale("fr", "FR");
        int count = 0;
        try (BufferedReader in = Files.newBufferedReader(Paths.get(args[0]), StandardCharsets.US_ASCII);
             PrintWriter out = new PrintWriter(Files.newBufferedWriter(Paths.get(args[1]), StandardCharsets.US_ASCII))) {
            String line;
            while ((line = in.readLine()) != null) {
                String text = unescape(line);
                BreakIterator word = BreakIterator.getWordInstance(dutch);
                word.setText(text);
                StringBuilder boundaries = new StringBuilder();
                for (int offset = 0; offset <= text.length(); offset++) {
                    if (word.isBoundary(offset)) {
                        if (boundaries.length() > 0) boundaries.append(',');
                        boundaries.append(offset);
                    }
                }
                out.println(escape(text) + "\t" + escape(text.toLowerCase(dutch)) + "\t" + escape(text.toLowerCase(french)) + "\t" + boundaries);
                count++;
            }
        }
        System.out.println("vectors " + count);
    }

    static String escape(String text) {
        StringBuilder out = new StringBuilder();
        for (char c : text.toCharArray()) {
            if (c >= 0x20 && c < 0x7f && c != '\\') out.append(c);
            else out.append(String.format("\\u%04x", (int) c));
        }
        return out.toString();
    }

    static String unescape(String text) {
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c == '\\') {
                out.append((char) Integer.parseInt(text.substring(i + 2, i + 6), 16));
                i += 5;
            } else {
                out.append(c);
            }
        }
        return out.toString();
    }
}
