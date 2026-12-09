import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDDocumentInformation;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageContentStream;
import org.apache.pdfbox.pdmodel.common.PDMetadata;
import org.apache.pdfbox.pdmodel.font.PDType1Font;

/**
 * Writes pdf-xmp/NNNN.pdf: one page of text and a catalog /Metadata
 * stream holding a crafted XMP packet, and cases.txt naming each case.
 * Usage: java -cp .:$CP GenPdfXmp <out>
 */
public class GenPdfXmp {
    static final String RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    static final String NAMESPACES = " xmlns:dc=\"http://purl.org/dc/elements/1.1/\""
        + " xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\""
        + " xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\""
        + " xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\""
        + " xmlns:stRef=\"http://ns.adobe.com/xap/1.0/sType/ResourceRef#\""
        + " xmlns:stEvt=\"http://ns.adobe.com/xap/1.0/sType/ResourceEvent#\""
        + " xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"";

    /** One case: its name, the stream's bytes, how to store them. */
    static final class Case {
        final String name;
        final byte[] bytes;
        final String mode;
        final boolean information;

        Case(String name, byte[] bytes, String mode, boolean information) {
            this.name = name;
            this.bytes = bytes;
            this.mode = mode;
            this.information = information;
        }
    }

    static final List<Case> CASES = new ArrayList<>();

    static void add(String name, String packet) {
        CASES.add(new Case(name, packet.getBytes(StandardCharsets.UTF_8), "raw", false));
    }

    static void add(String name, String packet, boolean information) {
        CASES.add(new Case(name, packet.getBytes(StandardCharsets.UTF_8), "raw", information));
    }

    static String packet(String body) {
        return "<?xpacket begin=\"﻿\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n"
            + "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"" + RDF + "\">\n"
            + body + "\n</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>";
    }

    static String description(String body) {
        return "<rdf:Description rdf:about=\"\"" + NAMESPACES + ">\n" + body + "\n</rdf:Description>";
    }

    static String alt(String name, String items) {
        return "<" + name + "><rdf:Alt>" + items + "</rdf:Alt></" + name + ">";
    }

    static String li(String lang, String value) {
        return lang == null ? "<rdf:li>" + value + "</rdf:li>"
            : "<rdf:li xml:lang=\"" + lang + "\">" + value + "</rdf:li>";
    }

