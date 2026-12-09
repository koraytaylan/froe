package org.apache.pdfbox.pdmodel.font;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;

import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSName;
import org.apache.fontbox.FontBoxFont;
import org.apache.fontbox.ttf.TTFParser;
import org.apache.fontbox.ttf.TTFTable;
import org.apache.fontbox.ttf.TrueTypeFont;

/**
 * The fonts FontMapperImpl can pick in the pinned image, as data for froe's
 * port (crates/froe/src/tika/pdf/font/substitute/).
 *
 * <p>{@code tables <out dir>} asks the image's own FontMapperImpl for its
 * FileSystemFontProvider (which scans the image's font directories exactly as
 * Tika's PDF parsing does) and writes {@code catalog.txt}: one line per
 * FontInfo, in the provider's order, with the fields FontMapperImpl reads,
 * and the program's PostScript name ({@code TrueTypeFont.getName}). For each
 * font, and for the last-resort LiberationSans PDFBox bundles, it writes
 * {@code <PostScript name>.sfnt}: a TrueType file holding only the tables the
 * port reads (head, hhea, maxp, hmtx, cmap, post), byte for byte as in the
 * font.
 *
 * <p>Compile and run in the image (class path {@code $CP} of pdfbox, fontbox,
 * jcl-over-slf4j and the Sling log bundle):
 * <pre>
 * javac -cp "$CP" -d /tmp/classes PdfFontSubstitutes.java
 * java -cp "$CP:/tmp/classes" org.apache.pdfbox.pdmodel.font.PdfFontSubstitutes tables /w/out
 * </pre>
 * It is in PDFBox's package to reach the package-private provider.
 */
public final class PdfFontSubstitutes
{
    /** The tables the port reads, in the order the file lists them. */
    private static final String[] TAGS = { "cmap", "head", "hhea", "hmtx", "maxp", "post" };

    private PdfFontSubstitutes()
    {
    }

    public static void main(String[] args) throws Exception
    {
        if (args[0].equals("mapper"))
        {
            mapper(new File(args[1]));
            return;
        }
        File out = new File(args[1]);
        out.mkdirs();
        FontMapperImpl mapper = (FontMapperImpl) FontMappers.instance();
        List<? extends FontInfo> infos = mapper.getProvider().getFontInfo();
        PrintWriter catalog = new PrintWriter(new File(out, "catalog.txt"), "UTF-8");
        for (FontInfo info : infos)
        {
            FontBoxFont font = info.getFont();
            String programName = font == null ? "null" : font.getName();
            StringBuilder panose = new StringBuilder();
            if (info.getPanose() != null)
            {
                for (byte b : info.getPanose().getBytes())
                {
                    panose.append(String.format("%02x", b & 0xff));
                }
            }
            Field file = info.getClass().getDeclaredField("file");
            file.setAccessible(true);
            catalog.println(info.getPostScriptName() + "|" + info.getFormat() + "|"
                    + info.getCIDSystemInfo() + "|" + info.getWeightClass() + "|"
                    + info.getFamilyClass() + "|" + Integer.toHexString(info.getCodePageRange1())
                    + "|" + Integer.toHexString(info.getCodePageRange2()) + "|"
                    + info.getMacStyle() + "|" + panose + "|" + programName + "|"
                    + ((File) file.get(info)).getPath());
            if (font instanceof TrueTypeFont)
            {
                write((TrueTypeFont) font, new File(out, programName + ".sfnt"));
            }
        }
        InputStream resource = FontMapper.class.getResourceAsStream(
                "/org/apache/pdfbox/resources/ttf/LiberationSans-Regular.ttf");
        TrueTypeFont lastResort = new TTFParser().parse(resource);
        catalog.println("last resort|" + lastResort.getName());
        write(lastResort, new File(out, lastResort.getName() + ".sfnt"));
        catalog.close();
    }

    /** Base font names for the lookups; null is the token {@code <null>}. */
    private static final String[] NAMES = { null, "", "Helvetica", "Helvetica-Bold", "Times-Roman",
        "Courier-BoldOblique", "Symbol", "ZapfDingbats", "zapfdingbats", "Zapf Dingbats",
        "ZapfDingbats,Bold", "Dingbats", "Arial", "Arial,Bold", "ArialMT", "TimesNewRoman,BoldItalic",
        "CourierNew", "LiberationSans", "MS-Gothic", "DejaVuSans", "DejaVuSans-Bold", "dejavusans-bold",
        "DEJAVUSANSBOLD", "DejaVuSansBold", "DejaVu Sans", "ABCDEF+DejaVuSans", "AB+CD+DejaVuSerif",
        "+DejaVuSerif-Bold", "DejaVuSans,Bold", "DejaVuSansMono,BoldOblique",
        "DejaVuSansMono-BoldOblique,Italic", "DejaVuSerif,Italic", "DejaVuSans-Regular",
        "DejaVuSansMono-Bold-Regular", "Dejavusansmono", "DejaVuSans-ExtraLight", "Wingdings,Bold",
        "Symbol,Italic", "Times", "Times-Roman,Bold", "-", ",", "+", "DejaVuSans+", "-DejaVuSans",
        "Dejavu-Sans", "D-e-j-a-V-u-S-a-n-s-B-o-l-d", "DejaVuSerif,", "DejaVuSerif-Bold,Bold,Italic",
        "DéjaVuSans", "DejaVuSansMono-Oblique", "DejaVuSansMonoOblique", "LiberationSans-Regular",
        "MalgunGothic-Semilight" };

