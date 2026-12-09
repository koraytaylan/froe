import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Random;

import javax.crypto.Cipher;
import javax.crypto.spec.IvParameterSpec;
import javax.crypto.spec.SecretKeySpec;

import org.apache.pdfbox.cos.COSArray;
import org.apache.pdfbox.cos.COSBase;
import org.apache.pdfbox.cos.COSBoolean;
import org.apache.pdfbox.cos.COSDictionary;
import org.apache.pdfbox.cos.COSFloat;
import org.apache.pdfbox.cos.COSInteger;
import org.apache.pdfbox.cos.COSName;
import org.apache.pdfbox.cos.COSNull;
import org.apache.pdfbox.cos.COSObject;
import org.apache.pdfbox.cos.COSObjectKey;
import org.apache.pdfbox.cos.COSStream;
import org.apache.pdfbox.cos.COSString;
import org.apache.pdfbox.io.IOUtils;
import org.apache.pdfbox.pdmodel.PDDocument;
import org.apache.pdfbox.pdmodel.PDDocumentInformation;
import org.apache.pdfbox.pdmodel.PDPage;
import org.apache.pdfbox.pdmodel.PDPageContentStream;
import org.apache.pdfbox.pdmodel.common.PDMetadata;
import org.apache.pdfbox.pdmodel.common.PDRectangle;
import org.apache.pdfbox.pdmodel.encryption.AccessPermission;
import org.apache.pdfbox.pdmodel.encryption.PDEncryption;
import org.apache.pdfbox.pdmodel.encryption.SecurityHandler;
import org.apache.pdfbox.pdmodel.encryption.StandardDecryptionMaterial;
import org.apache.pdfbox.pdmodel.encryption.StandardProtectionPolicy;
import org.apache.pdfbox.pdmodel.encryption.StandardSecurityHandler;
import org.apache.pdfbox.pdmodel.font.PDType1Font;
import org.apache.pdfbox.pdmodel.interactive.annotation.PDAnnotationText;

/**
 * Writes the PDF decryption vectors under tests/fixtures/tika/pdf-crypt:
 * PDFBox-encrypted documents with their objects before and after
 * decryption, and handlers.txt (crafted and fuzzed /Encrypt dictionaries,
 * what prepareForDecryption with the password "" makes of them, and
 * strings, objects and streams decrypted by the resulting handler).
 *
 * usage: java GenPdfCrypt <out dir> <fuzz cases>
 */
