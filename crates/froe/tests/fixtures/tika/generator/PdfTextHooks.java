import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.security.MessageDigest;
import java.util.*;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageTree;
import org.apache.pdfbox.pdmodel.font.PDFont;
import org.apache.pdfbox.text.PDFTextStripper;
import org.apache.pdfbox.util.Matrix;
import org.apache.pdfbox.util.Vector;

/**
 * Logs every PDFTextStripper hook Tika 1.28.5's PDF2XHTML overrides, for each
 * PDF in a directory, as the image's PDFBox 2.0.35 calls them.
 *
 * The stripper is configured as PDFParserConfig.configure(PDF2XHTML) does with
 * the default config, pages are iterated as AbstractPDF2XHTML.processPages
 * does (every page, contents or not), PDF2XHTML.processPage's IOException
 * catch is reproduced, and AbstractPDF2XHTML.showGlyph's counters are logged
 * at endPage.
 *
 * Usage: java -cp <pdfbox class path> PdfTextHooks.java <pdf dir> <out file>
 * Output: one block per PDF, "#FILE <name> <md5>", then one line per hook:
 *   SP / EP <total> <unmapped>     startPage / endPage (with the counters)
 *   PS / PE                        writeParagraphStart / writeParagraphEnd
 *   S <text>                       writeString (\\uXXXX outside printable ASCII)
 *   W / L                          writeWordSeparator / writeLineSeparator
 *   GS / GE                        writePageStart / writePageEnd
 *   AS <ltr> / AE                  startArticle / endArticle
 *   IOE <message>                  IOException caught by PDF2XHTML.processPage
 *   RTE <class>: <message>         a throwable that ends the document
 *   LOAD <class>: <message>        PDDocument.load failed
 *   END                            the document finished
 */
public class PdfTextHooks extends PDFTextStripper {
    private final StringBuilder log;
    private int total;
    private int unmapped;

    PdfTextHooks(StringBuilder log) throws IOException {
        this.log = log;
        // PDFParserConfig.configure with the defaults
        setSortByPosition(false);
        setWordSeparator(" ");
        setAverageCharTolerance(0.3f);
        setSpacingTolerance(0.5f);
        setDropThreshold(2.5f);
        setSuppressDuplicateOverlappingText(false);
    }

    static String escape(String s) {
        if (s == null) {
            return "<null>";
        }
        StringBuilder sb = new StringBuilder();
        for (char ch : s.toCharArray()) {
            if (ch < 0x20 || ch > 0x7e || ch == '\\') {
                sb.append(String.format("\\u%04x", (int) ch));
            } else {
                sb.append(ch);
            }
        }
        return sb.toString();
    }

    private void line(String s) {
        log.append(s).append('\n');
    }

    @Override
    protected void processPages(PDPageTree pages) throws IOException {
        for (PDPage page : pages) {
            processPage(page);
        }
    }

    @Override
    public void processPage(PDPage page) throws IOException {
        try {
            super.processPage(page);
        } catch (IOException e) {
            line("IOE " + escape(e.getMessage()));
            endPage(page);
        }
    }

    @Override
    protected void startPage(PDPage page) throws IOException {
        line("SP");
        writeParagraphStart();
    }

    @Override
    protected void endPage(PDPage page) throws IOException {
        writeParagraphEnd();
        line("EP " + total + " " + unmapped);
        total = 0;
        unmapped = 0;
    }

    @Override
    protected void writeParagraphStart() throws IOException {
        super.writeParagraphStart();
        line("PS");
    }

    @Override
    protected void writeParagraphEnd() throws IOException {
        super.writeParagraphEnd();
        line("PE");
    }

    @Override
    protected void writeString(String text) throws IOException {
        line("S " + escape(text));
    }

    @Override
    protected void writeWordSeparator() throws IOException {
        line("W");
    }

    @Override
    protected void writeLineSeparator() throws IOException {
        line("L");
    }

    @Override
    protected void writePageStart() throws IOException {
        line("GS");
    }

    @Override
    protected void writePageEnd() throws IOException {
        line("GE");
    }

    @Override
    protected void startArticle(boolean isLTR) throws IOException {
        line("AS " + isLTR);
    }

    @Override
    protected void endArticle() throws IOException {
        line("AE");
    }

    @Override
    protected void showGlyph(Matrix textRenderingMatrix, PDFont font, int code, String unicode,
            Vector displacement) throws IOException {
        super.showGlyph(textRenderingMatrix, font, code, unicode, displacement);
        if (unicode == null || unicode.isEmpty()) {
            unmapped++;
        }
        total++;
    }

    static String md5(byte[] bytes) throws Exception {
        StringBuilder sb = new StringBuilder();
        for (byte b : MessageDigest.getInstance("MD5").digest(bytes)) {
            sb.append(String.format("%02x", b & 0xff));
        }
        return sb.toString();
    }

    public static void main(String[] args) throws Exception {
        File[] files = new File(args[0]).listFiles((d, n) -> n.endsWith(".pdf"));
        Arrays.sort(files);
        StringBuilder out = new StringBuilder();
        for (File file : files) {
            byte[] bytes = Files.readAllBytes(file.toPath());
            StringBuilder log = new StringBuilder();
            log.append("#FILE ").append(file.getName()).append(' ').append(md5(bytes)).append('\n');
            PDDocument document;
            try {
                document = PDDocument.load(bytes, "");
            } catch (Throwable t) {
                log.append("LOAD ").append(t.getClass().getName()).append(": ")
                        .append(escape(t.getMessage())).append('\n');
                out.append(log);
                continue;
            }
            try {
                PdfTextHooks hooks = new PdfTextHooks(log);
                hooks.writeText(document, new StringWriter());
                log.append("END\n");
            } catch (Throwable t) {
                log.append("RTE ").append(t.getClass().getName()).append(": ")
                        .append(escape(t.getMessage())).append('\n');
            } finally {
                document.close();
            }
            out.append(log);
        }
        Files.write(Paths.get(args[1]), out.toString().getBytes(StandardCharsets.UTF_8));
    }
}
