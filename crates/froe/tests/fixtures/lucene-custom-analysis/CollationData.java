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
 *   out/collation-normalization.bin  canonical combining classes, the full NFD and NFKD decomposition of every
 *                                     code point (Hangul syllables excepted: algorithmic), as the JDK's ICU
 *                                     (jdk.internal.icu) computes them;
 *   out/collation-locales.txt        for a grid of (language, country, variant) triples, the length and
 *                                     String.hashCode of the rules Collator.getInstance(new Locale(...)) uses.
 *
 * The extractor also checks the assumptions the port relies on and fails loudly otherwise:
 * Normalizer2.getDecomposition(c) == Normalizer.normalize(c, NFD) whenever it is non-null, and
 * sun.text.ComposedCharIter enumerates exactly the documented ranges.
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
        writeNormalization();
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

    static void writeNormalization() throws Exception {
        jdk.internal.icu.text.Normalizer2 nfd = jdk.internal.icu.text.Normalizer2.getNFDInstance();
        List<int[]> ccc = new ArrayList<>();
        Map<Integer, String> canonical = new TreeMap<>();
        Map<Integer, String> compatibility = new TreeMap<>();
        for (int c = 0; c <= 0x10FFFF; c++) {
            int cc = jdk.internal.icu.lang.UCharacter.getCombiningClass(c);
            if (cc != 0) ccc.add(new int[] {c, cc});
            if (c >= 0xD800 && c <= 0xDFFF) continue;
            String s = new String(Character.toChars(c));
            String d = Normalizer.normalize(s, Normalizer.Form.NFD);
            String k = Normalizer.normalize(s, Normalizer.Form.NFKD);
            String raw = nfd.getDecomposition(c);
            if (raw != null && !raw.equals(d)) throw new IllegalStateException("getDecomposition differs at " + c);
            if (raw == null && !d.equals(s)) throw new IllegalStateException("getDecomposition null at " + c);
            boolean hangul = c >= 0xAC00 && c <= 0xD7A3;
            if (hangul) continue;
            if (!d.equals(s)) canonical.put(c, d);
            if (!k.equals(s)) compatibility.put(c, k);
        }
        checkComposedCharIter(canonical);
        try (DataOutputStream out = new DataOutputStream(new BufferedOutputStream(new FileOutputStream("out/collation-normalization.bin")))) {
            out.writeBytes("JNRM");
            out.writeInt(ccc.size());
            for (int[] e : ccc) { out.writeInt(e[0]); out.writeByte(e[1]); }
            writeMap(out, canonical);
            writeMap(out, compatibility);
        }
        System.out.println("ccc " + ccc.size() + " nfd " + canonical.size() + " nfkd " + compatibility.size());
    }

    static void writeMap(DataOutputStream out, Map<Integer, String> map) throws IOException {
        out.writeInt(map.size());
        for (var e : map.entrySet()) {
            int[] cps = e.getValue().codePoints().toArray();
            out.writeInt(e.getKey());
            out.writeByte(cps.length);
            for (int cp : cps) out.writeInt(cp);
        }
    }

    static void checkComposedCharIter(Map<Integer, String> canonical) {
        sun.text.ComposedCharIter iter = new sun.text.ComposedCharIter();
        List<Integer> expected = new ArrayList<>();
        for (int c : canonical.keySet()) {
            boolean inRange = c < 0x30ff || (c >= 0xf900 && c < 0x115bc) || (c >= 0x1d15e && c < 0x1d1c1) || (c >= 0x2f800 && c < 0x2fa1e);
            if (inRange) expected.add(c);
        }
        int i = 0;
        int c;
        while ((c = iter.next()) != sun.text.ComposedCharIter.DONE) {
            if (i >= expected.size() || expected.get(i) != c) throw new IllegalStateException("ComposedCharIter differs at " + i + ": " + c);
            if (!iter.decomposition().equals(canonical.get(c))) throw new IllegalStateException("ComposedCharIter decomposition differs at " + c);
            i++;
        }
        if (i != expected.size()) throw new IllegalStateException("ComposedCharIter stops at " + i + " of " + expected.size());
        System.out.println("ComposedCharIter " + i);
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