public class GenPdfCrypt {
    static final Random RANDOM = new Random(20261209);
    static final List<COSDictionary> BASES = new ArrayList<>();
    static final List<COSArray> BASE_IDS = new ArrayList<>();
    static final List<String> BASE_NAMES = new ArrayList<>();

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        documents(out);
        crafted();
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < BASES.size(); i++) {
            handlerCase(sb, "base-" + BASE_NAMES.get(i), BASES.get(i), BASE_IDS.get(i), 12);
        }
        int fuzz = Integer.parseInt(args[1]);
        for (int i = 0; i < fuzz; i++) {
            int base = RANDOM.nextInt(BASES.size());
            COSDictionary dict = (COSDictionary) copy(BASES.get(base));
            COSArray ids = (COSArray) copy(BASE_IDS.get(base));
            int mutations = 1 + RANDOM.nextInt(3);
            StringBuilder what = new StringBuilder(BASE_NAMES.get(base));
            for (int m = 0; m < mutations; m++) {
                what.append('/').append(mutate(dict));
            }
            if (RANDOM.nextInt(12) == 0) {
                ids = mutateIds(ids, what);
            }
            handlerCase(sb, "fuzz-" + i + "-" + what, dict, ids, 1);
        }
        Files.write(out.resolve("handlers.txt"), sb.toString().getBytes(StandardCharsets.UTF_8));
    }

    // ---------------------------------------------------------------- documents

    static AccessPermission permissions(boolean revision3) {
        AccessPermission permission = new AccessPermission();
        permission.setCanModify(false);
        if (!revision3) {
            permission.setCanFillInForm(false);
            permission.setCanExtractForAccessibility(false);
            permission.setCanAssembleDocument(false);
            permission.setCanPrintFaithful(false);
        }
        return permission;
    }

    static void documents(Path out) throws Exception {
        document(out, "rc4-40-r2", "owner", "", 40, false, permissions(false));
        document(out, "rc4-40-r3", "owner", "", 40, false, permissions(true));
        document(out, "rc4-128", "owner", "", 128, false, permissions(true));
        document(out, "aes-128", "owner", "", 128, true, permissions(true));
        document(out, "aes-256", "owner", "", 256, true, permissions(true));
        document(out, "both-empty-rc4", "", "", 128, false, permissions(true));
        document(out, "both-empty-aes-256", "", "", 256, true, permissions(true));
        document(out, "user-password", "owner", "secret", 128, true, permissions(true));
        document(out, "user-password-aes-256", "owner", "secret", 256, true, permissions(true));
    }

    static void document(Path out, String name, String owner, String user, int keyLength,
            boolean aes, AccessPermission permission) throws Exception {
        PDDocument doc = new PDDocument();
        byte[] idBytes = new byte[16];
        RANDOM.nextBytes(idBytes);
        COSArray id = new COSArray();
        id.add(new COSString(idBytes));
        id.add(new COSString(idBytes));
        doc.getDocument().setDocumentID(id);
        PDPage page = new PDPage();
        doc.addPage(page);
        PDPageContentStream content = new PDPageContentStream(doc, page);
        content.beginText();
        content.setFont(PDType1Font.HELVETICA, 12);
        content.newLineAtOffset(72, 700);
        content.showText("Encrypted with " + name);
        content.endText();
        content.close();
        PDDocumentInformation info = doc.getDocumentInformation();
        info.setTitle("Title of " + name + " é中");
        info.setAuthor("froe");
        info.setKeywords("");
        PDMetadata metadata = new PDMetadata(doc);
        metadata.importXMPMetadata(("<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?>"
                + "<x:xmpmeta xmlns:x='adobe:ns:meta/'/><?xpacket end='w'?>")
                .getBytes(StandardCharsets.UTF_8));
        doc.getDocumentCatalog().setMetadata(metadata);
        PDAnnotationText note = new PDAnnotationText();
        note.setContents("A note in " + name);
        note.setRectangle(new PDRectangle(10, 10, 20, 20));
        page.getAnnotations().add(note);
        StandardProtectionPolicy policy = new StandardProtectionPolicy(owner, user, permission);
        policy.setEncryptionKeyLength(keyLength);
        policy.setPreferAES(aes);
        doc.protect(policy);
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        doc.save(buffer);
        doc.close();
        byte[] bytes = buffer.toByteArray();
        Files.write(out.resolve(name + ".pdf"), bytes);
        dump(out, name, bytes);
    }

    static byte[] hideEncrypt(byte[] bytes) {
        byte[] copy = bytes.clone();
        byte[] needle = "/Encrypt".getBytes(StandardCharsets.ISO_8859_1);
        for (int i = 0; i + needle.length <= copy.length; i++) {
            boolean match = true;
            for (int j = 0; j < needle.length && match; j++) {
                match = copy[i + j] == needle[j];
            }
            if (match && (i + needle.length == copy.length || !Character.isLetterOrDigit(copy[i + needle.length]))) {
                copy[i + needle.length - 1] = '_';
            }
        }
        return copy;
    }

    static void dump(Path out, String name, byte[] bytes) throws Exception {
        StringBuilder sb = new StringBuilder();
        PDDocument raw = PDDocument.load(hideEncrypt(bytes));
        COSDictionary trailer = raw.getDocument().getTrailer();
        COSObject encryptReference = (COSObject) trailer.getItem(COSName.getPDFName("Encryp_"));
        COSDictionary encrypt = (COSDictionary) encryptReference.getObject();
        COSArray ids = (COSArray) trailer.getDictionaryObject(COSName.ID);
        sb.append("ENCRYPT ").append(ser(encrypt)).append('\n');
        sb.append("ID ").append(ser(ids)).append('\n');
        BASES.add(encrypt);
        BASE_IDS.add(ids);
        BASE_NAMES.add(name);
        PDDocument decrypted;
        try {
            decrypted = PDDocument.load(bytes);
        } catch (IOException e) {
            sb.append("RESULT ERR ").append(e.getClass().getName()).append(' ').append(e.getMessage()).append('\n');
            Files.write(out.resolve(name + ".vectors"), sb.toString().getBytes(StandardCharsets.UTF_8));
            raw.close();
            return;
        }
        SecurityHandler handler = decrypted.getEncryption().getSecurityHandler();
        sb.append("RESULT OK ").append(describe(handler)).append('\n');
        List<COSObjectKey> keys = new ArrayList<>(raw.getDocument().getXrefTable().keySet());
        keys.sort((a, b) -> Long.compare(a.getNumber(), b.getNumber()));
        for (COSObjectKey key : keys) {
            if (key.getNumber() == encryptReference.getObjectNumber()) {
                continue;
            }
            COSBase before = raw.getDocument().getObjectFromPool(key).getObject();
            COSBase after = decrypted.getDocument().getObjectFromPool(key).getObject();
            if (before == null || after == null) {
                continue;
            }
            sb.append(before instanceof COSStream ? "STM " : "OBJ ").append(key.getNumber()).append(' ')
                    .append(key.getGeneration()).append(' ').append(ser(before)).append(" | OK ")
                    .append(ser(after)).append('\n');
        }
        decrypted.close();
        raw.close();
        Files.write(out.resolve(name + ".vectors"), sb.toString().getBytes(StandardCharsets.UTF_8));
    }

    static String describe(SecurityHandler handler) {
        return hex(handler.getEncryptionKey()) + " " + handler.getCurrentAccessPermission().getPermissionBytes()
                + " " + (handler.isAES() ? 1 : 0) + " " + (handler.isDecryptMetadata() ? 1 : 0);
    }

    // ---------------------------------------------------------------- crafted bases

    static COSDictionary base(String name) {
        return (COSDictionary) copy(BASES.get(BASE_NAMES.indexOf(name)));
    }

    static COSArray baseIds(String name) {
        return (COSArray) copy(BASE_IDS.get(BASE_NAMES.indexOf(name)));
    }

    static void addBase(String name, COSDictionary dict, COSArray ids) {
        BASES.add(dict);
        BASE_IDS.add(ids);
        BASE_NAMES.add(name);
    }

    static byte[] firstId(COSArray ids) {
        return ((COSString) ids.getObject(0)).getBytes();
    }

    static byte[] bytesOf(COSDictionary dict, String key) {
        return ((COSString) dict.getDictionaryObject(COSName.getPDFName(key))).getBytes();
    }

    static void crafted() throws Exception {
        StandardSecurityHandler standard = new StandardSecurityHandler();
        byte[] empty = new byte[0];
        byte[] secret = "secret".getBytes(StandardCharsets.ISO_8859_1);
        // AESV2 with /EncryptMetadata false: U computed with the 0xFFFFFFFF step.
        COSDictionary aes = base("aes-128");
        COSArray aesIds = baseIds("aes-128");
        aes.setBoolean(COSName.ENCRYPT_META_DATA, false);
        aes.setItem(COSName.U, new COSString(standard.computeUserPassword(empty, bytesOf(aes, "O"),
                aes.getInt(COSName.P), firstId(aesIds), 4, 16, false)));
        addBase("aes-128-no-metadata", aes, aesIds);
        // V4 with an RC4 (/V2) crypt filter, with and without metadata encryption.
        for (boolean metadata : new boolean[] {true, false}) {
            COSDictionary rc4 = base("rc4-128");
            COSArray rc4Ids = baseIds("rc4-128");
            rc4.setInt(COSName.V, 4);
            rc4.setInt(COSName.R, 4);
            COSDictionary filter = new COSDictionary();
            filter.setItem(COSName.CFM, COSName.getPDFName("V2"));
            filter.setInt(COSName.LENGTH, 16);
            COSDictionary filters = new COSDictionary();
            filters.setItem(COSName.STD_CF, filter);
            rc4.setItem(COSName.CF, filters);
            rc4.setItem(COSName.STM_F, COSName.STD_CF);
            rc4.setItem(COSName.STR_F, COSName.STD_CF);
            if (!metadata) {
                rc4.setBoolean(COSName.ENCRYPT_META_DATA, false);
                rc4.setItem(COSName.U, new COSString(standard.computeUserPassword(empty, bytesOf(rc4, "O"),
                        rc4.getInt(COSName.P), firstId(rc4Ids), 4, 16, false)));
            }
            addBase(metadata ? "v4-rc4" : "v4-rc4-no-metadata", rc4, rc4Ids);
        }
        // AESV3 without metadata encryption (Perms still says T: a warning only).
        COSDictionary aes256 = base("aes-256");
        aes256.setBoolean(COSName.ENCRYPT_META_DATA, false);
        addBase("aes-256-no-metadata", aes256, baseIds("aes-256"));
        // RC4 with 64-bit and 96-bit keys, and the owner password "" with a user password.
        for (int length : new int[] {8, 12}) {
            COSDictionary rc4 = base("rc4-128");
            COSArray ids = baseIds("rc4-128");
            byte[] o = standard.computeOwnerPassword("owner".getBytes(StandardCharsets.ISO_8859_1), empty, 3, length);
            rc4.setItem(COSName.O, new COSString(o));
            rc4.setItem(COSName.U, new COSString(standard.computeUserPassword(empty, o, rc4.getInt(COSName.P),
                    firstId(ids), 3, length, true)));
            rc4.setInt(COSName.LENGTH, length * 8);
            addBase("rc4-" + (length * 8), rc4, ids);
        }
        COSDictionary ownerEmpty = base("rc4-128");
        COSArray ownerEmptyIds = baseIds("rc4-128");
        byte[] o = standard.computeOwnerPassword(empty, secret, 3, 16);
        ownerEmpty.setItem(COSName.O, new COSString(o));
        ownerEmpty.setItem(COSName.U, new COSString(standard.computeUserPassword(secret, o,
                ownerEmpty.getInt(COSName.P), firstId(ownerEmptyIds), 3, 16, true)));
        addBase("owner-empty-user-secret", ownerEmpty, ownerEmptyIds);
        // Revision 6 with the owner password "" and a user password.
        COSDictionary rev6 = base("aes-256");
        Method method = StandardSecurityHandler.class.getDeclaredMethod("prepareEncryptionDictRev6",
                String.class, String.class, PDEncryption.class, int.class);
        method.setAccessible(true);
        method.invoke(new StandardSecurityHandler(), "", "secret", new PDEncryption(rev6), rev6.getInt(COSName.P));
        addBase("rev6-owner-empty-user-secret", rev6, baseIds("aes-256"));
        addBase("rev5", rev5("owner", ""), baseIds("aes-256"));
        addBase("rev5-user-secret", rev5("owner", "secret"), baseIds("aes-256"));
    }

    static byte[] random(int length) {
        byte[] bytes = new byte[length];
        RANDOM.nextBytes(bytes);
        return bytes;
    }

    static byte[] concat(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) {
            out.write(part, 0, part.length);
        }
        return out.toByteArray();
    }

    static byte[] sha256(byte[]... parts) throws Exception {
        return MessageDigest.getInstance("SHA-256").digest(concat(parts));
    }

    static byte[] aes(String mode, byte[] key, byte[] data) throws Exception {
        Cipher cipher = Cipher.getInstance(mode);
        if (mode.contains("CBC")) {
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(key, "AES"), new IvParameterSpec(new byte[16]));
        } else {
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(key, "AES"));
        }
        return cipher.doFinal(data);
    }

    /** The deprecated revision 5 (Adobe extension level 3), built by hand. */
    static COSDictionary rev5(String owner, String user) throws Exception {
        byte[] key = random(32);
        byte[] userBytes = user.getBytes(StandardCharsets.UTF_8);
        byte[] ownerBytes = owner.getBytes(StandardCharsets.UTF_8);
        byte[] userValidation = random(8);
        byte[] userKeySalt = random(8);
        byte[] u = concat(sha256(userBytes, userValidation), userValidation, userKeySalt);
        byte[] ue = aes("AES/CBC/NoPadding", sha256(userBytes, userKeySalt), key);
        byte[] ownerValidation = random(8);
        byte[] ownerKeySalt = random(8);
        byte[] o = concat(sha256(ownerBytes, ownerValidation, u), ownerValidation, ownerKeySalt);
        byte[] oe = aes("AES/CBC/NoPadding", sha256(ownerBytes, ownerKeySalt, u), key);
        int p = -1028;
        byte[] perms = concat(new byte[] {(byte) p, (byte) (p >>> 8), (byte) (p >>> 16), (byte) (p >>> 24),
            -1, -1, -1, -1, 'T', 'a', 'd', 'b'}, random(4));
        COSDictionary dict = new COSDictionary();
        dict.setItem(COSName.FILTER, COSName.getPDFName("Standard"));
        dict.setInt(COSName.V, 5);
        dict.setInt(COSName.R, 5);
        dict.setInt(COSName.LENGTH, 256);
        dict.setInt(COSName.P, p);
        dict.setItem(COSName.O, new COSString(o));
        dict.setItem(COSName.U, new COSString(u));
        dict.setItem(COSName.OE, new COSString(oe));
        dict.setItem(COSName.UE, new COSString(ue));
        dict.setItem(COSName.PERMS, new COSString(aes("AES/ECB/NoPadding", key, perms)));
        COSDictionary filter = new COSDictionary();
        filter.setItem(COSName.CFM, COSName.AESV3);
        filter.setInt(COSName.LENGTH, 32);
        COSDictionary filters = new COSDictionary();
        filters.setItem(COSName.STD_CF, filter);
        dict.setItem(COSName.CF, filters);
        dict.setItem(COSName.STM_F, COSName.STD_CF);
        dict.setItem(COSName.STR_F, COSName.STD_CF);
        return dict;
    }

    // ---------------------------------------------------------------- fuzzing

    static <T> T pick(T[] values) {
        return values[RANDOM.nextInt(values.length)];
    }

    static COSBase stringLike(COSBase current) {
        switch (RANDOM.nextInt(6)) {
            case 0:
                return COSName.getPDFName("Name");
            case 1:
                return COSInteger.get(RANDOM.nextInt(100));
            case 2:
                return new COSString(random(RANDOM.nextInt(70)));
            case 3:
                return COSNull.NULL;
            default:
                if (!(current instanceof COSString)) {
                    return new COSString(random(RANDOM.nextInt(70)));
                }
                byte[] bytes = ((COSString) current).getBytes();
                int length = RANDOM.nextInt(bytes.length + 20);
                byte[] changed = java.util.Arrays.copyOf(bytes, length);
                if (length > 0 && RANDOM.nextBoolean()) {
                    changed[RANDOM.nextInt(length)] ^= (byte) (1 + RANDOM.nextInt(255));
                }
                return new COSString(changed);
        }
    }

    static COSBase number(Integer[] values) {
        if (RANDOM.nextInt(10) == 0) {
            return new COSFloat(pick(values) + 0.75f);
        }
        if (RANDOM.nextInt(20) == 0) {
            return COSInteger.get(pick(values) + 0x100000000L);
        }
        if (RANDOM.nextInt(20) == 0) {
            return COSName.getPDFName("Number");
        }
        return COSInteger.get(pick(values));
    }

    static COSDictionary standardFilter(COSDictionary dict, boolean create) {
        COSBase filters = dict.getDictionaryObject(COSName.CF);
        if (!(filters instanceof COSDictionary)) {
            if (!create) {
                return null;
            }
            filters = new COSDictionary();
            dict.setItem(COSName.CF, filters);
        }
        COSBase filter = ((COSDictionary) filters).getDictionaryObject(COSName.STD_CF);
        if (!(filter instanceof COSDictionary)) {
            if (!create) {
                return null;
            }
            filter = new COSDictionary();
            ((COSDictionary) filters).setItem(COSName.STD_CF, filter);
        }
        return (COSDictionary) filter;
    }

    static final String[] KEYS = {"Filter", "V", "R", "Length", "P", "O", "U", "OE", "UE", "Perms", "CF",
        "StmF", "StrF", "EncryptMetadata"};
    static final Integer[] REVISIONS = {-1, 0, 1, 2, 3, 4, 5, 6, 7};
    static final Integer[] VERSIONS = {0, 1, 2, 3, 4, 5, 6};
    static final Integer[] LENGTHS = {-8, -1, 0, 5, 7, 40, 41, 64, 120, 127, 128, 129, 136, 168, 192, 256, 300};

    static String mutate(COSDictionary dict) {
        String key = pick(KEYS);
        COSName name = COSName.getPDFName(key);
        if (RANDOM.nextInt(6) == 0) {
            dict.removeItem(name);
            return "remove " + key;
        }
        switch (key) {
            case "Filter":
                dict.setItem(name, pick(new COSBase[] {COSName.getPDFName("Standard"), COSName.getPDFName("Foo"),
                    new COSString("Standard"), COSInteger.ONE, new COSString("Fo o")}));
                break;
            case "V":
                dict.setItem(name, number(VERSIONS));
                break;
            case "R":
                dict.setItem(name, number(REVISIONS));
                break;
            case "Length":
                dict.setItem(name, number(LENGTHS));
                break;
            case "P":
                dict.setItem(name, COSInteger.get(RANDOM.nextInt()));
                break;
            case "CF":
                mutateCryptFilter(dict);
                break;
            case "StmF":
            case "StrF":
                dict.setItem(name, pick(new COSBase[] {COSName.IDENTITY, COSName.STD_CF,
                    COSName.getPDFName("Other"), new COSString("Identity")}));
                break;
            case "EncryptMetadata":
                dict.setItem(name, pick(new COSBase[] {COSBoolean.TRUE, COSBoolean.FALSE, COSInteger.ZERO,
                    new COSString("false")}));
                break;
            default:
                dict.setItem(name, stringLike(dict.getDictionaryObject(name)));
        }
        return "set " + key;
    }

    static void mutateCryptFilter(COSDictionary dict) {
        switch (RANDOM.nextInt(5)) {
            case 0:
                dict.setItem(COSName.CF, COSInteger.ONE);
                break;
            case 1:
                standardFilter(dict, true).setItem(COSName.CFM, pick(new COSBase[] {COSName.AESV2, COSName.AESV3,
                    COSName.getPDFName("V2"), COSName.getPDFName("None"), new COSString("AESV2")}));
                break;
            case 2:
                standardFilter(dict, true).setItem(COSName.LENGTH, number(LENGTHS));
                break;
            case 3:
                COSDictionary filter = standardFilter(dict, false);
                if (filter != null) {
                    filter.removeItem(COSName.CFM);
                }
                break;
            default:
                COSBase filters = dict.getDictionaryObject(COSName.CF);
                if (filters instanceof COSDictionary) {
                    ((COSDictionary) filters).setItem(COSName.STD_CF, COSName.getPDFName("StdCF"));
                }
        }
    }

    static COSArray mutateIds(COSArray ids, StringBuilder what) {
        switch (RANDOM.nextInt(5)) {
            case 0:
                what.append("/no id");
                return null;
            case 1:
                what.append("/empty id");
                return new COSArray();
            case 2:
                what.append("/null id");
                COSArray nulls = new COSArray();
                nulls.add(COSNull.NULL);
                return nulls;
            case 3:
                what.append("/name id");
                COSArray names = new COSArray();
                names.add(COSName.getPDFName("Id"));
                return names;
            default:
                what.append("/other id");
                COSArray other = new COSArray();
                other.add(new COSString(random(RANDOM.nextInt(20))));
                return other;
        }
    }

    // ---------------------------------------------------------------- handler cases

    static void handlerCase(StringBuilder sb, String name, COSDictionary dict, COSArray ids, int payloads)
            throws Exception {
        sb.append("CASE ").append(name).append('\n');
        sb.append("DICT ").append(ser(dict)).append('\n');
        sb.append("ID ").append(ids == null ? "absent" : ser(ids)).append('\n');
        SecurityHandler handler;
        try {
            PDEncryption encryption = new PDEncryption(dict);
            handler = encryption.getSecurityHandler();
            handler.prepareForDecryption(encryption, ids, new StandardDecryptionMaterial(""));
        } catch (IOException e) {
            sb.append("RESULT ERR ").append(e.getClass().getName()).append(' ').append(e.getMessage()).append('\n');
            return;
        } catch (Exception e) {
            IOException wrapped = new IOException("Error (" + e.getClass().getSimpleName()
                    + ") while creating security handler for decryption", e);
            sb.append("RESULT ERR ").append(wrapped.getClass().getName()).append(' ')
                    .append(wrapped.getMessage()).append('\n');
            return;
        }
        sb.append("RESULT OK ").append(describe(handler)).append('\n');
        for (int i = 0; i < payloads; i++) {
            strings(sb, handler);
            objects(sb, handler);
            streams(sb, handler);
        }
    }

    static final int[] LENGTHS_OF_DATA = {0, 1, 4, 5, 15, 16, 17, 20, 31, 32, 33, 47, 48, 49, 64, 100};

    static long objectNumber() {
        switch (RANDOM.nextInt(4)) {
            case 0:
                return RANDOM.nextInt(20);
            case 1:
                return RANDOM.nextInt(1 << 26);
            default:
                return RANDOM.nextInt(400);
        }
    }

    static int generation() {
        return RANDOM.nextInt(4) == 0 ? RANDOM.nextInt(70000) : RANDOM.nextInt(3);
    }

    static byte[] payload(SecurityHandler handler, long number, int generation, int maximum) throws Exception {
        if (RANDOM.nextBoolean()) {
            COSString plain = new COSString(random(RANDOM.nextInt(maximum)));
            try {
                handler.encryptString(plain, number, generation);
            } catch (IOException e) {
                // an AES key PDFBox cannot use: keep the plain bytes
            }
            return plain.getBytes();
        }
        if (RANDOM.nextBoolean()) {
            return random(LENGTHS_OF_DATA[RANDOM.nextInt(LENGTHS_OF_DATA.length)]);
        }
        return random(RANDOM.nextInt(maximum + 40));
    }

    static void strings(StringBuilder sb, SecurityHandler handler) throws Exception {
        long number = objectNumber();
        int generation = generation();
        COSString string = new COSString(payload(handler, number, generation, 120));
        String before = ser(string);
        handler.decrypt(string, number, generation);
        sb.append("STR ").append(number).append(' ').append(generation).append(' ').append(before)
                .append(" | OK ").append(ser(string)).append('\n');
    }

    static COSBase randomObject(SecurityHandler handler, long number, int generation, int depth) throws Exception {
        switch (RANDOM.nextInt(depth > 2 ? 4 : 8)) {
            case 0:
                return new COSString(payload(handler, number, generation, 60));
            case 1:
                return COSInteger.get(RANDOM.nextInt(1000));
            case 2:
                return COSName.getPDFName(pick(new String[] {"Type", "Sig", "Contents", "Metadata"}));
            case 3:
                return RANDOM.nextBoolean() ? COSBoolean.TRUE : COSNull.NULL;
            case 4:
                COSArray array = new COSArray();
                int size = RANDOM.nextInt(5);
                for (int i = 0; i < size; i++) {
                    array.add(randomObject(handler, number, generation, depth + 1));
                }
                return array;
            default:
                return randomDictionary(handler, number, generation, depth + 1, new COSDictionary());
        }
    }

    static final String[] DICTIONARY_KEYS = {"Type", "Contents", "ByteRange", "CF", "T", "V", "Kids", "Name"};

    static COSDictionary randomDictionary(SecurityHandler handler, long number, int generation, int depth,
            COSDictionary dict) throws Exception {
        int size = RANDOM.nextInt(6);
        for (int i = 0; i < size; i++) {
            String key = pick(DICTIONARY_KEYS);
            COSBase value;
            if (key.equals("Type") && RANDOM.nextBoolean()) {
                value = COSName.getPDFName(pick(new String[] {"Sig", "DocTimeStamp", "Page", "Metadata", "XRef"}));
            } else if (key.equals("ByteRange") && RANDOM.nextBoolean()) {
                value = new COSArray();
            } else if (key.equals("Contents") && RANDOM.nextBoolean()) {
                value = new COSString(payload(handler, number, generation, 60));
            } else {
                value = randomObject(handler, number, generation, depth);
            }
            dict.setItem(COSName.getPDFName(key), value);
        }
        return dict;
    }

    static void objects(StringBuilder sb, SecurityHandler handler) throws Exception {
        long number = objectNumber();
        int generation = generation();
        COSBase object = randomObject(handler, number, generation, 0);
        String before = ser(object);
        handler.decrypt(object, number, generation);
        sb.append("OBJ ").append(number).append(' ').append(generation).append(' ').append(before)
                .append(" | OK ").append(ser(object)).append('\n');
    }

    static void streams(StringBuilder sb, SecurityHandler handler) throws Exception {
        long number = objectNumber();
        int generation = generation();
        COSStream stream = new COSStream();
        switch (RANDOM.nextInt(6)) {
            case 0:
                stream.setItem(COSName.TYPE, COSName.METADATA);
                break;
            case 1:
                stream.setItem(COSName.TYPE, COSName.XREF);
                break;
            case 2:
                stream.setItem(COSName.TYPE, new COSString("Metadata"));
                break;
            default:
                break;
        }
        randomDictionary(handler, number, generation, 1, stream);
        byte[] data;
        int choice = RANDOM.nextInt(5);
        if (choice == 0) {
            data = concat("<?xpacket ".getBytes(StandardCharsets.ISO_8859_1), random(RANDOM.nextInt(30)));
        } else if (choice == 1) {
            data = random(RANDOM.nextInt(700));
        } else {
            data = payload(handler, number, generation, 300);
        }
        OutputStream output = stream.createRawOutputStream();
        output.write(data);
        output.close();
        String before = ser(stream);
        sb.append("STM ").append(number).append(' ').append(generation).append(' ').append(before).append(" | ");
        try {
            handler.decryptStream(stream, number, generation);
            sb.append("OK ").append(ser(stream)).append('\n');
        } catch (IOException e) {
            sb.append("ERR ").append(e.getClass().getName()).append(' ').append(e.getMessage()).append('\n');
        }
    }

    // ---------------------------------------------------------------- notation

    static COSBase copy(COSBase base) {
        if (base instanceof COSString) {
            return new COSString(((COSString) base).getBytes());
        }
        if (base instanceof COSArray) {
            COSArray copy = new COSArray();
            for (int i = 0; i < ((COSArray) base).size(); i++) {
                copy.add(copy(((COSArray) base).get(i)));
            }
            return copy;
        }
        if (base instanceof COSDictionary && !(base instanceof COSStream)) {
            COSDictionary copy = new COSDictionary();
            for (Map.Entry<COSName, COSBase> entry : ((COSDictionary) base).entrySet()) {
                copy.setItem(entry.getKey(), copy(entry.getValue()));
            }
            return copy;
        }
        return base;
    }

    static String hex(byte[] bytes) {
        StringBuilder sb = new StringBuilder();
        for (byte b : bytes) {
            sb.append(String.format("%02x", b & 0xff));
        }
        return sb.toString();
    }

    static String ser(COSBase base) throws IOException {
        StringBuilder sb = new StringBuilder();
        ser(base, sb);
        return sb.toString();
    }

    static void ser(COSBase base, StringBuilder sb) throws IOException {
        if (base == null || base instanceof COSNull) {
            sb.append('n');
        } else if (base instanceof COSBoolean) {
            sb.append(((COSBoolean) base).getValue() ? 't' : 'f');
        } else if (base instanceof COSInteger) {
            sb.append('i').append(((COSInteger) base).longValue());
        } else if (base instanceof COSFloat) {
            sb.append('r').append(String.format("%08x", Float.floatToRawIntBits(((COSFloat) base).floatValue())));
        } else if (base instanceof COSName) {
            sb.append('/').append(hex(((COSName) base).getName().getBytes(StandardCharsets.UTF_8)));
        } else if (base instanceof COSString) {
            sb.append('s').append(hex(((COSString) base).getBytes()));
        } else if (base instanceof COSObject) {
            sb.append('R').append(((COSObject) base).getObjectNumber()).append('.')
                    .append(((COSObject) base).getGenerationNumber());
        } else if (base instanceof COSArray) {
            sb.append('[');
            for (int i = 0; i < ((COSArray) base).size(); i++) {
                sb.append(' ');
                ser(((COSArray) base).get(i), sb);
            }
            sb.append(" ]");
        } else if (base instanceof COSDictionary) {
            if (base instanceof COSStream) {
                sb.append("S ");
            }
            sb.append("<<");
            for (Map.Entry<COSName, COSBase> entry : ((COSDictionary) base).entrySet()) {
                sb.append(' ');
                ser(entry.getKey(), sb);
                sb.append(' ');
                ser(entry.getValue(), sb);
            }
            sb.append(" >>");
            if (base instanceof COSStream) {
                InputStream input = ((COSStream) base).createRawInputStream();
                sb.append(" x").append(hex(IOUtils.toByteArray(input)));
                input.close();
            }
        } else {
            throw new IOException("cannot serialise " + base.getClass());
        }
    }
}
