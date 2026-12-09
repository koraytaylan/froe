import java.io.File;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Calendar;
import java.util.Random;
import java.util.TimeZone;

import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDDocumentInformation;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageContentStream;
import org.apache.pdfbox.pdmodel.PDResources;
import org.apache.pdfbox.pdmodel.common.PDRectangle;
import org.apache.pdfbox.pdmodel.encryption.AccessPermission;
import org.apache.pdfbox.pdmodel.encryption.StandardProtectionPolicy;
import org.apache.pdfbox.pdmodel.font.PDFont;
import org.apache.pdfbox.pdmodel.font.PDType0Font;
import org.apache.pdfbox.pdmodel.font.PDTrueTypeFont;
import org.apache.pdfbox.pdmodel.font.PDType1Font;
import org.apache.pdfbox.pdmodel.font.encoding.WinAnsiEncoding;
import org.apache.pdfbox.pdmodel.interactive.action.PDActionURI;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotationLink;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotationText;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.outline.PDDocumentOutline;
import org.apache.pdfbox.pdmodel.interactive.documentnavigation.outline.PDOutlineItem;
import org.apache.pdfbox.pdmodel.interactive.form.PDAcroForm;
import org.apache.pdfbox.pdmodel.interactive.form.PDTextField;
import org.apache.pdfbox.util.Matrix;

/**
 * Writes the PDF corpus with the image's own PDFBox 2.0.35: documents of
 * random text laid out with the standard 14 fonts and with DejaVu (the
 * image's system font) embedded as a simple TrueType and as a Type 0
 * font, with random layouts (positions, sizes, spacing, scaling, rise,
 * rotation, kerning arrays, overlaps, out-of-order runs, several pages),
 * document information, annotations, outlines, form fields, encryption
 * with an empty user password, and byte mutations of such documents.
 * Every second document comes from {@link GenPdfExtended} instead (Type 3 fonts,
 * rotation, columns, CJK, encryption variants, scripts, metadata, forms),
 * and a few special documents follow the numbered ones.
 * Deterministic: java.util.Random with a fixed seed, fixed dates, a seeded
 * /ID and seeded encryption randomness.
 *
 * Usage: java GenPdf <out-dir> <count> <font-dir>
 */
