// Searches the image's Snowball stemmers for inputs on which stem() throws.
// See README.md in this directory.
//
// Usage: java SnowballFaults <seed> <count-per-language> <words-dir>
//
// For each of the 23 stemmers: the words of <words-dir>/<Language>*.txt
// (one escaped stream per line, tokens TAB-separated, as the judge's
// inputs), then <count> seeded mutations of them (cuts, splices, case,
// doubled letters, apostrophes), each stemmed by ONE reused program
// instance as SnowballFilter reuses it. Every throw is printed as
//   fault <Language> <index> <word as UTF-16 hex> <class> <message>
// and a summary line per language.

import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.tartarus.snowball.SnowballProgram;

public class SnowballFaults {
    static final String[] LANGUAGES = { "Armenian", "Basque", "Catalan", "Danish", "Dutch", "English",
        "Finnish", "French", "German2", "German", "Hungarian", "Irish", "Italian", "Kp", "Lovins",
        "Norwegian", "Porter", "Portuguese", "Romanian", "Russian", "Spanish", "Swedish", "Turkish" };

    public static void main(String[] args) throws Exception {
        long seed = Long.parseLong(args[0]);
        int count = Integer.parseInt(args[1]);
        Path dir = Paths.get(args[2]);
        for (String language : LANGUAGES) {
            List<String> words = new ArrayList<>();
            try (DirectoryStream<Path> files = Files.newDirectoryStream(dir, language + "*.txt")) {
                for (Path file : files) {
                    for (String line : Files.readAllLines(file, StandardCharsets.UTF_8)) {
                        for (String token : line.split("\t")) {
                            if (token.startsWith("!")) token = token.substring(1);
                            int at = token.indexOf("@@");
                            if (at >= 0) token = token.substring(0, at);
                            words.add(unescape(token));
                        }
                    }
                }
            }
            if (words.isEmpty()) words.add("a");
            SnowballProgram program = (SnowballProgram) Class
                .forName("org.tartarus.snowball.ext." + language + "Stemmer").getDeclaredConstructor().newInstance();
            Random random = new Random(seed ^ language.hashCode());
            int faults = 0;
            int total = words.size() + count;
            for (int i = 0; i < total; i++) {
                String word = i < words.size() ? words.get(i) : mutate(words, random);
                try {
                    program.setCurrent(word);
                    program.stem();
                } catch (Throwable t) {
                    faults++;
                    if (faults <= 50) {
                        System.out.println("fault\t" + language + "\t" + i + "\t" + hex(word) + "\t"
                            + t.getClass().getName() + "\t" + t.getMessage());
                    }
                }
            }
            System.out.println("summary\t" + language + "\t" + total + "\t" + faults);
        }
    }

    static String mutate(List<String> words, Random random) {
        String a = words.get(random.nextInt(words.size()));
        String b = words.get(random.nextInt(words.size()));
        StringBuilder s = new StringBuilder();
        switch (random.nextInt(8)) {
            case 0: s.append(a).append(b); break;
            case 1: s.append(a, 0, random.nextInt(a.length() + 1)).append(b.substring(random.nextInt(b.length() + 1))); break;
            case 2: s.append(a.toUpperCase(Locale.ROOT)); break;
            case 3: for (char c : a.toCharArray()) { s.append(c); if (random.nextInt(3) == 0) s.append(c); } break;
            case 4: s.append(a).append('\'').append(b); break;
            case 5: s.append(b.substring(random.nextInt(b.length() + 1))); break;
            case 6: for (int k = 0; k < 1 + random.nextInt(4); k++) s.append(words.get(random.nextInt(words.size())), 0, 0).append(b.substring(random.nextInt(b.length() + 1))); break;
            default: s.append(a).append(b.substring(random.nextInt(b.length() + 1))).append(a.substring(random.nextInt(a.length() + 1))); break;
        }
        return s.toString();
    }

    static String hex(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) b.append(String.format("%04x", (int) s.charAt(i)));
        return b.toString();
    }

    static String unescape(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c != '\\' || i + 1 >= s.length()) { b.append(c); continue; }
            char e = s.charAt(++i);
            switch (e) {
                case 't': b.append('\t'); break;
                case 'n': b.append('\n'); break;
                case 'r': b.append('\r'); break;
                case '\\': b.append('\\'); break;
                case 'u': b.append((char) Integer.parseInt(s.substring(i + 1, i + 5), 16)); i += 4; break;
                default: b.append(e);
            }
        }
        return b.toString();
    }
}