    /** Descriptors: FontName (null for none) and Flags; a null pair is no descriptor. */
    private static final Object[][] DESCRIPTORS = { null, { null, 0 }, { "Foo", 0 },
        { "Foo-Bold", 0 }, { "ArialBlack", 0 }, { "HeavyFont", 0 }, { null, 1 }, { "x-Bold", 1 },
        { null, 64 }, { "x-bold", 65 }, { null, 2 }, { "Bold", 66 }, { null, 66 }, { "Heavy", 66 },
        { null, 34 }, { null, 4 }, { "BLACK", 3 } };

    /** CIDSystemInfo: Registry and Ordering (null for none); a null pair is none. */
    private static final String[][] SYSTEM_INFOS = { null, { "Adobe", "Japan1" },
        { "Adobe", "GB1" }, { "Adobe", "CNS1" }, { "Adobe", "Korea1" }, { "Adobe", "Identity" },
        { null, "Korea1" }, { "Adobe", null }, { null, null } };

    /**
     * {@code mapper <out file>}: which font FontMappers.instance() picks for each name,
     * descriptor and CIDSystemInfo: {@code ttf|box|cid <name> <font name> <flags> [<registry>
     * <ordering>] -> <TrueTypeFont.getName()>}, fields separated by tabs, absent ones
     * {@code <null>} (no descriptor: font name and flags {@code <none>}).
     */
    private static void mapper(File file) throws IOException
    {
        FontMapper mapper = FontMappers.instance();
        PrintWriter out = new PrintWriter(file, "UTF-8");
        for (String name : NAMES)
        {
            for (Object[] descriptor : DESCRIPTORS)
            {
                PDFontDescriptor fd = descriptor(descriptor);
                String inputs = token(name) + "\t" + (descriptor == null ? "<none>\t<none>"
                        : token((String) descriptor[0]) + "\t" + descriptor[1]);
                out.println("ttf\t" + inputs + "\t" + mapper.getTrueTypeFont(name, fd).getFont().getName());
                out.println("box\t" + inputs + "\t" + mapper.getFontBoxFont(name, fd).getFont().getName());
                for (String[] info : SYSTEM_INFOS)
                {
                    if (descriptor != null && descriptor != DESCRIPTORS[11])
                    {
                        continue;
                    }
                    PDCIDSystemInfo system = null;
                    if (info != null)
                    {
                        COSDictionary dictionary = new COSDictionary();
                        if (info[0] != null)
                        {
                            dictionary.setName(COSName.REGISTRY, info[0]);
                        }
                        if (info[1] != null)
                        {
                            dictionary.setName(COSName.ORDERING, info[1]);
                        }
                        system = new PDCIDSystemInfo(dictionary);
                    }
                    CIDFontMapping mapping = mapper.getCIDFont(name, fd, system);
                    FontBoxFont font = mapping.getFont() != null ? mapping.getFont() : mapping.getTrueTypeFont();
                    out.println("cid\t" + inputs + "\t" + (info == null ? "<none>\t<none>"
                            : token(info[0]) + "\t" + token(info[1])) + "\t" + font.getName());
                }
            }
        }
        out.close();
    }

    private static String token(String value)
    {
        return value == null ? "<null>" : value;
    }

    private static PDFontDescriptor descriptor(Object[] values)
    {
        if (values == null)
        {
            return null;
        }
        COSDictionary dictionary = new COSDictionary();
        if (values[0] != null)
        {
            dictionary.setName(COSName.FONT_NAME, (String) values[0]);
        }
        dictionary.setInt(COSName.FLAGS, (Integer) values[1]);
        return new PDFontDescriptor(dictionary);
    }

    /** Writes the font's tables in TAGS as a TrueType file. */
    private static void write(TrueTypeFont font, File file) throws IOException
    {
        List<byte[]> tables = new ArrayList<byte[]>();
        for (String tag : TAGS)
        {
            TTFTable table = font.getTableMap().get(tag);
            tables.add(font.getTableBytes(table));
        }
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream data = new DataOutputStream(bytes);
        data.writeInt(0x00010000);
        data.writeShort(TAGS.length);
        data.writeShort(0);
        data.writeShort(0);
        data.writeShort(0);
        long offset = 12 + 16L * TAGS.length;
        for (int i = 0; i < TAGS.length; i++)
        {
            data.write(TAGS[i].getBytes(StandardCharsets.US_ASCII));
            data.writeInt(0);
            data.writeInt((int) offset);
            data.writeInt(tables.get(i).length);
            offset += (tables.get(i).length + 3) & ~3;
        }
        for (byte[] table : tables)
        {
            data.write(table);
            for (int pad = table.length; (pad & 3) != 0; pad++)
            {
                data.write(0);
            }
        }
        data.close();
        Files.write(file.toPath(), bytes.toByteArray());
    }
}