    static void cases() {
        String full = alt("dc:title", li("x-default", "Full Title"))
            + "<dc:creator><rdf:Seq><rdf:li>Ann</rdf:li><rdf:li>Bob</rdf:li></rdf:Seq></dc:creator>"
            + alt("dc:description", li("x-default", "Described"))
            + "<dc:contributor><rdf:Bag><rdf:li>C1</rdf:li><rdf:li>C2</rdf:li></rdf:Bag></dc:contributor>"
            + "<dc:subject><rdf:Bag><rdf:li>s</rdf:li></rdf:Bag></dc:subject>"
            + "<xmp:CreateDate>2020-01-02T03:04:05Z</xmp:CreateDate>"
            + "<xmp:ModifyDate>2021-02-03T04:05:06+05:30</xmp:ModifyDate>"
            + "<xmp:MetadataDate>2022-03-04T05:06:07-08:00</xmp:MetadataDate>"
            + "<xmp:CreatorTool>Tool</xmp:CreatorTool><xmp:Label>L</xmp:Label>"
            + "<xmp:Nickname>N</xmp:Nickname><xmp:Rating>3</xmp:Rating><xmp:Title>Basic Title</xmp:Title>"
            + "<xmp:Identifier><rdf:Bag><rdf:li>i1</rdf:li><rdf:li>i2</rdf:li></rdf:Bag></xmp:Identifier>"
            + "<xmp:Advisory><rdf:Bag><rdf:li>a1</rdf:li></rdf:Bag></xmp:Advisory>"
            + "<pdf:Producer>P</pdf:Producer><pdf:Keywords>k1, k2</pdf:Keywords><pdf:PDFVersion>1.4</pdf:PDFVersion>"
            + "<xmpMM:DocumentID>uuid:doc</xmpMM:DocumentID>"
            + "<xmpMM:DerivedFrom rdf:parseType=\"Resource\"><stRef:documentID>d</stRef:documentID>"
            + "<stRef:instanceID>i</stRef:instanceID></xmpMM:DerivedFrom>"
            + "<xmpMM:History><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><stEvt:action>created</stEvt:action>"
            + "<stEvt:instanceID>e1</stEvt:instanceID><stEvt:when>2020-01-01T00:00:00Z</stEvt:when>"
            + "<stEvt:softwareAgent>agent</stEvt:softwareAgent></rdf:li></rdf:Seq></xmpMM:History>"
            + "<pdfaid:part>2</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>";
        add("full", packet(description(full)));
        add("full-with-information", packet(description(full)), true);
        add("empty-description", packet(description("")));
        add("empty-description-with-information", packet(description("")), true);
        add("no-description", packet(""));
        add("namespaces-on-rdf", "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"" + RDF + "\""
            + NAMESPACES + "><rdf:Description rdf:about=\"\">" + alt("dc:title", li("x-default", "T"))
            + "<xmp:CreatorTool>T</xmp:CreatorTool></rdf:Description></rdf:RDF></x:xmpmeta>");
        add("attributes", packet("<rdf:Description rdf:about=\"about\"" + NAMESPACES
            + " xmp:CreatorTool=\"AttrTool\" pdf:Producer=\"AttrProducer\" xmpMM:DocumentID=\"id\""
            + " pdfaid:part=\"1\" pdfaid:conformance=\"A\" xmp:Rating=\"\"/>"));
        add("separate-descriptions", packet(
            "<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">"
            + alt("dc:title", li("x-default", "Sep")) + "</rdf:Description>"
            + "<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">"
            + "<xmp:CreatorTool>SepTool</xmp:CreatorTool></rdf:Description>"
            + "<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">"
            + "<xmp:Label>Second</xmp:Label></rdf:Description>"));
        add("two-prefixes", packet("<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\""
            + " xmlns:b=\"http://ns.adobe.com/xap/1.0/\"><b:CreatorTool>B</b:CreatorTool>"
            + "<xmp:Label>X</xmp:Label></rdf:Description>"));
        add("two-prefixes-reversed", packet("<rdf:Description rdf:about=\"\" xmlns:z=\"http://ns.adobe.com/xap/1.0/\""
            + " xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"><z:CreatorTool>Z</z:CreatorTool>"
            + "<xmp:Label>X</xmp:Label></rdf:Description>"));
        add("other-prefix-dc", packet("<rdf:Description rdf:about=\"\" xmlns:d=\"http://purl.org/dc/elements/1.1/\">"
            + alt("d:title", li("x-default", "Other")) + alt("dc:title", li("x-default", "Literal"))
            + "</rdf:Description>"));
        add("languages", packet(description(alt("dc:title", li("de", "Deutsch") + li("x-default", "Default")
            + li(null, "None")) + alt("dc:description", li(null, "") + li("en", "English") + li("fr", "French")))));
        add("empty-title", packet(description(alt("dc:title", li("x-default", "")))), true);
        add("duplicate-languages", packet(description(alt("dc:title", li("en", "First") + li("en", "Second")))));
        add("nested-li", packet(description(alt("dc:title", "<rdf:li xml:lang=\"x-default\">outer<rdf:Alt>"
            + li("x-default", "inner") + "</rdf:Alt>tail</rdf:li>"))));
        add("split-text", packet(description(alt("dc:title", li("x-default", "a<?pi data?>b"))
            + "<xmp:CreatorTool>x<b>y</b>z</xmp:CreatorTool><xmp:Label>p<b/></xmp:Label>")));
        add("entities", packet(description(alt("dc:title", li("x-default", "a &amp; b &#x263A; &lt;c&gt;")))));
        add("whitespace", packet(description(alt("dc:title", li("x-default", "  ")) + "<xmp:CreatorTool>   </xmp:CreatorTool>"
            + "<pdf:Producer>\n</pdf:Producer>")), true);
        add("title-plain", packet(description("<dc:title>Plain</dc:title>")));
        add("creator-bag", packet(description("<dc:creator><rdf:Bag><rdf:li>B1</rdf:li></rdf:Bag></dc:creator>"
            + "<dc:contributor><rdf:Seq><rdf:li>S1</rdf:li><rdf:li>S2</rdf:li></rdf:Seq></dc:contributor>")), true);
        add("creator-empty-bag", packet(description("<dc:creator><rdf:Bag/></dc:creator>")), true);
        add("creator-plain", packet(description("<dc:creator>Plain</dc:creator>")), true);
        add("creator-mixed", packet(description("<dc:creator><rdf:Seq><rdf:li>A</rdf:li>text<x:y xmlns:x=\"u:x\"/>"
            + "<rdf:li></rdf:li><rdf:li><rdf:Bag><rdf:li>deep</rdf:li></rdf:Bag></rdf:li></rdf:Seq></dc:creator>")));
        String[] dates = {"2020", "2020-06", "2020-13-45T25:61:61", "2020-01-02T03:04:05+05:30",
            "2020-01-02T03:04:05-05:30", "2020-01-02T03:04:05Z", "20x", "", " ", "D:20200102030405+01'00'",
            "2020-01-02T03:04", "2020-01-02T03:04:05+05", "1999-12-31T23:59:59-12:00"};
        for (int i = 0; i < dates.length; i++) {
            add("date-" + i, packet(description("<xmp:CreateDate>" + dates[i] + "</xmp:CreateDate>"
                + "<xmp:ModifyDate>" + dates[i] + "</xmp:ModifyDate>")));
        }
        add("rating-plus", packet(description("<xmp:Rating>+3</xmp:Rating>")));
        add("rating-bad", packet(description("<xmp:Rating>abc</xmp:Rating><xmp:Label>before</xmp:Label>")), true);
        add("pdfaid-part-bad", packet(description("<pdfaid:part>x</pdfaid:part>")), true);
        add("pdfaid-conformance-only", packet(description("<pdfaid:conformance>U</pdfaid:conformance>")));
        add("pdfaid-part-only", packet(description("<pdfaid:part>3</pdfaid:part>")));
        add("history", packet(description("<xmpMM:History><rdf:Seq>"
            + "<rdf:li><stEvt:action>a</stEvt:action></rdf:li>"
            + "<rdf:li><stEvt:instanceID>i2</stEvt:instanceID></rdf:li>"
            + "<rdf:li><stEvt:instanceID>i3</stEvt:instanceID><stEvt:action>a3</stEvt:action></rdf:li>"
            + "<rdf:li><stEvt:instanceID>i4</stEvt:instanceID><stEvt:action>a4</stEvt:action><stEvt:when>x</stEvt:when>"
            + "<stEvt:softwareAgent>s4</stEvt:softwareAgent></rdf:li>"
            + "<rdf:li><stEvt:instanceID>i5</stEvt:instanceID><stEvt:action>a5</stEvt:action><stEvt:when>2020</stEvt:when></rdf:li>"
            + "<rdf:li><stEvt:instanceID> </stEvt:instanceID></rdf:li>"
            + "<rdf:li rdf:parseType=\"Resource\" stEvt:instanceID=\"attr\"/>"
            + "</rdf:Seq></xmpMM:History>")));
        add("derived-partial", packet(description("<xmpMM:DerivedFrom><stRef:documentID>d</stRef:documentID></xmpMM:DerivedFrom>")));
        add("rendition-of", packet(description("<xmpMM:RenditionOf><stRef:instanceID>r</stRef:instanceID></xmpMM:RenditionOf>")));
        add("nested-description", packet(description("<dc:creator><rdf:Seq><rdf:li><rdf:Description"
            + " xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"><xmp:CreatorTool>Inner</xmp:CreatorTool>"
            + "</rdf:Description></rdf:li></rdf:Seq></dc:creator>")));
        add("default-namespace", packet("<rdf:Description xmlns=\"http://purl.org/dc/elements/1.1/\">"
            + "<title>Default</title></rdf:Description>"));
        // Malformed packets: the DOM build throws.
        add("unclosed", packet(description(alt("dc:title", li("x-default", "U")))).replace("</x:xmpmeta>", ""));
        add("truncated", packet(description(alt("dc:title", li("x-default", "T")))).substring(0, 300));
        add("mismatched", packet(description("<dc:title></dc:titel>")));
        add("unbound-prefix", packet(description("<q:x>1</q:x>")));
        add("invalid-character", packet(description("<xmp:Label>\u0001</xmp:Label>")));
        add("two-roots", packet(description("")) + "<extra/>");
        add("garbage", "not xml at all");
        add("undeclared-entity", packet(description("<xmp:Label>&nbsp;</xmp:Label>")));
        CASES.add(new Case("empty-stream", new byte[0], "raw", false));
        CASES.add(new Case("utf16", packet(description(alt("dc:title", li("x-default", "Sixteen é"))))
            .getBytes(StandardCharsets.UTF_16), "raw", false));
        CASES.add(new Case("latin1", ("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>" + packet(description(
            alt("dc:title", li("x-default", "Latin é")))).replace("﻿", ""))
            .getBytes(StandardCharsets.ISO_8859_1), "raw", false));
        CASES.add(new Case("nul-character", packet(description(alt("dc:title", li("x-default", "X"))))
            .replace("X", "\u0000").getBytes(StandardCharsets.UTF_8), "raw", false));
        byte[] malformed = packet(description(alt("dc:title", li("x-default", "X~Y"))))
            .getBytes(StandardCharsets.UTF_8);
        for (int i = 0; i < malformed.length; i++) {
            if (malformed[i] == '~') {
                malformed[i] = (byte) 0xFF;
            }
        }
        CASES.add(new Case("bad-utf8", malformed, "raw", false));
        CASES.add(new Case("flate", packet(description(alt("dc:title", li("x-default", "Flated"))))
            .getBytes(StandardCharsets.UTF_8), "flate", false));
        CASES.add(new Case("broken-flate", "garbage that is not deflate".getBytes(StandardCharsets.UTF_8),
            "raw-flate", false));
        CASES.add(new Case("not-a-stream", new byte[0], "dictionary", false));
        CASES.add(new Case("comment", packet(description("<!-- c --><xmp:Label>c</xmp:Label>"))
            .getBytes(StandardCharsets.UTF_8), "raw", false));
        moreCases();
    }

