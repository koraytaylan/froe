import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.xml.sax.InputSource;
import org.apache.lucene.analysis.compound.HyphenationCompoundWordTokenFilter;

/**
 * Loads each grammar of an inputs file (hyphenation_xml_cases.py) as
 * HyphenationCompoundWordTokenFilter.getHyphenationTree does, and prints
 * "name TAB outcome": OK, or the exception chain as Throwable.toString
 * prints each link, joined by " | ", characters outside printable ASCII
 * as \\uXXXX.
 */
public class HyphenationXmlCases {
    static String unescape(String s, boolean bytes, ByteArrayOutputStream out, StringBuilder text) {
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c != '\\') {
                if (bytes) out.writeBytes(String.valueOf(c).getBytes(StandardCharsets.UTF_8)); else text.append(c);
                continue;
            }
            char k = s.charAt(++i);
            if (k == '\\') {
                if (bytes) out.write('\\'); else text.append('\\');
            } else if (k == 't') {
                if (bytes) out.write('\t'); else text.append('\t');
            } else if (k == 'n') {
                if (bytes) out.write('\n'); else text.append('\n');
            } else if (k == 'r') {
                if (bytes) out.write('\r'); else text.append('\r');
            } else if (k == '*') {
                int count = Integer.parseInt(s.substring(i + 1, i + 6));
                char v = s.charAt(i + 6);
                i += 6;
                for (int n = 0; n < count; n++) {
                    if (bytes) out.write(v); else text.append(v);
                }
            } else if (k == 'x') {
                int v = Integer.parseInt(s.substring(i + 1, i + 3), 16);
                i += 2;
                if (bytes) out.write(v); else text.append((char) v);
            } else if (k == 'u') {
                char v = (char) Integer.parseInt(s.substring(i + 1, i + 5), 16);
                i += 4;
                // A surrogate pair is two escapes; encode the pair together.
                if (bytes) {
                    if (Character.isHighSurrogate(v) && i + 6 < s.length() && s.charAt(i + 1) == '\\' && s.charAt(i + 2) == 'u') {
                        char low = (char) Integer.parseInt(s.substring(i + 3, i + 7), 16);
                        i += 6;
                        out.writeBytes(new String(new char[]{v, low}).getBytes(StandardCharsets.UTF_8));
                    } else {
                        out.writeBytes(String.valueOf(v).getBytes(StandardCharsets.UTF_8));
                    }
                } else {
                    text.append(v);
                }
            } else {
                throw new IllegalArgumentException("escape \\" + k);
            }
        }
        return text == null ? null : text.toString();
    }

    static String escape(String s) {
        StringBuilder b = new StringBuilder();
        for (char ch : s.toCharArray()) {
            if (ch == '\\') b.append("\\\\");
            else if (ch < 0x20 || ch >= 0x7f) b.append(String.format("\\u%04x", (int) ch));
            else b.append(ch);
        }
        return b.toString();
    }

    static String chain(Throwable t) {
        StringBuilder b = new StringBuilder();
        for (Throwable c = t; c != null; c = c.getCause()) {
            if (b.length() > 0) b.append(" | ");
            // Throwable.toString's form, also for SAXParseException,
            // whose own toString adds its location.
            b.append(c.getClass().getName());
            if (c.getMessage() != null) b.append(": ").append(c.getMessage());
        }
        return escape(b.toString());
    }

    public static void main(String[] a) throws Exception {
        try (PrintStream out = new PrintStream(new FileOutputStream(a[1]), true, "UTF-8")) {
            for (String line : Files.readAllLines(Paths.get(a[0]), StandardCharsets.UTF_8)) {
                if (line.isEmpty() || line.startsWith("#")) continue;
                String[] f = line.split("\t", -1);
                String system = unescape(f[1], false, null, new StringBuilder());
                ByteArrayOutputStream bytes = new ByteArrayOutputStream();
                unescape(f[3], true, bytes, null);
                InputSource src = new InputSource(new ByteArrayInputStream(bytes.toByteArray()));
                src.setSystemId(system);
                if (!f[2].equals("-")) src.setEncoding(f[2]);
                String result;
                try {
                    HyphenationCompoundWordTokenFilter.getHyphenationTree(src);
                    result = "OK";
                } catch (Throwable t) {
                    result = chain(t);
                }
                out.println(f[0] + "\t" + result);
            }
        }
    }
}