public class GenPdf {
    static final Random RANDOM = new Random(20261210L);
    static final String[] WORDS = {"alpha", "Beta", "gamma", "delta", "über", "naïve", "façade", "€uro", "fi",
        "ﬁne", "Œuvre", "“quoted”", "x", "PDF", "text,", "end.", "(paren)", "back\\slash", "—dash", "1999",
        "A.B.", "über-long-word", "Æsir", "ÿ", "a", "I"};
    static final PDType1Font[] STANDARD = {PDType1Font.TIMES_ROMAN, PDType1Font.TIMES_BOLD,
        PDType1Font.TIMES_ITALIC, PDType1Font.TIMES_BOLD_ITALIC, PDType1Font.HELVETICA,
        PDType1Font.HELVETICA_BOLD, PDType1Font.HELVETICA_OBLIQUE, PDType1Font.HELVETICA_BOLD_OBLIQUE,
        PDType1Font.COURIER, PDType1Font.COURIER_BOLD, PDType1Font.COURIER_OBLIQUE,
        PDType1Font.COURIER_BOLD_OBLIQUE};
    static String fontDirectory;

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        int count = Integer.parseInt(args[1]);
        fontDirectory = args[2];
        for (int index = 0; index < count; index++) {
            int kind = index % 20;
            byte[] bytes;
            if (kind < 10) {
                bytes = document(kind);
            } else if (kind < 19) {
                bytes = GenPdfExtended.document(kind);
            } else {
                bytes = GenPdfExtended.document(10 + RANDOM.nextInt(9));
            }
            if (kind == 9 || kind == 19) {
                bytes = mutate(bytes);
            }
            Files.write(out.resolve(String.format("%04d.pdf", index)), bytes);
        }
        byte[][] specials = GenPdfExtended.specials();
        for (int i = 0; i < specials.length; i++) {
            Files.write(out.resolve(String.format("%04d.pdf", count + i)), specials[i]);
        }
    }

    /** Gives the document a /ID from the seeded random, so no clock enters the file. */
    static byte[] save(PDDocument document) throws Exception {
        byte[] id = new byte[16];
        RANDOM.nextBytes(id);
        org.apache.pdfbox.cos.COSArray ids = new org.apache.pdfbox.cos.COSArray();
        ids.add(new org.apache.pdfbox.cos.COSString(id));
        ids.add(new org.apache.pdfbox.cos.COSString(id));
        document.getDocument().getTrailer().setItem(COSName.ID, ids);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        document.save(bytes);
        return bytes.toByteArray();
    }

    static byte[] document(int kind) throws Exception {
        try (PDDocument document = new PDDocument()) {
            document.getDocument().setVersion(1.4f);
            PDFont[] fonts = fonts(document, kind);
            int pages = 1 + RANDOM.nextInt(kind == 2 ? 4 : 2);
            for (int p = 0; p < pages; p++) {
                PDPage page = new PDPage(RANDOM.nextInt(8) == 0 ? PDRectangle.A4 : PDRectangle.LETTER);
                if (RANDOM.nextInt(12) == 0) {
                    page.setRotation(90);
                }
                document.addPage(page);
                if (RANDOM.nextInt(15) > 0) {
                    try (PDPageContentStream stream = new PDPageContentStream(document, page)) {
                        content(stream, fonts, kind);
                    }
                }
                if (kind == 5 || RANDOM.nextInt(8) == 0) {
                    annotations(page);
                }
            }
            if (kind == 4 || RANDOM.nextInt(4) == 0) {
                information(document);
            }
            if (kind == 6 || RANDOM.nextInt(10) == 0) {
                outline(document);
            }
            if (kind == 7) {
                form(document);
            }
            if (kind == 8) {
                encrypt(document);
            }
            return save(document);
        }
    }

    static PDFont[] fonts(PDDocument document, int kind) throws Exception {
        if (kind == 3) {
            return new PDFont[] {PDType0Font.load(document, new File(fontDirectory, "DejaVuSans.ttf")),
                PDType0Font.load(document, new java.io.FileInputStream(new File(fontDirectory, "DejaVuSerif.ttf")), true)};
        }
        if (kind == 1 && RANDOM.nextInt(16) == 0) {
            return new PDFont[] {PDTrueTypeFont.load(document, new File(fontDirectory, "DejaVuSans.ttf"),
                WinAnsiEncoding.INSTANCE)};
        }
        return new PDFont[] {pick(STANDARD), pick(STANDARD), RANDOM.nextInt(6) == 0 ? PDType1Font.SYMBOL
            : pick(STANDARD)};
    }

    static void content(PDPageContentStream stream, PDFont[] fonts, int kind) throws Exception {
        int runs = 1 + RANDOM.nextInt(kind == 0 ? 6 : 14);
        float y = 720;
        for (int run = 0; run < runs; run++) {
            PDFont font = pick(fonts);
            float size = pick(new Float[] {12f, 12f, 10f, 9f, 14f, 24f, 6f, 11.5f});
            stream.beginText();
            stream.setFont(font, size);
            if (RANDOM.nextInt(6) == 0) {
                stream.setCharacterSpacing(pick(new Float[] {0.5f, 2f, -0.3f, 6f}));
            }
            if (RANDOM.nextInt(6) == 0) {
                stream.setWordSpacing(pick(new Float[] {1f, 4f, -1f, 12f}));
            }
            if (RANDOM.nextInt(8) == 0) {
                stream.setHorizontalScaling(pick(new Float[] {50f, 80f, 120f, 200f}));
            }
            if (RANDOM.nextInt(10) == 0) {
                stream.setTextRise(pick(new Float[] {3f, -2f, 6f}));
            }
            float x = RANDOM.nextInt(4) == 0 ? 50 + RANDOM.nextInt(400) : 72;
            if (RANDOM.nextInt(3) == 0) {
                y = 50 + RANDOM.nextInt(700);
            } else {
                y -= size * pick(new Float[] {1.2f, 1.2f, 1f, 2f, 0.5f, 0f, 3f});
            }
            if (RANDOM.nextInt(12) == 0) {
                stream.setTextMatrix(Matrix.getRotateInstance(Math.toRadians(pick(new Integer[] {90, 45, 180, 270})), x, y));
            } else if (RANDOM.nextInt(10) == 0) {
                stream.setTextMatrix(new Matrix(1.5f, 0, 0, 0.8f, x, y));
            } else {
                stream.newLineAtOffset(x, y);
            }
            stream.setLeading(size * 1.2f);
            int lines = 1 + RANDOM.nextInt(4);
            for (int line = 0; line < lines; line++) {
                if (RANDOM.nextInt(5) == 0) {
                    stream.showTextWithPositioning(kerned(font));
                } else {
                    stream.showText(text(font, 1 + RANDOM.nextInt(8)));
                }
                if (line + 1 < lines) {
                    if (RANDOM.nextBoolean()) {
                        stream.newLine();
                    } else {
                        stream.newLineAtOffset(pick(new Float[] {0f, 0f, 20f, -10f, 200f}), -size * pick(new Float[] {1.2f, 1f, 2.5f, 0.2f}));
                    }
                }
            }
            stream.endText();
        }
    }

    static Object[] kerned(PDFont font) throws Exception {
        int parts = 1 + RANDOM.nextInt(5);
        Object[] array = new Object[parts * 2];
        for (int i = 0; i < parts; i++) {
            array[2 * i] = text(font, 1 + RANDOM.nextInt(2));
            array[2 * i + 1] = pick(new Float[] {-50f, -200f, -300f, -600f, 100f, 0f, -1000f, -2000f});
        }
        return array;
    }

    static String text(PDFont font, int words) throws Exception {
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < words; i++) {
            String word = pick(WORDS);
            StringBuilder usable = new StringBuilder();
            for (int c = 0; c < word.length(); c++) {
                String ch = word.substring(c, c + 1);
                try {
                    font.encode(ch);
                    usable.append(ch);
                } catch (Exception e) {
                    // not in the font's encoding
                }
            }
            text.append(usable).append(pick(new String[] {" ", " ", " ", "  ", "", "\t"}));
        }
        String result = text.toString();
        try {
            font.encode(result);
            return result;
        } catch (Exception e) {
            return result.replace("\t", " ");
        }
    }

    static void annotations(PDPage page) throws Exception {
        PDAnnotationText note = new PDAnnotationText();
        note.setRectangle(new PDRectangle(100, 100, 20, 20));
        if (RANDOM.nextBoolean()) {
            note.setContents("Note " + pick(WORDS));
        }
        if (RANDOM.nextBoolean()) {
            note.setSubject("Subject " + RANDOM.nextInt(9));
        }
        if (RANDOM.nextBoolean()) {
            note.setTitlePopup("Author " + RANDOM.nextInt(9));
        }
        page.getAnnotations().add(note);
        if (RANDOM.nextBoolean()) {
            PDAnnotationLink link = new PDAnnotationLink();
            link.setRectangle(new PDRectangle(200, 200, 50, 20));
            PDActionURI uri = new PDActionURI();
            uri.setURI(pick(new String[] {"http://example.com/" + RANDOM.nextInt(9), " ", "mailto:a@b.c"}));
            link.setAction(uri);
            page.getAnnotations().add(link);
        }
    }

    static void information(PDDocument document) {
        PDDocumentInformation information = document.getDocumentInformation();
        Calendar date = Calendar.getInstance(TimeZone.getTimeZone("UTC"));
        date.setTimeInMillis(1_000_000_000_000L + RANDOM.nextInt(1_000_000) * 1000L);
        if (RANDOM.nextBoolean()) information.setTitle(pick(new String[] {"Title " + pick(WORDS), "", "Ünïcødé ΣΑΣ"}));
        if (RANDOM.nextBoolean()) information.setAuthor("Author " + pick(WORDS));
        if (RANDOM.nextBoolean()) information.setSubject("Subject");
        if (RANDOM.nextBoolean()) information.setKeywords(pick(new String[] {"a, b; c", "one", ""}));
        if (RANDOM.nextBoolean()) information.setCreator("Creator");
        if (RANDOM.nextBoolean()) information.setProducer("Producer");
        if (RANDOM.nextBoolean()) information.setCreationDate(date);
        if (RANDOM.nextBoolean()) information.setModificationDate(date);
        if (RANDOM.nextBoolean()) information.setTrapped(pick(new String[] {"True", "False", "Unknown"}));
        if (RANDOM.nextBoolean()) information.setCustomMetadataValue("Custom" + RANDOM.nextInt(3), "value");
    }

    static void outline(PDDocument document) {
        PDDocumentOutline outline = new PDDocumentOutline();
        document.getDocumentCatalog().setDocumentOutline(outline);
        int items = 1 + RANDOM.nextInt(4);
        for (int i = 0; i < items; i++) {
            PDOutlineItem item = new PDOutlineItem();
            item.setTitle("Chapter " + i + " " + pick(WORDS));
            outline.addLast(item);
            if (RANDOM.nextBoolean()) {
                PDOutlineItem child = new PDOutlineItem();
                child.setTitle("Section " + i);
                item.addLast(child);
            }
        }
    }

    static void form(PDDocument document) throws Exception {
        PDAcroForm form = new PDAcroForm(document);
        document.getDocumentCatalog().setAcroForm(form);
        PDResources resources = new PDResources();
        resources.put(COSName.getPDFName("Helv"), PDType1Font.HELVETICA);
        form.setDefaultResources(resources);
        form.setDefaultAppearance("/Helv 0 Tf 0 g");
        int fields = 1 + RANDOM.nextInt(3);
        for (int i = 0; i < fields; i++) {
            PDTextField field = new PDTextField(form);
            field.setPartialName("field" + i);
            if (RANDOM.nextBoolean()) {
                field.setAlternateFieldName("Alt " + i);
            }
            form.getFields().add(field);
            PDPage page = document.getPage(0);
            field.getWidgets().get(0).setRectangle(new PDRectangle(50, 50 + 30 * i, 200, 20));
            field.getWidgets().get(0).setPage(page);
            page.getAnnotations().add(field.getWidgets().get(0));
            if (RANDOM.nextBoolean()) {
                field.setValue("value " + pick(new String[] {"one", "two", "three"}));
            }
        }
    }

    static void encrypt(PDDocument document) throws Exception {
        AccessPermission permission = new AccessPermission();
        if (RANDOM.nextBoolean()) {
            permission.setCanExtractContent(false);
        }
        StandardProtectionPolicy policy = new StandardProtectionPolicy("owner", "", permission);
        int[] lengths = {40, 128, 128, 256};
        int length = lengths[RANDOM.nextInt(lengths.length)];
        policy.setEncryptionKeyLength(length);
        policy.setPreferAES(length != 40 && RANDOM.nextBoolean());
        GenPdfExtended.protect(document, policy, false, false);
    }

    static byte[] mutate(byte[] bytes) {
        byte[] copy = bytes.clone();
        switch (RANDOM.nextInt(4)) {
            case 0: return java.util.Arrays.copyOf(copy, Math.max(1, copy.length - 1 - RANDOM.nextInt(copy.length)));
            case 1: copy[RANDOM.nextInt(copy.length)] = (byte) RANDOM.nextInt(256); return copy;
            case 2: return java.util.Arrays.copyOf(copy, Math.max(1, copy.length - 30));
            default: return java.util.Arrays.copyOfRange(copy, 0, Math.min(copy.length, 9));
        }
    }

    @SafeVarargs
    static <T> T pick(T... values) {
        return values[RANDOM.nextInt(values.length)];
    }
}