    /** Comments, CDATA sections, document types, entities, encodings, line ends, dates. */
    static void moreCases() {
        add("comment-split", packet(description(alt("dc:title", li("x-default", "before<!-- c -->after"))
            + "<xmp:CreatorTool>tool<!-- c --></xmp:CreatorTool><xmp:Label><!-- c -->label</xmp:Label>")), true);
        add("cdata-last", packet(description(alt("dc:title", li("x-default", "text<![CDATA[data]]>"))
            + "<xmp:CreatorTool><![CDATA[data]]>tail</xmp:CreatorTool>")), true);
        add("cdata-empty", packet(description(alt("dc:title", li("x-default", "text<![CDATA[]]>"))
            + "<xmp:CreatorTool>a<![CDATA[b]]><![CDATA[c]]></xmp:CreatorTool>")), true);
        add("cdata-markup", packet(description(alt("dc:title", li("x-default", "<![CDATA[<b>&amp;</b>]]>")))));
        String doctype = "<!DOCTYPE x:xmpmeta [\n<!ENTITY e \"Ent\">\n<!ENTITY z ''>\n<!-- c -->\n"
            + "<!ENTITY e \"Second\">\n<!ATTLIST rdf:Description xmp:Nickname CDATA \"Defaulted\">\n"
            + "<!ATTLIST rdf:Description xmlns:pdf CDATA #FIXED \"http://ns.adobe.com/pdf/1.3/\">\n"
            + "<!ATTLIST rdf:Description pdf:Producer CDATA 'Fixed producer'>\n"
            + "<!ELEMENT rdf:Alt (rdf:li)*>\n<?pi in subset?>\n]>\n";
        add("doctype-entities", doctype + packet(description(alt("dc:title", li("x-default", "a&e;b"))
            + "<xmp:CreatorTool>&e;</xmp:CreatorTool><xmp:Label>x&z;</xmp:Label>")), true);
        add("doctype-entity-only", doctype + packet(description(alt("dc:title", "\n  " + li("x-default", "&e;") + "\n  ")
            + "<xmp:Label>&e;tail</xmp:Label>")), true);
        add("doctype-plain", "<!DOCTYPE x:xmpmeta>" + packet(description(alt("dc:title", li("x-default", "Plain doctype")))));
        add("doctype-system", "<!DOCTYPE x:xmpmeta SYSTEM \"none.dtd\">"
            + packet(description(alt("dc:title", li("x-default", "System doctype")))));
        add("entity-markup", "<!DOCTYPE x:xmpmeta [<!ENTITY m \"<b>m</b>\">]>"
            + packet(description(alt("dc:title", li("x-default", "&m;")))));
        add("entity-undeclared-external", "<!DOCTYPE x:xmpmeta SYSTEM \"none.dtd\">"
            + packet(description(alt("dc:title", li("x-default", "a&u;b")))));
        add("line-ends", packet(description(alt("dc:title", li("x-default", "one\r\ntwo\rthree")))));
        CASES.add(new Case("windows-1252", ("<?xml version=\"1.0\" encoding=\"windows-1252\"?>" + packet(description(
            alt("dc:title", li("x-default", "Euro € é")))).replace("﻿", ""))
            .getBytes(java.nio.charset.Charset.forName("windows-1252")), "raw", false));
        CASES.add(new Case("utf16le-bom", ("﻿" + packet(description(alt("dc:title", li("x-default", "Little é")))))
            .getBytes(StandardCharsets.UTF_16LE), "raw", false));
        CASES.add(new Case("utf16be-declared", ("<?xml version=\"1.0\" encoding=\"UTF-16\"?>" + packet(description(
            alt("dc:title", li("x-default", "Big é"))))).getBytes(StandardCharsets.UTF_16BE), "raw", false));
        CASES.add(new Case("utf8-bom", ("﻿" + packet(description(alt("dc:title", li("x-default", "Bom é")))))
            .getBytes(StandardCharsets.UTF_8), "raw", false));
        CASES.add(new Case("ascii-declared", ("<?xml version='1.0' encoding='us-ascii'?>" + packet(description(
            alt("dc:title", li("x-default", "Ascii &#xe9;")))).replace("﻿", "&#xFEFF;"))
            .getBytes(StandardCharsets.US_ASCII), "raw", false));
        CASES.add(new Case("latin9-declared", ("<?xml version=\"1.0\" encoding=\"ISO-8859-15\"?>" + packet(description(
            alt("dc:title", li("x-default", "Latin9 €")))).replace("﻿", ""))
            .getBytes(java.nio.charset.Charset.forName("ISO-8859-15")), "raw", false));
        add("fallback-dates", packet(description("<xmp:CreateDate>01/02/2020</xmp:CreateDate>"
            + "<xmp:ModifyDate>Monday, January 05, 2020</xmp:ModifyDate>"
            + "<xmp:MetadataDate>Thursday, July 4, 1996</xmp:MetadataDate>"
            + "<xmpMM:History><rdf:Seq><rdf:li><stEvt:instanceID>i</stEvt:instanceID><stEvt:action>a</stEvt:action>"
            + "<stEvt:when>D:20200102030405+01'00'</stEvt:when><stEvt:softwareAgent>s</stEvt:softwareAgent></rdf:li>"
            + "<rdf:li><stEvt:instanceID>j</stEvt:instanceID><stEvt:when>12/31/1999</stEvt:when></rdf:li>"
            + "</rdf:Seq></xmpMM:History>")));
        add("offset-dates", packet(description("<xmp:CreateDate>2020-01-02T03:04:05+05:30</xmp:CreateDate>"
            + "<xmp:ModifyDate>1999-12-31T23:59:59-12:00</xmp:ModifyDate>")));
    }

