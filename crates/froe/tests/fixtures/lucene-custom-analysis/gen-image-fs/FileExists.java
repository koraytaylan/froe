import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.List;

/**
 * Prints `new File(name).exists()` for every name of the input file, one
 * escaped name per line (`\\`, `\n`, `\t`, `\r` and `\\uXXXX` over UTF-16 units),
 * as `name<TAB>true|false`. Run with the Sling process's user and working
 * directory (see dump.sh).
 */
public final class FileExists {
    private FileExists() {
    }

    private static String unescape(String text) {
        StringBuilder out = new StringBuilder();
        for (int at = 0; at < text.length(); at++) {
            char c = text.charAt(at);
            if (c != '\\') {
                out.append(c);
                continue;
            }
            char code = text.charAt(++at);
            switch (code) {
                case 'n': out.append('\n'); break;
                case 't': out.append('\t'); break;
                case 'r': out.append('\r'); break;
                case 'u': out.append((char) Integer.parseInt(text.substring(at + 1, at + 5), 16)); at += 4; break;
                default: out.append(code);
            }
        }
        return out.toString();
    }

    public static void main(String[] arguments) throws Exception {
        List<String> names = Files.readAllLines(Paths.get(arguments[0]), StandardCharsets.UTF_8);
        StringBuilder out = new StringBuilder();
        out.append("# user.dir=").append(System.getProperty("user.dir")).append('\n');
        for (String line : names) {
            out.append(line).append('\t').append(new File(unescape(line)).exists()).append('\n');
        }
        Files.write(Paths.get(arguments[1]), out.toString().getBytes(StandardCharsets.UTF_8));
    }
}
