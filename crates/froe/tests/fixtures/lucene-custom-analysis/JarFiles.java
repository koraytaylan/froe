import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.jar.JarFile;
import java.util.zip.ZipFile;

/**
 * What opening each file the image ships as a jar gives, as a `jar:file:` URL's
 * JarURLConnection opens it (URLJarFile: new JarFile(file, true, OPEN_READ, version)):
 * "zip" when it opens, else the exception (class: message).
 *
 * usage: JarFiles <out file> <tree>...
 *
 * One line per path the walk lists (links not followed) that names a regular file (links followed),
 * sorted: <path, spaces as \s and backslashes doubled> <outcome>.
 */
public class JarFiles {
    public static void main(String[] args) throws Exception {
        List<String> paths = new ArrayList<>();
        for (int index = 1; index < args.length; index++) {
            try (var stream = Files.walk(Paths.get(args[index]))) {
                stream.filter(path -> Files.isRegularFile(path)).forEach(path -> paths.add(path.toString()));
            }
        }
        Collections.sort(paths);
        StringBuilder out = new StringBuilder();
        for (String path : paths) {
            String outcome;
            try (JarFile jar = new JarFile(new File(path), true, ZipFile.OPEN_READ, JarFile.baseVersion())) {
                outcome = "zip";
            } catch (Exception e) {
                outcome = e.toString();
            }
            out.append(path.replace("\\", "\\\\").replace(" ", "\\s")).append(' ').append(outcome).append('\n');
        }
        try (OutputStream stream = new FileOutputStream(args[0])) {
            stream.write(out.toString().getBytes(StandardCharsets.UTF_8));
        }
    }
}
