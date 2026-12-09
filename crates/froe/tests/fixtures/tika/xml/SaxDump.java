// Prints the SAX events the image's Tika XMLReaderUtils.parseSAX delivers for each input,
// one line per event with exact char[] chunk boundaries (UTF-16 hex). Debugging aid only.
// usage: java -cp tika-core-1.28.5.jar:commons-io.jar:. SaxDump <out-suffix> FILE...
//   writes FILE without .bin + <out-suffix> (e.g. ".events") beside each input.
import java.io.*;
import java.nio.charset.StandardCharsets;
import org.apache.tika.parser.ParseContext;
import org.apache.tika.utils.XMLReaderUtils;
import org.xml.sax.*;
import org.xml.sax.helpers.DefaultHandler;

public class SaxDump extends DefaultHandler {
    private final PrintWriter out;
    SaxDump(PrintWriter out) { this.out = out; }
    static String hex(char[] ch, int start, int length) {
        StringBuilder b = new StringBuilder();
        for (int i = start; i < start + length; i++) {
            if (i > start) b.append(' ');
            b.append(String.format("%04x", (int) ch[i]));
        }
        return b.toString();
    }
    static String hex(String s) { return s == null ? "null" : hex(s.toCharArray(), 0, s.length()); }
    @Override public void startDocument() { out.println("startDocument"); }
    @Override public void endDocument() { out.println("endDocument"); }
    @Override public void startPrefixMapping(String p, String u) { out.println("startPrefixMapping " + p + " " + u); }
    @Override public void endPrefixMapping(String p) { out.println("endPrefixMapping " + p); }
    @Override public void startElement(String uri, String local, String qname, Attributes a) {
        StringBuilder b = new StringBuilder("startElement " + uri + " " + local + " " + qname + " [");
        for (int i = 0; i < a.getLength(); i++) {
            b.append(i == 0 ? "" : ", ").append(a.getURI(i)).append('|').append(a.getLocalName(i))
             .append('|').append(a.getQName(i)).append('|').append(a.getType(i)).append('|').append(hex(a.getValue(i)));
        }
        out.println(b.append(']'));
    }
    @Override public void endElement(String uri, String local, String qname) { out.println("endElement " + uri + " " + local + " " + qname); }
    @Override public void characters(char[] ch, int s, int l) { out.println("characters " + hex(ch, s, l)); }
    @Override public void ignorableWhitespace(char[] ch, int s, int l) { out.println("ignorableWhitespace " + hex(ch, s, l)); }
    @Override public void processingInstruction(String t, String d) { out.println("processingInstruction " + t + " " + hex(d)); }
    @Override public void skippedEntity(String n) { out.println("skippedEntity " + n); }
    @Override public InputSource resolveEntity(String p, String s) {
        out.println("resolveEntity " + p + " " + s);
        return new InputSource(new ByteArrayInputStream(new byte[0]));
    }
    @Override public void warning(SAXParseException e) { out.println("warning " + e.getMessage()); }
    @Override public void error(SAXParseException e) { out.println("error " + e.getMessage()); }

    public static void main(String[] args) throws Exception {
        String suffix = args[0];
        for (int i = 1; i < args.length; i++) {
            File f = new File(args[i]);
            String base = f.getPath().replaceAll("\\.bin$", "");
            try (PrintWriter out = new PrintWriter(new OutputStreamWriter(new FileOutputStream(base + suffix), StandardCharsets.UTF_8));
                 InputStream in = new BufferedInputStream(new FileInputStream(f))) {
                try {
                    XMLReaderUtils.parseSAX(in, new SaxDump(out), new ParseContext());
                } catch (Throwable t) {
                    out.println("fatal " + t.getClass().getName() + ": " + String.valueOf(t.getMessage()).replace('\n', ' '));
                }
            }
        }
    }
}
