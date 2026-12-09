import java.lang.reflect.Field;
/** Prints the WordPerfect charset tables of the image's tika-parsers 1.28.5 as hex UTF-16. */
public class DumpWpCharsets {
    public static void main(String[] args) throws Exception {
        for (String cls : new String[] {"WP5Charsets", "WP6Charsets"}) {
            Class<?> c = Class.forName("org.apache.tika.parser.wordperfect." + cls);
            Field f = c.getDeclaredField("EXTENDED_CHARSETS");
            f.setAccessible(true);
            char[][] t = (char[][]) f.get(null);
            for (int i = 0; i < t.length; i++) {
                StringBuilder b = new StringBuilder(cls + " " + i);
                for (char ch : t[i]) b.append(String.format(" %04x", (int) ch));
                System.out.println(b);
            }
        }
        Field f = Class.forName("org.apache.tika.parser.wordperfect.WP6Charsets").getDeclaredField("DEFAULT_EXTENDED_INTL_CHARS");
        f.setAccessible(true);
        StringBuilder b = new StringBuilder("INTL");
        for (char ch : (char[]) f.get(null)) b.append(String.format(" %04x", (int) ch));
        System.out.println(b);
    }
}
