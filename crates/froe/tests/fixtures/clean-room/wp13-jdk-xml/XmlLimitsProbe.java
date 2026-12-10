// WP13 probe: the `jdk.xml` processing limits and the StAX reader's own
// behaviour, in the three configurations froe models
// (docs/clean-room/spec-jdk-xml.md §1, §5):
//
//   c1  Tika 1.28.5 `XMLReaderUtils.parseSAX` (its pooled SAX parser)
//   c3  the `XMLStreamReader` of Tika's `ParseContext.getXMLInputFactory()`
//   c4  a plain `SAXParserFactory.newInstance()` SAX parse, namespace-aware,
//       system identifier file:///opt/sling/hyph.xml (the hyphenation loader)
//
// Tika's classes come from the image's own jars through a URLClassLoader and
// are called through their public API by reflection. Public API only
// (process.md §2.1.5).
//
//   java XmlLimitsProbe.java values [reduced]    limit values each configuration reports
//   java XmlLimitsProbe.java cases                hand-picked documents, image limits
//   java XmlLimitsProbe.java reduced              counting cases under lowered limits
//   java XmlLimitsProbe.java pool                 successive parses on one thread
//   java XmlLimitsProbe.java fuzz SEED COUNT      seeded random documents, lowered limits
//
// Each document row: input = the document bytes in hex; result =
// `s=STARTS;c=CHARS;w=SPACE|OUTCOME`, the start-element events and the
// UTF-16 units of character data (characters and CDATA) and of ignorable
// whitespace (SAX ignorableWhitespace, StAX SPACE) delivered, then `OK` or
// `E:` and the exception's text (c4: `SAXParseException.toString()`).
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.function.IntFunction;
import javax.xml.parsers.SAXParser;
import javax.xml.parsers.SAXParserFactory;
import javax.xml.stream.XMLInputFactory;
import javax.xml.stream.XMLStreamConstants;
import javax.xml.stream.XMLStreamReader;
import org.xml.sax.Attributes;
import org.xml.sax.InputSource;
import org.xml.sax.SAXParseException;
import org.xml.sax.helpers.DefaultHandler;

public class XmlLimitsProbe {
    static final String[] LIMITS = {
        "jdk.xml.entityExpansionLimit",
        "jdk.xml.elementAttributeLimit",
        "jdk.xml.totalEntitySizeLimit",
        "jdk.xml.maxParameterEntitySizeLimit",
        "jdk.xml.entityReplacementLimit",
        "jdk.xml.maxXMLNameLimit",
        "jdk.xml.maxGeneralEntitySizeLimit",
        "jdk.xml.maxElementDepth",
    };
    /** The lowered limits of the `reduced` and `fuzz` runs (system properties). */
    static final String[][] REDUCED = {
        {"jdk.xml.entityExpansionLimit", "40"},
        {"jdk.xml.totalEntitySizeLimit", "600"},
        {"jdk.xml.maxParameterEntitySizeLimit", "150"},
        {"jdk.xml.entityReplacementLimit", "25"},
    };
    static final String SYSTEM_ID = "file:///opt/sling/hyph.xml";

    static Method parseSax;
    static Method getSaxParser;
    static Class<?> parseContext;