    public static void main(String[] args) throws Exception {
        cases();
        File out = new File(args[0]);
        out.mkdirs();
        try (PrintWriter names = new PrintWriter(new File(out, "cases.txt"), "UTF-8")) {
            for (int i = 0; i < CASES.size(); i++) {
                Case c = CASES.get(i);
                write(c, new File(out, String.format("%04d.pdf", i)), i);
                names.println(String.format("%04d %s", i, c.name));
            }
        }
    }

    static void write(Case c, File file, int index) throws Exception {
        try (PDDocument document = new PDDocument()) {
            COSArray identifier = new COSArray();
            identifier.add(new COSString("froe-xmp-" + index));
            identifier.add(new COSString("froe-xmp-" + index));
            document.getDocument().getTrailer().setItem(COSName.ID, identifier);
            PDPage page = new PDPage();
            document.addPage(page);
            try (PDPageContentStream content = new PDPageContentStream(document, page)) {
                content.beginText();
                content.setFont(PDType1Font.HELVETICA, 12);
                content.newLineAtOffset(72, 700);
                content.showText("XMP case " + index + " " + c.name);
                content.endText();
            }
            if (c.information) {
                PDDocumentInformation information = document.getDocumentInformation();
                information.setTitle("Info Title");
                information.setAuthor("Info Author");
                information.setCreator("Info Creator");
                information.setProducer("Info Producer");
                information.setKeywords("info, keywords");
            }
            COSDictionary catalog = document.getDocumentCatalog().getCOSObject();
            if (c.mode.equals("raw")) {
                PDMetadata metadata = new PDMetadata(document, new ByteArrayInputStream(c.bytes));
                catalog.setItem(COSName.METADATA, metadata);
            } else if (c.mode.equals("flate")) {
                COSStream stream = document.getDocument().createCOSStream();
                try (OutputStream output = stream.createOutputStream(COSName.FLATE_DECODE)) {
                    output.write(c.bytes);
                }
                stream.setItem(COSName.TYPE, COSName.METADATA);
                catalog.setItem(COSName.METADATA, stream);
            } else if (c.mode.equals("raw-flate")) {
                COSStream stream = document.getDocument().createCOSStream();
                try (OutputStream output = stream.createRawOutputStream()) {
                    output.write(c.bytes);
                }
                stream.setItem(COSName.FILTER, COSName.FLATE_DECODE);
                catalog.setItem(COSName.METADATA, stream);
            } else {
                catalog.setItem(COSName.METADATA, new COSDictionary());
            }
            try (FileOutputStream output = new FileOutputStream(file)) {
                document.save(output);
            }
        }
    }
}
