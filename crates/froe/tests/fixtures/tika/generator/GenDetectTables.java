import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.List;

import org.apache.tika.mime.MediaType;
import org.apache.tika.mime.MediaTypeRegistry;
import org.apache.tika.mime.MimeType;
import org.apache.tika.mime.MimeTypes;

/**
 * Writes crates/froe/src/tika/detect/magic.txt: the default MimeTypes of
 * tika-core 1.28.5 (its bundled tika-mimetypes.xml) as MimeTypes.init
 * leaves them, read by reflection so nothing is re-derived by hand:
 *
 * <pre>
 *   m PRIORITY TYPE CLAUSE...   the sorted `magics` list, one per line
 *   x TYPE NAMESPACE LOCAL      the sorted `xmls` list's root-XML entries
 *   s TYPE SUPERTYPE            MediaTypeRegistry.getSupertype per type
 *   e TYPE EXTENSION            MimeType.getExtension, where not empty
 * </pre>
 *
 * A clause is written in prefix form: "and N", "or N", "min K N" followed
 * by N clauses, or a match "m BEGIN END FLAGS PATTERN MASK" where FLAGS is
 * r (regex), i (stringignorecase), ri, or -, PATTERN and MASK are the
 * MagicDetector's (already masked) bytes in hex, MASK "-" when all 0xff.
 * Fields are tab separated, clause tokens space separated; NAMESPACE and
 * LOCAL are "-" when empty.
 *
 * Run in the image's JVM:
 * javac -cp tika-core-1.28.5.jar -d c GenDetectTables.java
 * java -cp c:tika-core-1.28.5.jar GenDetectTables magic.txt
 */
public class GenDetectTables {
    public static void main(String[] arguments) throws Exception {
        MimeTypes types = MimeTypes.getDefaultMimeTypes();
        StringBuilder out = new StringBuilder();
        for (Object magic : (List<?>) field(types, "magics")) {
            out.append("m\t").append(field(magic, "priority")).append('\t')
                    .append(((MimeType) field(magic, "type")).getType()).append('\t');
            clause(field(magic, "clause"), out);
            out.setLength(out.length() - 1);
            out.append('\n');
        }
        for (Object type : (List<?>) field(types, "xmls")) {
            for (Object root : (List<?>) field(type, "rootXML")) {
                out.append("x\t").append(((MimeType) type).getType()).append('\t')
                        .append(dash((String) field(root, "namespaceURI"))).append('\t')
                        .append(dash((String) field(root, "localName"))).append('\n');
            }
        }
        MediaTypeRegistry registry = types.getMediaTypeRegistry();
        for (MediaType type : registry.getTypes()) {
            MediaType supertype = registry.getSupertype(type);
            out.append("s\t").append(type).append('\t')
                    .append(supertype == null ? "-" : supertype.toString()).append('\n');
        }
        for (MediaType type : registry.getTypes()) {
            MimeType mime = types.getRegisteredMimeType(type.toString());
            if (mime != null && !mime.getExtension().isEmpty()) {
                out.append("e\t").append(type).append('\t').append(mime.getExtension())
                        .append('\n');
            }
        }
        Files.write(Paths.get(arguments[0]), out.toString().getBytes(StandardCharsets.UTF_8));
    }

    static String dash(String value) {
        return value == null || value.isEmpty() ? "-" : value;
    }

    static void clause(Object clause, StringBuilder out) throws Exception {
        String name = clause.getClass().getSimpleName();
        if (name.equals("AndClause")) {
            Object[] clauses = (Object[]) field(clause, "clauses");
            out.append("and ").append(clauses.length).append(' ');
            for (Object inner : clauses) {
                clause(inner, out);
            }
        } else if (name.equals("OrClause")) {
            List<?> clauses = (List<?>) field(clause, "clauses");
            out.append("or ").append(clauses.size()).append(' ');
            for (Object inner : clauses) {
                clause(inner, out);
            }
        } else if (name.equals("MinShouldMatchClause")) {
            List<?> clauses = (List<?>) field(clause, "clauses");
            out.append("min ").append(field(clause, "min")).append(' ')
                    .append(clauses.size()).append(' ');
            for (Object inner : clauses) {
                clause(inner, out);
            }
        } else if (name.equals("MagicMatch")) {
            Method method = clause.getClass().getDeclaredMethod("getDetector");
            method.setAccessible(true);
            Object detector = method.invoke(clause);
            boolean regex = (Boolean) field(detector, "isRegex");
            boolean ignoreCase = (Boolean) field(detector, "isStringIgnoreCase");
            byte[] pattern = (byte[]) field(detector, "pattern");
            byte[] mask = (byte[]) field(detector, "mask");
            boolean full = true;
            for (byte b : mask) {
                full &= b == -1;
            }
            String flags = (regex ? "r" : "") + (ignoreCase ? "i" : "");
            out.append("m ").append(field(detector, "offsetRangeBegin")).append(' ')
                    .append(field(detector, "offsetRangeEnd")).append(' ')
                    .append(flags.isEmpty() ? "-" : flags).append(' ')
                    .append(hex(pattern)).append(' ')
                    .append(full ? "-" : hex(mask)).append(' ');
        } else {
            throw new IllegalStateException(name);
        }
    }

    static String hex(byte[] bytes) {
        StringBuilder out = new StringBuilder();
        for (byte b : bytes) {
            out.append(String.format("%02x", b & 0xff));
        }
        return out.length() == 0 ? "~" : out.toString();
    }

    static Object field(Object object, String name) throws Exception {
        for (Class<?> type = object.getClass(); type != null; type = type.getSuperclass()) {
            try {
                Field field = type.getDeclaredField(name);
                field.setAccessible(true);
                return field.get(object);
            } catch (NoSuchFieldException e) {
                // the superclass
            }
        }
        throw new NoSuchFieldException(name);
    }
}
