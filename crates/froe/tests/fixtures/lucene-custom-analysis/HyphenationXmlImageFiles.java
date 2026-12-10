import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.xml.sax.InputSource;
import org.apache.lucene.analysis.compound.HyphenationCompoundWordTokenFilter;

/**
 * What the image's files and module image resources give read as a hyphenation grammar's external
 * entity, in each context one can be read in: the external subset, a parameter entity and a general
 * entity, in XML 1.0 and 1.1.
 *
 * usage: HyphenationXmlImageFiles <out file> <tree or jrt:/>...
 *
 * A tree contributes every regular file under it (links not followed) as a file:// URL. jrt:/
 * contributes every resource of the module image that is not a class file, and each module's
 * module-info.class (every class file reads alike: its CA FE start is a malformed UTF-8 sequence).
 *
 * One line per URL, sorted: <url> TAB the six outcomes' FNV-1a 64-bit hashes (hex, space-separated,
 * in the order subset10 pe10 ge10 subset11 pe11 ge11). An outcome is "OK" or the exception's
 * "class: message", the message cut to 300 UTF-16 units, hashed as UTF-8.
 */
public class HyphenationXmlImageFiles {
    static List<String> contexts(String url) {
        List<String> out = new ArrayList<>();
        for (String declaration : new String[]{"", "<?xml version=\"1.1\"?>"}) {
            out.add(declaration + "<!DOCTYPE hyphenation-info SYSTEM \"" + url + "\"><hyphenation-info/>");
            out.add(declaration + "<!DOCTYPE hyphenation-info [<!ENTITY % e SYSTEM \"" + url + "\">%e;]><hyphenation-info/>");
            out.add(declaration + "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM \"" + url
                + "\">]><hyphenation-info><classes>&e;</classes></hyphenation-info>");
        }
        return out;
    }

    static String fnv(String text) {
        long hash = 0xcbf29ce484222325L;
        for (byte b : text.getBytes(StandardCharsets.UTF_8)) {
            hash ^= (b & 0xff);
            hash *= 0x100000001b3L;
        }
        return String.format("%016x", hash);
    }

    public static void main(String[] args) throws Exception {
        List<String> urls = new ArrayList<>();
        for (int index = 1; index < args.length; index++) {
            if (args[index].equals("jrt:/")) {
                FileSystem jrt = FileSystems.getFileSystem(URI.create("jrt:/"));
                try (var stream = Files.walk(jrt.getPath("/modules"))) {
                    stream.filter(Files::isRegularFile)
                        .map(path -> path.toString().substring("/modules/".length()))
                        .filter(name -> !name.endsWith(".class") || name.endsWith("/module-info.class"))
                        .forEach(name -> urls.add("jrt:/" + name));
                }
                continue;
            }
            try (var stream = Files.walk(Paths.get(args[index]))) {
                stream.filter(path -> Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS))
                    .forEach(path -> urls.add("file://" + path));
            }
        }
        Collections.sort(urls);
        StringBuilder out = new StringBuilder();
        for (String url : urls) {
            StringJoiner hashes = new StringJoiner(" ");
            for (String grammar : contexts(url)) {
                String result;
                try {
                    InputSource source = new InputSource(new ByteArrayInputStream(grammar.getBytes(StandardCharsets.UTF_8)));
                    source.setSystemId("hyph.xml");
                    HyphenationCompoundWordTokenFilter.getHyphenationTree(source);
                    result = "OK";
                } catch (Throwable t) {
                    String message = String.valueOf(t.getMessage());
                    if (message.length() > 300) message = message.substring(0, 300);
                    result = t.getClass().getName() + ": " + message;
                }
                hashes.add(fnv(result));
            }
            out.append(url).append('\t').append(hashes).append('\n');
        }
        try (OutputStream stream = new FileOutputStream(args[0])) {
            stream.write(out.toString().getBytes(StandardCharsets.UTF_8));
        }
    }
}
