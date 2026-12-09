import java.io.*;
import java.nio.charset.Charset;
import java.util.*;
import org.apache.tika.utils.CharsetUtils;
/**
 * For HtmlEncodingDetector as the image runs it: every name the JDK supports that a
 * charset= value can spell ([-_:.a-z0-9]+, lower-cased), with the canonical name
 * CharsetUtils.forName resolves it to ("name canonical"), or "name -" when forName throws;
 * then "iana <name>" for each line of StandardCharsets_unsupported_by_IANA.txt (lower-cased).
 */
public class DumpHtmlCharsets {
    public static void main(String[] args) throws Exception {
        TreeSet<String> names = new TreeSet<>();
        for (Charset c : Charset.availableCharsets().values()) {
            names.add(c.name().toLowerCase(Locale.US));
            for (String a : c.aliases()) names.add(a.toLowerCase(Locale.US));
        }
        for (String n : names) {
            if (!n.matches("[-_:.a-z0-9]+")) continue;
            if (!CharsetUtils.isSupported(n)) { System.out.println(n + " unsupported"); continue; }
            String r;
            try { r = CharsetUtils.forName(n).name(); } catch (IllegalArgumentException e) { r = "-"; }
            System.out.println(n + " " + r);
        }
        try (BufferedReader r = new BufferedReader(new InputStreamReader(
                Class.forName("org.apache.tika.parser.html.HtmlEncodingDetector")
                        .getResourceAsStream("StandardCharsets_unsupported_by_IANA.txt"), "UTF-8"))) {
            for (String line; (line = r.readLine()) != null; ) {
                if (line.startsWith("#")) continue;
                line = line.trim();
                if (!line.isEmpty()) System.out.println("iana " + line.toLowerCase(Locale.US));
            }
        }
    }
}
