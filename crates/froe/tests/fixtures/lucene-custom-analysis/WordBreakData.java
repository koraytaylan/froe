import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.security.MessageDigest;
import java.text.BreakIterator;
import java.text.spi.BreakIteratorProvider;
import java.util.*;
import java.util.stream.*;

import sun.util.locale.provider.LocaleProviderAdapter;

/**
 * Copies, out of the running JDK's own module image, the rule tables of the base word BreakIterator
 * (java.base sun/text/resources/WordBreakIteratorData), prints which break data the fr_FR and nl_NL
 * word instances use, and writes String.toLowerCase vectors over capital-sigma contexts with the word
 * boundaries of each input.
 *
 * Usage: java WordBreakData <output directory> <inputs file> <vectors file>
 * The inputs file holds one escaped string per line (\\uXXXX for every unit outside printable ASCII
 * and for the backslash); each vector line is: input, toLowerCase(nl_NL), toLowerCase(fr_FR), the
 * offsets where the nl_NL word instance's isBoundary holds (comma separated), all tab separated.
 */
public class WordBreakData {
    public static void main(String[] args) throws Exception {
        System.out.println("java " + System.getProperty("java.version") + " " + System.getProperty("java.vendor"));
        FileSystem jrt = FileSystems.getFileSystem(URI.create("jrt:/"));
        Path data = jrt.getPath("/modules/java.base/sun/text/resources/WordBreakIteratorData");
        byte[] bytes = Files.readAllBytes(data);
        Files.write(Paths.get(args[0], "WordBreakIteratorData"), bytes);
        System.out.println("resource " + data + " " + bytes.length + " sha256 " + hex(MessageDigest.getInstance("SHA-256").digest(bytes)));
        for (String module : new String[] {"java.base", "jdk.localedata"}) {
            Path root = jrt.getPath("/modules/" + module + "/sun/text/resources");
            try (Stream<Path> walk = Files.walk(root)) {
                for (Path p : walk.filter(Files::isRegularFile).collect(Collectors.toList())) {
                    String n = p.toString();
                    if (n.contains("BreakIterator")) System.out.println("present " + n);
                }
            }
        }
        for (Locale locale : new Locale[] {new Locale("nl", "NL"), new Locale("fr", "FR"), Locale.ROOT, new Locale("th")}) {
            BreakIterator word = BreakIterator.getWordInstance(locale);
            LocaleProviderAdapter adapter = LocaleProviderAdapter.getAdapter(BreakIteratorProvider.class, locale);
            Object resources = adapter.getLocaleResources(locale);
            java.lang.reflect.Method method = resources.getClass().getDeclaredMethod("getBreakIteratorInfo", String.class);
            method.setAccessible(true);
            Object info = method.invoke(resources, "WordData");
            System.out.println("locale " + locale + " class " + word.getClass().getName() + " adapter " + adapter.getAdapterType() + " WordData " + info);
        }
        Locale dutch = new Locale("nl", "NL");
        Locale french = new Locale("fr", "FR");
        int count = 0;
        try (BufferedReader in = Files.newBufferedReader(Paths.get(args[1]), StandardCharsets.US_ASCII);
             PrintWriter out = new PrintWriter(Files.newBufferedWriter(Paths.get(args[2]), StandardCharsets.US_ASCII))) {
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

    static String hex(byte[] b) {
        StringBuilder s = new StringBuilder();
        for (byte x : b) s.append(String.format("%02x", x & 0xff));
        return s.toString();
    }
}