    public static void main(String[] arguments) throws Exception {
        String mode = arguments.length == 0 ? "" : arguments[0];
        boolean lowered = mode.equals("reduced") || mode.equals("fuzz") || mode.equals("c4fuzz")
            || mode.equals("nodes") || mode.equals("hex") || mode.equals("literal-end")
            || mode.equals("align")
            || (mode.equals("values") && arguments.length == 2 && arguments[1].equals("reduced"));
        if (lowered) {
            for (String[] limit : REDUCED) {
                System.setProperty(limit[0], limit[1]);
            }
        }
        loadTika();
        try (Vectors vectors = new Vectors("XmlLimitsProbe")) {
            vectors.metadata("mode", String.join(" ", arguments));
            if (lowered) {
                StringBuilder set = new StringBuilder();
                for (String[] limit : REDUCED) {
                    set.append(limit[0]).append('=').append(limit[1]).append(' ');
                }
                vectors.metadata("system-properties", set.toString().trim());
            }
            switch (mode) {
                case "values" -> values(vectors);
                case "cases" -> cases(vectors);
                case "reduced" -> reduced(vectors);
                case "pool" -> pool(vectors);
                case "large" -> large(vectors);
                case "nodes" -> nodes(vectors);
                case "c4fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "random-entity-documents-c4/SplittableRandom");
                    c4Fuzz(vectors, new SplittableRandom(seed), count);
                }
                case "literal-end" -> literalEnd(vectors);
                case "align" -> align(vectors, arguments.length > 1 ? arguments[1] : "all",
                    arguments.length > 2 ? Integer.parseInt(arguments[2]) : 1);
                case "hex" -> {
                    // Local reduction: each argument a hex document, run as c4.
                    for (int index = 1; index < arguments.length; index++) {
                        document(vectors, "c4", "hex/" + index,
                            java.util.HexFormat.of().parseHex(arguments[index]));
                    }
                }
                case "fuzz" -> {
                    long seed = Long.parseLong(arguments[1]);
                    int count = Integer.parseInt(arguments[2]);
                    vectors.metadata("seed", Long.toString(seed));
                    vectors.metadata("generator", "random-entity-documents/SplittableRandom");
                    fuzz(vectors, new SplittableRandom(seed), count);
                }
                default -> throw new IllegalArgumentException(
                    "usage: values [reduced] | cases | reduced | large | nodes | pool | fuzz SEED COUNT | c4fuzz SEED COUNT | literal-end | align [FAMILY|all [STRIDE]] | hex DOCUMENT...");
            }
        }
    }

    static void loadTika() throws Exception {
        URL[] jars = {
            Path.of("/opt/sling/artifacts/org/apache/tika/tika-core/1.28.5/tika-core-1.28.5.jar").toUri().toURL(),
            Path.of("/opt/sling/artifacts/commons-io/commons-io/2.21.0/commons-io-2.21.0.jar").toUri().toURL(),
        };
        ClassLoader loader = new URLClassLoader(jars, XmlLimitsProbe.class.getClassLoader());
        Class<?> utils = Class.forName("org.apache.tika.utils.XMLReaderUtils", true, loader);
        parseContext = Class.forName("org.apache.tika.parser.ParseContext", true, loader);
        parseSax = utils.getMethod("parseSAX", InputStream.class, DefaultHandler.class, parseContext);
        getSaxParser = utils.getMethod("getSAXParser");
    }

    // ---- The three configurations ----

    static final class Counter extends DefaultHandler {
        int starts;
        long chars;
        long space;

        @Override
        public void startElement(String uri, String local, String qName, Attributes attributes) {
            starts++;
        }

        @Override
        public void characters(char[] ch, int start, int length) {
            chars += length;
        }

        @Override
        public void ignorableWhitespace(char[] ch, int start, int length) {
            space += length;
        }

        String digest() {
            return "s=" + starts + ";c=" + chars + ";w=" + space;
        }
    }

    static Throwable unwrap(Throwable thrown) {
        Throwable current = thrown;
        while (current instanceof InvocationTargetException && current.getCause() != null) {
            current = current.getCause();
        }
        return current;
    }

    static String c1(byte[] bytes) {
        Counter counter = new Counter();
        try {
            Object context = parseContext.getConstructor().newInstance();
            parseSax.invoke(null, new ByteArrayInputStream(bytes), counter, context);
            return counter.digest() + "|OK";
        } catch (Throwable thrown) {
            Throwable cause = unwrap(thrown);
            return counter.digest() + "|E:" + cause.getClass().getName() + ": " + cause.getMessage();
        }
    }

    static String c3(byte[] bytes) {
        int starts = 0;
        long chars = 0;
        long space = 0;
        try {
            Object context = parseContext.getConstructor().newInstance();
            XMLInputFactory factory =
                (XMLInputFactory) parseContext.getMethod("getXMLInputFactory").invoke(context);
            XMLStreamReader reader = factory.createXMLStreamReader(new ByteArrayInputStream(bytes));
            while (reader.hasNext()) {
                int event = reader.next();
                switch (event) {
                    case XMLStreamConstants.START_ELEMENT -> starts++;
                    case XMLStreamConstants.CHARACTERS, XMLStreamConstants.CDATA -> chars += reader.getTextLength();
                    case XMLStreamConstants.SPACE -> space += reader.getTextLength();
                    default -> { }
                }
            }
            return "s=" + starts + ";c=" + chars + ";w=" + space + "|OK";
        } catch (Throwable thrown) {
            Throwable cause = unwrap(thrown);
            return "s=" + starts + ";c=" + chars + ";w=" + space + "|E:" + cause.getClass().getName()
                + ": " + cause.getMessage();
        }
    }

    static String c4(byte[] bytes) {
        Counter counter = new Counter();
        try {
            SAXParserFactory factory = SAXParserFactory.newInstance();
            factory.setNamespaceAware(true);
            SAXParser parser = factory.newSAXParser();
            InputSource source = new InputSource(new ByteArrayInputStream(bytes));
            source.setSystemId(SYSTEM_ID);
            parser.parse(source, counter);
            return counter.digest() + "|OK";
        } catch (Throwable thrown) {
            if (thrown instanceof SAXParseException) {
                return counter.digest() + "|E:" + thrown;
            }
            return counter.digest() + "|E:" + thrown.getClass().getName() + ": " + thrown.getMessage();
        }
    }

    static void document(Vectors vectors, String config, String id, byte[] bytes) {
        vectors.run(config + "/" + id, Vectors.hex(bytes), () -> switch (config) {
            case "c1" -> c1(bytes);
            case "c3" -> c3(bytes);
            case "c4" -> c4(bytes);
            default -> throw new IllegalArgumentException(config);
        });
    }

    /** The same document for each configuration, rooted `r` (c4: `hyphenation-info`). */
    static void each(Vectors vectors, String[] configs, String id, IntFunction<String> unused, Doc doc) {
        for (String config : configs) {
            String root = config.equals("c4") ? "hyphenation-info" : "r";
            document(vectors, config, id, doc.build(root));
        }
    }

    interface Doc {
        byte[] build(String root);
    }

    static byte[] utf8(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    static String repeat(String text, int count) {
        return text.repeat(Math.max(0, count));
    }

    static final String[] ALL = {"c1", "c3", "c4"};
    static final String[] SAX_STAX = {"c1", "c3"};
    static final String[] C4 = {"c4"};

    // ---- values ----

    static void values(Vectors vectors) throws Exception {
        for (String limit : LIMITS) {
            vectors.run("values/c1/" + limit, Vectors.escape(limit), () -> {
                SAXParser parser = (SAXParser) getSaxParser.invoke(null);
                return parser.getProperty(limit);
            });
            vectors.run("values/c3/" + limit, Vectors.escape(limit), () -> {
                Object context = parseContext.getConstructor().newInstance();
                XMLInputFactory factory =
                    (XMLInputFactory) parseContext.getMethod("getXMLInputFactory").invoke(context);
                return factory.getProperty(limit);
            });
            vectors.run("values/c4/" + limit, Vectors.escape(limit), () -> {
                SAXParserFactory factory = SAXParserFactory.newInstance();
                factory.setNamespaceAware(true);
                return factory.newSAXParser().getProperty(limit);
            });
        }
        for (String feature : new String[] {
            XMLInputFactory.IS_NAMESPACE_AWARE, XMLInputFactory.IS_COALESCING,
            XMLInputFactory.IS_REPLACING_ENTITY_REFERENCES, XMLInputFactory.SUPPORT_DTD,
            XMLInputFactory.IS_SUPPORTING_EXTERNAL_ENTITIES,
            "http://javax.xml.XMLConstants/property/accessExternalDTD"}) {
            vectors.run("values/c3/" + feature, Vectors.escape(feature), () -> {
                Object context = parseContext.getConstructor().newInstance();
                XMLInputFactory factory =
                    (XMLInputFactory) parseContext.getMethod("getXMLInputFactory").invoke(context);
                return factory.getProperty(feature);
            });
        }
    }

    // ---- cases (image limits) ----

    static String dtd(String root, String subset) {
        return "<!DOCTYPE " + root + " [" + subset + "]>";
    }

    static void cases(Vectors vectors) {
        // Entity expansions: a flat run of references around each limit.
        int[][] flat = {{19, 20, 21, 22}, {63_999, 64_000, 64_001}};
        for (int count : flat[0]) {
            each(vectors, SAX_STAX, "exp/flat/" + count, null,
                root -> utf8(dtd(root, "<!ENTITY e \"x\">") + "<" + root + ">" + repeat("&e;", count) + "</" + root + ">"));
        }
        for (int count : flat[1]) {
            each(vectors, new String[] {"c3", "c4"}, "exp/flat/" + count, null,
                root -> utf8(dtd(root, "<!ENTITY e \"x\">") + "<" + root + ">" + repeat("&e;", count) + "</" + root + ">"));
        }
        // Nested: each &c; is 1 + 4 * (1 + 5) = 25 starts.
        String nested = "<!ENTITY a \"x\"><!ENTITY b \"&a;&a;&a;&a;&a;\"><!ENTITY c \"&b;&b;&b;&b;\">";
        for (int count : new int[] {1, 2, 2559, 2560, 2561}) {
            String[] configs = count <= 2 ? ALL : new String[] {"c3", "c4"};
            each(vectors, configs, "exp/nested/" + count, null,
                root -> utf8(dtd(root, nested) + "<" + root + ">" + repeat("&c;", count) + "</" + root + ">"));
        }
        for (int count : new int[] {20, 21}) {
            each(vectors, SAX_STAX, "exp/attribute/" + count, null,
                root -> utf8(dtd(root, "<!ENTITY e \"x\">") + "<" + root + " a=\"" + repeat("&e;", count) + "\"/>"));
            each(vectors, SAX_STAX, "exp/parameter/" + count, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"<!ENTITY x 'y'>\">" + repeat("%p;", count)) + "<" + root + "/>"));
            each(vectors, SAX_STAX, "exp/mixed/" + count, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"<!ENTITY x 'y'>\">%p;%p;<!ENTITY e \"x\">")
                    + "<" + root + ">" + repeat("&e;", count - 2) + "</" + root + ">"));
        }
        each(vectors, ALL, "exp/predefined/100", null,
            root -> utf8("<" + root + ">" + repeat("&amp;", 100) + "</" + root + ">"));
        each(vectors, ALL, "exp/character-references/100", null,
            root -> utf8("<" + root + ">" + repeat("&#65;", 100) + "</" + root + ">"));
        each(vectors, SAX_STAX, "exp/in-attribute-default/21", null,
            root -> utf8(dtd(root, "<!ENTITY e \"x\"><!ATTLIST " + root + " d CDATA \"" + repeat("&e;", 21) + "\">")
                + "<" + root + "/>"));
        each(vectors, SAX_STAX, "exp/entity-value-reference/21", null,
            root -> utf8(dtd(root, "<!ENTITY e \"x\"><!ENTITY f \"" + repeat("&e;", 21) + "\">")
                + "<" + root + ">&f;</" + root + ">"));
        each(vectors, SAX_STAX, "exp/nested-depth/6", null,
            root -> utf8(dtd(root, "<!ENTITY a \"&b;&b;\"><!ENTITY b \"&c;&c;\"><!ENTITY c \"x\">")
                + "<" + root + ">&a;&a;&a;</" + root + ">"));

        // The hyphenation reader's parser (c4) reads external entities:
        // whether a read one counts; parameter entities and attribute values.
        String external = "<!ENTITY e \"x\"><!ENTITY f SYSTEM \"file:///opt/java/openjdk/release\">";
        for (int count : new int[] {63_998, 63_999, 64_000}) {
            document(vectors, "c4", "exp/external-entity/" + count,
                utf8(dtd("hyphenation-info", external) + "<hyphenation-info>&f;" + repeat("&e;", count) + "</hyphenation-info>"));
        }
        for (int count : new int[] {64_000, 64_001}) {
            document(vectors, "c4", "exp/parameter/" + count,
                utf8(dtd("hyphenation-info", "<!ENTITY % p \"\">" + repeat("%p;", count)) + "<hyphenation-info/>"));
            document(vectors, "c4", "exp/attribute/" + count,
                utf8(dtd("hyphenation-info", "<!ENTITY e \"x\">") + "<hyphenation-info a=\"" + repeat("&e;", count) + "\"/>"));
            document(vectors, "c4", "exp/nested-element/" + count,
                utf8(dtd("hyphenation-info", "<!ENTITY e \"x\">") + "<hyphenation-info>\n<x>" + repeat("&e;", count) + "</x></hyphenation-info>"));
        }
        // Attributes per element.
        for (int count : new int[] {9_999, 10_000, 10_001}) {
            StringBuilder attributes = new StringBuilder();
            for (int index = 0; index < count; index++) {
                attributes.append(" a").append(index).append("=\"\"");
            }
            each(vectors, ALL, "attributes/" + count, null,
                root -> utf8("<" + root + "><e" + attributes + "/></" + root + ">"));
        }

        // Name lengths: 1000 and 1001 UTF-16 units in each position.
        for (int length : new int[] {1000, 1001}) {
            String name = "n" + repeat("a", length - 1);
            String half = repeat("𐀀", length / 2) + (length % 2 == 1 ? "a" : "");
            String[][] positions = {
                {"element", "<%R%><" + name + "/></%R%>"},
                {"attribute", "<%R% " + name + "=\"\"/>"},
                {"pi-target", "<%R%><?" + name + " x?></%R%>"},
                {"doctype", "<!DOCTYPE " + name + "><%R%/>"},
                {"entity-declaration", "<!DOCTYPE %R% [<!ENTITY " + name + " \"x\">]><%R%/>"},
                {"entity-reference", "<!DOCTYPE %R% [<!ENTITY " + name + " \"x\">]><%R%>&" + name + ";</%R%>"},
                {"prefix", "<%R% xmlns:" + name + "=\"u\"><" + name + ":e/></%R%>"},
                {"local-part", "<%R% xmlns:p=\"u\"><p:" + name + "/></%R%>"},
                {"namespace-uri", "<%R% xmlns:p=\"" + name + "\"/>"},
                {"default-namespace-uri", "<%R% xmlns=\"" + name + "\"/>"},
                {"namespace-uri-with-doctype", "<!DOCTYPE %R% []><%R% xmlns:p=\"" + name + "\"/>"},
                {"element-supplementary", "<%R%><" + half + "/></%R%>"},
                {"element-in-entity", "<!DOCTYPE %R% [<!ENTITY e \"<" + name + "/>\">]><%R%>&e;</%R%>"},
                {"element-1.1", "<?xml version=\"1.1\"?><%R%><" + name + "/></%R%>"},
                {"attribute-1.1", "<?xml version=\"1.1\"?><%R% " + name + "=\"\"/>"},
            };
            for (String[] position : positions) {
                each(vectors, ALL, "name/" + position[0] + "/" + length, null,
                    root -> utf8(position[1].replace("%R%", root)));
            }
        }

        // The StAX reader's own behaviour (spec §3), next to c1's.
        String[][] stax = {
            {"cdata", "<%R%><![CDATA[abc]]>d<![CDATA[]]></%R%>"},
            {"element-content-space", "<!DOCTYPE %R% [<!ELEMENT %R% (a)*><!ELEMENT a EMPTY>]><%R%> <a/>\n <a/> </%R%>"},
            {"mixed-content-space", "<!DOCTYPE %R% [<!ELEMENT %R% (#PCDATA|a)*><!ELEMENT a EMPTY>]><%R%> <a/> </%R%>"},
            {"external-dtd-with-subset", "<!DOCTYPE %R% SYSTEM \"x.dtd\" [<!ENTITY e \"x\">]><%R%>&e;</%R%>"},
            {"external-dtd", "<!DOCTYPE %R% SYSTEM \"x.dtd\"><%R%>a</%R%>"},
            {"external-dtd-public", "<!DOCTYPE %R% PUBLIC \"-//x//EN\" \"x.dtd\"><%R%>a</%R%>"},
            {"external-entity", "<!DOCTYPE %R% [<!ENTITY e SYSTEM \"x.ent\">]><%R%>a&e;b</%R%>"},
            {"external-entity-in-attribute", "<!DOCTYPE %R% [<!ENTITY e SYSTEM \"x.ent\">]><%R% a=\"&e;\"/>"},
            {"external-entity-standalone", "<?xml version=\"1.0\" standalone=\"yes\"?><!DOCTYPE %R% [<!ENTITY e SYSTEM \"x.ent\">]><%R%>a&e;b</%R%>"},
            {"unparsed-entity", "<!DOCTYPE %R% [<!NOTATION n SYSTEM \"n\"><!ENTITY e SYSTEM \"x\" NDATA n>]><%R%>a&e;</%R%>"},
            {"external-parameter-entity", "<!DOCTYPE %R% [<!ENTITY % p SYSTEM \"x.ent\">%p;<!ENTITY e \"x\">]><%R%>&e;</%R%>"},
            {"external-parameter-entity-unreferenced", "<!DOCTYPE %R% [<!ENTITY % p SYSTEM \"x.ent\"><!ENTITY e \"x\">]><%R%>&e;</%R%>"},
            {"existing-external-dtd", "<!DOCTYPE %R% SYSTEM \"file:///opt/java/openjdk/release\"><%R%>a</%R%>"},
            {"existing-external-entity", "<!DOCTYPE %R% [<!ENTITY e SYSTEM \"file:///opt/java/openjdk/NOTICE\">]><%R%>a&e;b</%R%>"},
            {"existing-external-parameter-entity", "<!DOCTYPE %R% [<!ENTITY % p SYSTEM \"file:///opt/java/openjdk/NOTICE\">%p;]><%R%>a</%R%>"},
            {"external-entity-declared-unused", "<!DOCTYPE %R% [<!ENTITY e SYSTEM \"x.ent\">]><%R%>a</%R%>"},
            {"root-name-colon-1.1", "<?xml version=\"1.1\"?><:e/>"},
            {"element-name-colon", "<%R%><:e/></%R%>"},
            {"root-name-colon", "<:e/>"},
            {"attribute-name-colon", "<%R% :a=\"1\"/>"},
            {"second-attribute-name-colon", "<%R% b=\"1\" :a=\"1\"/>"},
            {"element-name-colon-1.1", "<?xml version=\"1.1\"?><%R%><:e/></%R%>"},
            {"attribute-name-colon-1.1", "<?xml version=\"1.1\"?><%R% :a=\"1\"/>"},
        };
        for (String[] entry : stax) {
            each(vectors, ALL, "stax/" + entry[0], null, root -> utf8(entry[1].replace("%R%", root)));
        }
        // UCS readers: UCS-4 by detection, UCS-2 and UCS-4 by declaration
        // after UTF-16 detection.
        for (String config : ALL) {
            String root = config.equals("c4") ? "hyphenation-info" : "r";
            String body = "<" + root + ">ab</" + root + ">";
            document(vectors, config, "ucs/ucs4-be", ucs4("<?xml version=\"1.0\"?>" + body, true));
            document(vectors, config, "ucs/ucs4-le", ucs4("<?xml version=\"1.0\"?>" + body, false));
            document(vectors, config, "ucs/ucs4-be-no-declaration", ucs4(body, true));
            String declared2 = "<?xml version=\"1.0\" encoding=\"ISO-10646-UCS-2\"?>" + body;
            document(vectors, config, "ucs/declared-ucs2-le", utf16(declared2, false, false));
            document(vectors, config, "ucs/declared-ucs2-be", utf16(declared2, true, false));
            document(vectors, config, "ucs/declared-ucs2-bom", utf16(declared2, true, true));
            String declared4 = "<?xml version=\"1.0\" encoding=\"ISO-10646-UCS-4\"?>" + body;
            document(vectors, config, "ucs/declared-ucs4-le", utf16(declared4, false, false));
        }
        // An odd byte at the end of a UCS-2 document (StAX: paired with a
        // zero); a long one whose last read is odd (its partner was written
        // by the reader's first read).
        for (String config : SAX_STAX) {
            String declared = "<?xml version=\"1.0\" encoding=\"ISO-10646-UCS-2\"?><r>ab</r>";
            for (int tail : new int[] {0x20, 0x41, 0x0a}) {
                byte[] even = utf16(declared, false, false);
                byte[] odd = java.util.Arrays.copyOf(even, even.length + 1);
                odd[even.length] = (byte) tail;
                document(vectors, config, "ucs/odd-final-byte/" + Integer.toHexString(tail), odd);
            }
            for (int padding : new int[] {5000, 9000, 20000}) {
                String text = "<?xml version=\"1.0\" encoding=\"ISO-10646-UCS-2\"?><r><!--" + repeat("p", padding) + "--></r>";
                byte[] even = utf16(text, false, false);
                byte[] odd = java.util.Arrays.copyOf(even, even.length + 1);
                odd[even.length] = (byte) 0x20;
                document(vectors, config, "ucs/odd-final-byte-long/" + padding, odd);
            }
        }
    }

    static byte[] ucs4(String text, boolean bigEndian) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        text.codePoints().forEach(codePoint -> {
            byte[] four = {(byte) (codePoint >>> 24), (byte) (codePoint >>> 16), (byte) (codePoint >>> 8), (byte) codePoint};
            for (int index = 0; index < 4; index++) {
                out.write(four[bigEndian ? index : 3 - index]);
            }
        });
        return out.toByteArray();
    }

    static byte[] utf16(String text, boolean bigEndian, boolean bom) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        if (bom) {
            out.write(bigEndian ? 0xFE : 0xFF);
            out.write(bigEndian ? 0xFF : 0xFE);
        }
        for (int index = 0; index < text.length(); index++) {
            char unit = text.charAt(index);
            if (bigEndian) {
                out.write(unit >>> 8);
                out.write(unit & 0xFF);
            } else {
                out.write(unit & 0xFF);
                out.write(unit >>> 8);
            }
        }
        return out.toByteArray();
    }

    // ---- reduced (lowered limits: expansions 40 (c1: Tika's 20), total 600,
    // parameter entity 150, replacement 25) ----

    static void reduced(Vectors vectors) {
        // Total entity size: text read inside general entities.
        for (int count = 5; count <= 7; count++) {
            int n = count;
            each(vectors, ALL, "total/text-100/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", 100) + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
        }
        for (int size : new int[] {98, 99, 100, 101, 119, 120, 121}) {
            each(vectors, ALL, "total/text-x5/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", size) + "\">") + "<" + root + ">" + repeat("&e;", 5) + "</" + root + ">"));
        }
        // Declared values add to the total while the DTD is read.
        for (int size : new int[] {599, 600, 601}) {
            each(vectors, ALL, "total/declared/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", size) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "total/declared-two/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", size - 300) + "\"><!ENTITY f \"" + repeat("t", 300) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "total/declared-reference/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", 10) + "\"><!ENTITY f \"&e;" + repeat("t", size - 4) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "total/declared-charref/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY f \"&#65;" + repeat("t", size - 1) + "\">") + "<" + root + "/>"));
        }
        // Markup inside an entity: names, attribute values, comments, PIs,
        // references, CDATA, line ends.
        String[][] markup = {
            {"elements", "<ab>tt</ab>"},
            {"attribute", "<a bc='dd'/>"},
            {"comment", "<!--cccc-->"},
            {"pi", "<?pp dd?>"},
            {"cdata", "<![CDATA[cc]]>"},
            {"builtin", "&amp;&lt;"},
            {"charref", "&#65;&#x42;"},
            {"nested", "&g;"},
            {"newlines", "a&#10;b\nc"},
            {"spaces", "<a>  </a>  <a/>"},
            {"prefixed", "<p:a xmlns:p='u' p:b='c'/>"},
        };
        for (String[] entry : markup) {
            for (int count : new int[] {10, 20, 30, 40}) {
                int n = count;
                each(vectors, ALL, "total/markup/" + entry[0] + "/" + n, null,
                    root -> utf8(dtd(root, "<!ENTITY g \"gg\"><!ENTITY e \"" + entry[1] + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
            }
        }
        // Parameter entity size.
        for (int size : new int[] {149, 150, 151}) {
            each(vectors, ALL, "parameter/declared/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"" + repeat("t", size) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "parameter/declared-twice/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"" + repeat("t", size - 75) + "\"><!ENTITY % p \"" + repeat("t", 75) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "parameter/two-names/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"" + repeat("t", size - 75) + "\"><!ENTITY % q \"" + repeat("t", 75) + "\">") + "<" + root + "/>"));
            each(vectors, ALL, "parameter/general-same-name/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"" + repeat("t", size - 75) + "\"><!ENTITY p \"" + repeat("t", 75) + "\">") + "<" + root + "/>"));
        }
        for (int count : new int[] {1, 3, 4, 5, 8}) {
            int n = count;
            each(vectors, ALL, "parameter/referenced/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"<!ENTITY x '" + repeat("t", 20) + "'>\">" + repeat("%p;", n)) + "<" + root + "/>"));
        }
        // Entity replacement: nodes produced inside general entities.
        String[][] nodes = {
            {"element", "<a/>"},
            {"element-text", "<a>t</a>"},
            {"attributes", "<a b='1' c='2'/>"},
            {"text", "t"},
            {"comment", "<!--c-->"},
            {"pi", "<?p d?>"},
            {"cdata", "<![CDATA[c]]>"},
            {"reference", "&g;"},
            {"builtin", "&amp;"},
            {"charref", "&#65;"},
        };
        for (String[] entry : nodes) {
            for (int count = 1; count <= 30; count++) {
                int n = count;
                each(vectors, ALL, "replacement/" + entry[0] + "/" + n, null,
                    root -> utf8(dtd(root, "<!ENTITY g \"g\"><!ENTITY e \"" + entry[1] + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
            }
        }
        // Where the hyphenation reader's parser (c4) meets the size and node
        // limits: entity text across its 64-unit loads, names, spaces and
        // line ends, attribute values, external and nested entities.
        for (int size : new int[] {1, 63, 64, 65, 66, 127, 128, 129, 150, 199, 200, 201, 599, 600, 601}) {
            for (int refs : new int[] {1, 2, 3, 4}) {
                int n = refs;
                each(vectors, C4, "total/chunk/" + size + "/" + n, null,
                    root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", size) + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
            }
        }
        String[][] chunked = {
            {"name-70", "<" + repeat("n", 70) + "/>"},
            {"name-130", "<" + repeat("n", 130) + "/>"},
            {"name-after-62", repeat("t", 62) + "<abcdef/>"},
            {"attribute-70", "<a b='" + repeat("v", 70) + "'/>"},
            {"attribute-name-70", "<a " + repeat("b", 70) + "='v'/>"},
            {"spaces-70", "<a" + repeat(" ", 70) + "/>"},
            {"text-spaces-70", repeat(" ", 70)},
            {"newlines-70", repeat("&#10;", 3) + repeat("\n", 70)},
            {"crlf-40", repeat("\r\n", 40)},
            {"comment-70", "<!--" + repeat("c", 70) + "-->"},
            {"pi-70", "<?p " + repeat("d", 70) + "?>"},
            {"cdata-70", "<![CDATA[" + repeat("c", 70) + "]]>"},
            {"brackets-70", repeat("]", 70)},
            {"nested-70", repeat("t", 30) + "&g;" + repeat("t", 40)},
            {"end-tag-70", "<" + repeat("n", 30) + ">" + repeat("t", 10) + "</" + repeat("n", 30) + ">"},
            {"prefixed-70", "<p:" + repeat("a", 30) + " xmlns:p='" + repeat("u", 20) + "' p:b='c'/>"},
            {"charrefs-30", repeat("&#65;", 30)},
            {"builtins-30", repeat("&amp;", 30)},
            {"mixed", "t<a>t<b c='d'>&#65;&amp;</b></a>\n<!--x--><?y z?>"},
        };
        for (String[] entry : chunked) {
            for (int refs : new int[] {1, 2, 3, 5, 8, 13}) {
                int n = refs;
                each(vectors, C4, "total/shape/" + entry[0] + "/" + n, null,
                    root -> utf8(dtd(root, "<!ENTITY g \"" + repeat("g", 7) + "\"><!ENTITY e \"" + entry[1] + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
                each(vectors, C4, "replacement/shape/" + entry[0] + "/" + n, null,
                    root -> utf8(dtd(root, "<!ENTITY g \"<g/>\"><!ENTITY e \"" + entry[1] + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
            }
        }
        for (int refs : new int[] {1, 2, 3, 5, 8}) {
            int n = refs;
            each(vectors, C4, "total/in-attribute/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("v", 70) + "\">") + "<" + root + " a=\"" + repeat("&e;", n) + "\"/>"));
            each(vectors, C4, "total/external/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY f SYSTEM \"file:///opt/java/openjdk/release\">") + "<" + root + ">" + repeat("&f;", n) + "</" + root + ">"));
            each(vectors, C4, "total/declared-then-text/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY e \"" + repeat("t", 250) + "\"><!ENTITY f \"" + repeat("t", 250) + "\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
        }
        // Declared values across the document's own reads (8,192 characters
        // at most): the total is checked after each scanLiteral call.
        for (int size : new int[] {500, 7000, 8100, 8200, 9000, 20000}) {
            for (int count : new int[] {1, 2, 3}) {
                int n = count;
                each(vectors, C4, "total/declared-long/" + size + "/" + n, null, root -> {
                    StringBuilder many = new StringBuilder();
                    for (int index = 0; index < n; index++) {
                        many.append("<!ENTITY d").append(index).append(" \"").append(repeat("t", size / n)).append("\">");
                    }
                    return utf8(dtd(root, many.toString()) + "<" + root + "/>");
                });
                each(vectors, C4, "parameter/declared-long/" + size + "/" + n, null, root -> {
                    StringBuilder many = new StringBuilder();
                    for (int index = 0; index < n; index++) {
                        many.append("<!ENTITY % p \"").append(repeat("t", size / n / 50)).append("&#65;&#x10000;\n").append("\">");
                    }
                    return utf8(dtd(root, many.toString()) + "<" + root + "/>");
                });
            }
        }
        for (int size : new int[] {60, 64, 70, 149, 150, 151, 300}) {
            each(vectors, C4, "parameter/referenced-text/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"<!ENTITY x '" + repeat("t", size - 16) + "'>\">%p;%p;") + "<" + root + "/>"));
            each(vectors, C4, "parameter/with-reference/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY e \"ee\"><!ENTITY % p \"&e;" + repeat("t", size - 3) + "\">") + "<" + root + "/>"));
            each(vectors, C4, "parameter/with-charrefs/" + size, null,
                root -> utf8(dtd(root, "<!ENTITY % p \"" + repeat("&#65;", 5) + repeat("t", size - 5) + "\">") + "<" + root + "/>"));
        }
        // Expansions under the lowered StAX limit (c1 keeps Tika's 20).
        for (int count : new int[] {20, 21, 39, 40, 41}) {
            int n = count;
            each(vectors, ALL, "expansions/flat/" + n, null,
                root -> utf8(dtd(root, "<!ENTITY e \"x\">") + "<" + root + ">" + repeat("&e;", n) + "</" + root + ">"));
        }
        // Two parses in a row: counts start again.
        for (String config : SAX_STAX) {
            byte[] first = utf8(dtd("r", "<!ENTITY e \"x\">") + "<r>" + repeat("&e;", 15) + "</r>");
            vectors.run(config + "/fresh-counts/second-of-two", Vectors.hex(first), () -> {
                String one = config.equals("c1") ? c1(first) : c3(first);
                String two = config.equals("c1") ? c1(first) : c3(first);
                return one + "||" + two;
            });
        }
    }

    /** The c4 size and node limits at the image's own values: large documents. */
    static void large(Vectors vectors) {
        // The c4 size and node limits at the image's own values.
        for (int count : new int[] {50_000, 50_001}) {
            document(vectors, "c4", "total/text-1000/" + count,
                utf8(dtd("hyphenation-info", "<!ENTITY e \"" + repeat("t", 1000) + "\">") + "<hyphenation-info>" + repeat("&e;", count) + "</hyphenation-info>"));
        }
        for (int count : new int[] {2, 3, 4}) {
            document(vectors, "c4", "replacement/nested/" + count,
                utf8(dtd("hyphenation-info", "<!ENTITY a \"" + repeat("<b/>", 1000) + "\"><!ENTITY c \"" + repeat("&a;", 1000) + "\">")
                    + "<hyphenation-info>" + repeat("&c;", count) + "</hyphenation-info>"));
        }
        for (int size : new int[] {1_000_000, 1_000_001}) {
            document(vectors, "c4", "parameter/declared/" + size,
                utf8(dtd("hyphenation-info", "<!ENTITY % p \"" + repeat("t", size) + "\">") + "<hyphenation-info/>"));
        }
    }

    // ---- nodes: where the hyphenation reader's parser counts each node ----

    /**
     * Under the lowered node limit (25): an entity `p` making 25 - k empty
     * elements, then an entity `e` of the shape under test, so the parse
     * fails at e's (k+1)th node, where the location shows it is counted.
     * A character reference in a shape is written `&#38;#N;`, so that the
     * replacement text holds it.
     */
    static void nodes(Vectors vectors) {
        String[][] shapes = {
            {"text-start", "t<b/>"},
            {"text-end", "<b/>t"},
            {"text-end-tag", "<a>t</a>"},
            {"text-ref", "<a>t&amp;</a>"},
            {"text-charref", "<a>t&#38;#65;t</a>"},
            {"text-entity", "<a>t&g;t</a>"},
            {"text-pi", "<a>t<?y z?></a>"},
            {"text-comment", "<a>t<!--x--></a>"},
            {"text-cdata", "<a>t<![CDATA[c]]></a>"},
            {"text-start-tag", "<a>t<b/></a>"},
            {"charref-start", "&#38;#65;<b/>"},
            {"charref-in", "<a>&#38;#65;</a>"},
            {"charrefs-in", "<a>&#38;#65;&#38;#66;</a>"},
            {"charref-ref", "<a>&#38;#65;&amp;</a>"},
            {"ref-in", "<a>&amp;</a>"},
            {"refs-in", "<a>&amp;&lt;</a>"},
            {"ref-text", "<a>&amp;t</a>"},
            {"ref-start", "&amp;<b/>"},
            {"attr-charref", "<b c='d'>&#38;#65;</b>"},
            {"attr-text", "<b c='d'>t</b>"},
            {"newline", "<a>\n</a>"},
            {"newline-tag", "\n<b/>"},
            {"comment", "<!--x--><b/>"},
            {"pi", "<?y z?><b/>"},
            {"cdata", "<![CDATA[c]]><b/>"},
            {"cdata-in", "<a><![CDATA[c]]></a>"},
            {"empty-in", "<a></a>"},
            {"nested", "<a><b/></a>"},
            {"spaces-in", "<a>  </a>"},
            {"mixed", "t<a>t<b c='d'>&#38;#65;&amp;</b></a>\n<!--x--><?y z?>"},
            {"entity-in", "<a>&g;</a>"},
            {"entity-text", "<a>&h;</a>"},
            {"entity-start", "&h;<b/>"},
        };
        for (String[] shape : shapes) {
            for (int k = 0; k <= 8; k++) {
                int before = 25 - k;
                String subset = "<!ENTITY g \"<g/>\"><!ENTITY h \"hh\"><!ENTITY p \"" + repeat("<a/>", before)
                    + "\"><!ENTITY e \"" + shape[1] + "\">";
                document(vectors, "c4", "nodes/" + shape[0] + "/" + k,
                    utf8(dtd("hyphenation-info", subset) + "<hyphenation-info>&p;&e;</hyphenation-info>"));
            }
        }
    }

    // ---- pool: a UCS-2 document of odd length after an earlier parse ----

    static void pool(Vectors vectors) {
        String declared = "<?xml version=\"1.0\" encoding=\"ISO-10646-UCS-2\"?><r>ab</r>";
        byte[] even = utf16(declared, false, false);
        byte[] odd = java.util.Arrays.copyOf(even, even.length + 1);
        odd[even.length] = 0x20;
        for (String config : new String[] {"c1", "c4"}) {
            for (char filler : new char[] {'a', 'b', ' ', '\u0000'}) {
                byte[] earlier = utf8("<r><!--" + repeat(String.valueOf(filler == 0 ? 'z' : filler), 9000) + "--></r>");
                if (filler == 0) {
                    earlier = utf8("<r/>");
                }
                byte[] first = earlier;
                vectors.run("pool/" + config + "/after-" + Integer.toHexString(filler), Vectors.hex(odd), () -> {
                    if (config.equals("c1")) {
                        c1(first);
                        return c1(odd);
                    }
                    c4(first);
                    return c4(odd);
                });
            }
        }
    }

    // ---- fuzz ----

    static void fuzz(Vectors vectors, SplittableRandom random, int count) {
        for (int index = 0; index < count; index++) {
            String doc = randomDocument(random);
            byte[] bytes = utf8(doc);
            String config = random.nextBoolean() ? "c1" : "c3";
            document(vectors, config, "fuzz/" + index, bytes);
        }
    }

    /** The snippets the `align` grid places at every load alignment. */
    static final String[][] ALIGN_SNIPPETS = {
        {"space", "<a b='v'/>"},
        {"spaces", "<a  \n b='v'/>"},
        {"lf1", "\ny"}, {"lf2", "\n\ny"}, {"lf3", "\n\n\ny"}, {"lf4", "\n\n\n\ny"},
        {"cr1", "\ry"}, {"cr2", "\r\ry"}, {"crlf1", "\r\ny"}, {"crlf2", "\r\n\r\ny"},
        {"lfmarkup", "\n\n<a/>"},
        {"charref", "&#38;#65;y"}, {"hexref", "&#38;#x41;y"},
        {"named", "&z;y"}, {"named2", "&z;&z;y"}, {"named-markup", "&z;<a/>y"},
        {"builtin", "&amp;y"}, {"builtin-gt", "<a b='&gt;&quot;'/>"},
        {"pi", "<?p d?>"}, {"comment", "<!--c-->"}, {"cdata", "<![CDATA[d]]>"},
        {"endtag", "<c>t</c>"}, {"attrref", "<a b='x&z;x'/>"},
    };

    /**
     * Each snippet after a run of `x` (0 to 130 units: every alignment to
     * the 64-unit loads, twice), the size total (`G` filler units before)
     * or the node count (`N` empty elements before) swept so the limit
     * trips at every step through the snippet.
     */
    static void align(Vectors vectors, String only, int stride) {
        alignStride = stride;
        for (String[] snippet : ALIGN_SNIPPETS) {
            if (!only.equals("all") && !only.equals(snippet[0])) {
                continue;
            }
            for (int pad = 0; pad <= 130; pad++) {
                String value = "x".repeat(pad) + snippet[1] + "x";
                String head = "<!DOCTYPE r [<!ENTITY z \"z\"><!ENTITY e \"" + value + "\">";
                // The size: four 104-unit expansions and a filler `h` of
                // `fill` units before `e` (declared values stay under the
                // limit, the total restarts after the subset). The least
                // failing `fill` trips at the end; each more moves the trip
                // one step back through `e`.
                int least = leastFailing(pad, snippet[1]);
                for (int fill = least; fill >= 0 && fill <= least + pad + snippet[1].length() + 8; fill++) {
                    alignDocument(vectors, "align/size/" + snippet[0] + "/" + pad + "/" + fill,
                        sizeDocument(pad, snippet[1], fill));
                }
                for (int nodes = 14; nodes <= 25; nodes++) {
                    String doc = head + "<!ENTITY g \"" + "<b/>".repeat(nodes) + "\">]><r>&g;&e;</r>";
                    alignDocument(vectors, "align/nodes/" + snippet[0] + "/" + pad + "/" + nodes, doc);
                }
            }
        }
    }

    static int alignStride = 1;
    static int alignCount;

    /** Every `alignStride`th case of the grid. */
    static void alignDocument(Vectors vectors, String id, String doc) {
        if (alignCount++ % alignStride == 0) {
            document(vectors, "c4", id, utf8(doc));
        }
    }

    static String sizeDocument(int pad, String snippet, int fill) {
        return "<!DOCTYPE r [<!ENTITY z \"z\"><!ENTITY e \"" + "x".repeat(pad) + snippet + "x\">"
            + "<!ENTITY g \"" + "t".repeat(100) + "<b/>\"><!ENTITY h \"" + "t".repeat(fill) + "<b/>\">]>"
            + "<r>&g;&g;&g;&g;&h;&e;</r>";
    }

    /** The least filler with which the size limit trips (-1: none up to 400). */
    static int leastFailing(int pad, String snippet) {
        int low = 0;
        int high = 400;
        if (!c4(utf8(sizeDocument(pad, snippet, high))).contains("JAXP00010004")) {
            return -1;
        }
        while (low < high) {
            int middle = (low + high) / 2;
            if (c4(utf8(sizeDocument(pad, snippet, middle))).contains("JAXP00010004")) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        return low;
    }

    /** Entity values the stream ends in, after line ends and other text. */
    static void literalEnd(Vectors vectors) {
        String head = "<!DOCTYPE r [<!ENTITY e0 \"x\"><!ENTITY e1 \"";
        String[] prefixes = {"", "a", "&e0;", "&#65;", "ab"};
        String[] ends = {"\n", "\n\n", "\n\n\n", "\r\n\r\n", "\n\n\nb", "\n\n\n "};
        int index = 0;
        for (String prefix : prefixes) {
            for (String end : ends) {
                document(vectors, "c4", "literal-end/" + index++, utf8(head + prefix + end));
            }
        }
        document(vectors, "c4", "literal-end/" + index++, utf8("<!DOCTYPE r [<!ENTITY e1 \"a\n\n\nb\">]><r/>"));
        document(vectors, "c4", "literal-end/" + index++, utf8("<!DOCTYPE r [<!ENTITY e1 \"a\n\n\nb\n\n\n"));
        document(vectors, "c4", "literal-end/" + index, utf8("<!DOCTYPE r [<!ENTITY e1 \"a\n\n\nb\n\n\nc"));
    }

    /** Random documents for the hyphenation reader's parser, with long runs. */
    static void c4Fuzz(Vectors vectors, SplittableRandom random, int count) {
        wide = true;
        for (int index = 0; index < count; index++) {
            document(vectors, "c4", "c4fuzz/" + index, utf8(randomDocument(random)));
        }
    }

    /** Whether the generator also makes long runs, names and line ends. */
    static boolean wide;

    static String randomDocument(SplittableRandom random) {
        List<String> general = new ArrayList<>();
        StringBuilder subset = new StringBuilder();
        int entities = random.nextInt(0, 5);
        for (int index = 0; index < entities; index++) {
            String name = "e" + index;
            subset.append("<!ENTITY ").append(name).append(" \"").append(randomContent(random, general, 3)).append("\">");
            general.add(name);
        }
        if (random.nextInt(4) == 0) {
            int size = random.nextInt(0, 200);
            subset.append("<!ENTITY % p \"").append(repeat("t", size)).append("\">");
            if (random.nextBoolean()) {
                subset.append("<!ENTITY % q \"<!ENTITY x '").append(repeat("u", random.nextInt(0, 60))).append("'>\">");
                subset.append(repeat("%q;", random.nextInt(0, 4)));
            }
        }
        StringBuilder doc = new StringBuilder();
        if (subset.length() > 0 || random.nextBoolean()) {
            doc.append("<!DOCTYPE r [").append(subset).append("]>");
        }
        doc.append("<r>");
        int pieces = random.nextInt(0, 12);
        for (int index = 0; index < pieces; index++) {
            doc.append(randomContent(random, general, 2));
        }
        doc.append("</r>");
        return doc.toString();
    }

    static String randomContent(SplittableRandom random, List<String> entities, int depth) {
        StringBuilder out = new StringBuilder();
        int pieces = random.nextInt(0, 5);
        for (int index = 0; index < pieces; index++) {
            int kind = random.nextInt(wide ? 14 : 9);
            switch (kind) {
                case 9 -> out.append(repeat("t", random.nextInt(40, 140)));
                case 10 -> out.append("<").append(repeat("n", random.nextInt(1, 90)))
                    .append(random.nextBoolean() ? " b='" + repeat("v", random.nextInt(0, 90)) + "'" : "").append("/>");
                case 11 -> out.append(repeat(random.nextBoolean() ? " " : "\n", random.nextInt(1, 90)));
                case 12 -> out.append(repeat("\r\n", random.nextInt(1, 40)));
                case 13 -> out.append("<?p ").append(repeat("d", random.nextInt(0, 80))).append("?>");
                case 0 -> out.append(repeat("t", random.nextInt(1, 40)));
                case 1 -> out.append("<a").append(random.nextBoolean() ? " b='" + repeat("v", random.nextInt(0, 8)) + "'" : "").append("/>");
                case 2 -> {
                    if (depth > 0) {
                        out.append("<c>").append(randomContent(random, entities, depth - 1)).append("</c>");
                    }
                }
                case 3, 4 -> {
                    if (!entities.isEmpty()) {
                        out.append('&').append(entities.get(random.nextInt(entities.size()))).append(';');
                    }
                }
                case 5 -> out.append("&#65;");
                case 6 -> out.append("&amp;");
                case 7 -> out.append("<!--").append(repeat("m", random.nextInt(0, 10))).append("-->");
                default -> out.append("<![CDATA[").append(repeat("d", random.nextInt(0, 10))).append("]]>");
            }
        }
        return out.toString();
    }

    // ---- Copy everything below into a new probe unchanged. ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
