import java.io.*;
import java.net.URI;
import java.nio.file.*;
import java.security.MessageDigest;
import java.text.BreakIterator;
import java.util.*;
import java.util.stream.*;

/**
 * Copies, out of the running JDK's own module image, the two resources the
 * Thai word BreakIterator is built from, and prints how the JDK wires them.
 *
 * Usage: java ThaiBreakData <output directory>
 */
public class ThaiBreakData {
    public static void main(String[] args) throws Exception {
        System.out.println("java " + System.getProperty("java.version") + " " + System.getProperty("java.vendor") + " " + System.getProperty("java.vm.version"));
        FileSystem jrt = FileSystems.getFileSystem(URI.create("jrt:/"));
        for (String module : new String[] {"java.base", "jdk.localedata"}) {
            Path root = jrt.getPath("/modules/" + module + "/sun/text/resources");
            try (Stream<Path> walk = Files.walk(root)) {
                for (Path p : walk.filter(Files::isRegularFile).collect(Collectors.toList())) {
                    String n = p.toString();
                    if (n.contains("BreakIterator") || n.contains("dict") || n.contains("Thai") || n.endsWith("_th.class")) {
                        System.out.println("resource " + n + " " + Files.size(p));
                        if (!n.endsWith(".class")) {
                            byte[] b = Files.readAllBytes(p);
                            Files.write(Paths.get(args[0], p.getFileName().toString()), b);
                            System.out.println("  sha256 " + hex(MessageDigest.getInstance("SHA-256").digest(b)));
                        }
                    }
                }
            }
        }
        BreakIterator bi = BreakIterator.getWordInstance(new Locale("th"));
        System.out.println("class " + bi.getClass().getName());
        BreakIterator s = BreakIterator.getSentenceInstance(Locale.US);
        try { s.setText("󠁓"); s.next(); System.out.println("buggy=false"); } catch (Exception e) { System.out.println("buggy=true " + e); }
        // The resource bundle naming the files.
        try {
            Class<?> c = Class.forName("sun.text.resources.ext.BreakIteratorInfo_th");
            Object o = c.getDeclaredConstructor().newInstance();
            ResourceBundle rb = (ResourceBundle) o;
            for (String k : Collections.list(rb.getKeys())) System.out.println("info_th " + k + " = " + Arrays.deepToString(new Object[]{rb.getObject(k)}));
        } catch (Throwable t) { System.out.println("info_th " + t); }
    }

    static String hex(byte[] b) {
        StringBuilder s = new StringBuilder();
        for (byte x : b) s.append(String.format("%02x", x & 0xff));
        return s.toString();
    }
}
