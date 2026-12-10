import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.text.*;
import java.util.*;

/**
 * Extracts, inside the pinned image (Temurin 21.0.10), everything the Rust port of
 * java.text.RuleBasedCollator needs and cannot derive from the JDK sources alone:
 *
 *   out/collation-rules.txt          the default rules (sun.util.locale.provider.CollationRules.DEFAULTRULES)
 *                                     and, per CollationData bundle, the tailoring the JVM appends to them
 *                                     (taken from Collator.getInstance(locale).getRules(), so a bundle whose
 *                                     tailoring would not parse is recorded with the tailoring that is used);
 *   out/collation-locales.txt        for a grid of (language, country, variant) triples, the length and
 *                                     String.hashCode of the rules Collator.getInstance(new Locale(...)) uses.
 *
 * It no longer writes collation-normalization.bin (combining classes and NFD/NFKD decompositions):
 * the clean-room Unicode foundation (WP1, crates/froe/src/java/unicode/) replaced that file with data
 * generated from the Unicode 15.0 UCD and checked by public-API probes.
 *
 * Run: gen-collation/run.sh CollationData
 */
public class CollationData {
    static String escape(String s) {
        StringBuilder b = new StringBuilder();
        for (char c : s.toCharArray()) {
            if (c >= 0x20 && c < 0x7f && c != '\\') b.append(c);
            else b.append(String.format("\\u%04x", (int) c));
        }
        return b.toString();
    }

    /** Like escape, but keeps printable non-ASCII text as UTF-8 (C1 controls and surrogates stay escaped). */
    static String escapeRules(String s) {
        StringBuilder b = new StringBuilder();
        for (char c : s.toCharArray()) {
            boolean raw = (c >= 0x20 && c < 0x7f && c != '\\') || (c >= 0xa0 && !Character.isSurrogate(c));
            if (raw) b.append(c);
            else b.append(String.format("\\u%04x", (int) c));
        }
        return b.toString();
    }

    static String defaultRules() throws Exception {
        java.lang.reflect.Field f = Class.forName("sun.util.locale.provider.CollationRules").getDeclaredField("DEFAULTRULES");
        f.setAccessible(true);
        return (String) f.get(null);
    }

    static String rulesOf(Locale l) {
        return ((RuleBasedCollator) Collator.getInstance(l)).getRules();
    }

    public static void main(String[] args) throws Exception {
        Files.createDirectories(Paths.get("out"));
        String def = defaultRules();
        writeRules(def);
        writeLocales();
        System.out.println("java.version " + System.getProperty("java.version") + " unicode via Character " + Character.getName(0x1FAE8));
    }

    static void writeRules(String def) throws Exception {
        FileSystem fs = FileSystems.getFileSystem(URI.create("jrt:/"));
        List<String> bundles = new ArrayList<>();
        try (var s = Files.list(fs.getPath("/modules/jdk.localedata/sun/text/resources/ext"))) {
            s.map(p -> p.getFileName().toString()).filter(n -> n.startsWith("CollationData_") && n.endsWith(".class"))
             .map(n -> n.substring("CollationData_".length(), n.length() - ".class".length())).sorted().forEach(bundles::add);
        }
        try (PrintStream out = new PrintStream(new FileOutputStream("out/collation-rules.txt"), true, "UTF-8")) {
            out.println("# bundle<TAB>rules (\\uXXXX escapes for controls, backslash and surrogates); the root line is DEFAULTRULES, every other line the tailoring appended to it");
            out.println("root\t" + escapeRules(def));
            for (String b : bundles) {
                Locale l = b.contains("_Latn") ? Locale.forLanguageTag(b.replace('_', '-'))
                        : b.contains("_") ? Locale.of(b.substring(0, b.indexOf('_')), b.substring(b.indexOf('_') + 1)) : Locale.of(b);
                String r = rulesOf(l);
                if (!r.startsWith(def)) throw new IllegalStateException("rules of " + b + " do not start with the default rules");
                out.println(b + "\t" + escapeRules(r.substring(def.length())));
            }
        }
    }

    static final String[] LANGUAGES = {
        "", "ar", "be", "bg", "ca", "cs", "da", "el", "es", "et", "fi", "fr", "he", "hi", "hr", "hu", "is", "ja", "ko",
        "lt", "lv", "mk", "no", "pl", "ro", "ru", "sk", "sl", "sq", "sr", "sv", "th", "tr", "uk", "vi", "zh",
        "EN", "en", "Fr", "FR", "iw", "ji", "yi", "in", "id", "nb", "nn", "NO", "ZH", "xx", "de", "x", "abcdefghi", "fr ",
        "f_r", "fr-FR", "türk", "tR", "root", "und", "sr_Latn", "zh_TW", "Th", "JA", "İw", "lo", "ms", "mt", "ga", "en_US"};
    static final String[] COUNTRIES = {
        "", "FR", "fr", "US", "NO", "no", "TW", "tw", "HK", "MO", "CN", "SG", "JP", "TH", "RS", "BA", "ME", "XX", "Latn", "419",
        "ES", "BE", "x", "Hant", "_", "CA", "IL", "Ny"};
    static final String[] VARIANT_COUNTRIES = {"", "NO", "JP", "TH", "TW", "RS", "HK", "FR"};
    static final String[] VARIANTS = {"NY", "ny", "JP", "TH", "Latn", "POSIX", "x_y", "Hant", "NY_x", "_", "B", "TRADITIONAL"};

    static void writeLocales() throws Exception {
        try (PrintStream out = new PrintStream(new FileOutputStream("out/collation-locales.txt"), true, "UTF-8")) {
            out.println("# language<TAB>country<TAB>variant<TAB>rules length<TAB>rules String.hashCode (\\uXXXX escapes)");
            for (String l : LANGUAGES) {
                for (String c : COUNTRIES) line(out, l, c, "");
                for (String c : VARIANT_COUNTRIES) for (String v : VARIANTS) line(out, l, c, v);
            }
        }
    }

    static void line(PrintStream out, String l, String c, String v) {
        String r;
        try {
            r = rulesOf(new Locale(l, c, v));
            out.println(escape(l) + "\t" + escape(c) + "\t" + escape(v) + "\t" + r.length() + "\t" + r.hashCode());
        } catch (RuntimeException e) {
            out.println(escape(l) + "\t" + escape(c) + "\t" + escape(v) + "\terror\t" + escape(e.toString()));
        }
    }
}
