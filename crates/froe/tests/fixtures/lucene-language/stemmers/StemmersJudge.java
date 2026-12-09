// The stemmers group's judge, beside ../LanguageJudge.java and compiled with
// it (it reuses its preset tokenizer and output format). See README.md.
//
// Usage: java --add-opens java.base/java.lang=ALL-UNNAMED --add-opens java.base/sun.text=ALL-UNNAMED \
//            StemmersJudge <jobs.tsv>
//
// Job line: <output>\t<kind>\t<target>\t<params>\t<input>
//   filter: delegated to LanguageJudge (SPI factory over preset tokens).
//   old:    target french|dutch|dutch-dict|brazilian|german — the filter class
//           built directly (the first two are not registered with SPI; the
//           analyzers reach them for matchVersion < 3.1), over preset tokens.
//           dutch-dict passes DutchAnalyzer's default stem dictionary.
//   lower:  target is a locale tag; each input line (escaped) is lower-cased
//           with String.toLowerCase(locale); output `lower <hex>`.
//   tables: dumps the JVM's Character.isLetter(char), isUpperCase(char) and
//           ConditionalSpecialCasing.isCased(int) as inclusive hex ranges.
//   rslp:   target is portuguese.rslp or galician.rslp; dumps the steps
//           RSLPStemmerBase.parse builds from the bundled file.
//   breaks: dumps the word BreakIterator String.toLowerCase consults for a
//           final sigma (ConditionalSpecialCasing.isFinalCased): its class
//           and checksum per locale, its state tables, and the category
//           of every code point as inclusive hex ranges.

import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.util.CharArrayMap;
import org.apache.lucene.util.Version;

public class StemmersJudge {

    public static void main(String[] args) throws Exception {
        for (String job : Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8)) {
            if (job.isEmpty() || job.startsWith("#")) continue;
            String[] f = job.split("\t", -1);
            List<String> input = f[4].isEmpty() ? List.of() : Files.readAllLines(Paths.get(f[4]), StandardCharsets.UTF_8);
            try (PrintWriter out = new PrintWriter(new OutputStreamWriter(
                    new FileOutputStream(f[0]), StandardCharsets.UTF_8))) {
                out.print("job\t" + f[1] + "\t" + f[2] + "\t" + f[3] + "\n");
                switch (f[1]) {
                    case "filter": LanguageJudge.runFilter(out, f[2], LanguageJudge.params(f[3]), input); break;
                    case "old": runOld(out, f[2], input); break;
                    case "lower": runLower(out, f[2], input); break;
                    case "tables": runTables(out); break;
                    case "rslp": runRslp(out, f[2]); break;
                    case "breaks": runBreaks(out); break;
                    default: throw new IllegalArgumentException("kind " + f[1]);
                }
            }
        }
    }

    static TokenStream oldFilter(String target, TokenStream in) {
        switch (target) {
            case "french": return new org.apache.lucene.analysis.fr.FrenchStemFilter(in);
            case "dutch": return new org.apache.lucene.analysis.nl.DutchStemFilter(in);
            case "dutch-dict": {
                CharArrayMap<String> dict = new CharArrayMap<String>(Version.LUCENE_30, 4, false);
                dict.put("fiets", "fiets");
                dict.put("bromfiets", "bromfiets");
                dict.put("ei", "eier");
                dict.put("kind", "kinder");
                return new org.apache.lucene.analysis.nl.DutchStemFilter(in, dict);
            }
            case "brazilian": return new org.apache.lucene.analysis.br.BrazilianStemFilter(in);
            case "german": return new org.apache.lucene.analysis.de.GermanStemFilter(in);
            default: throw new IllegalArgumentException(target);
        }
    }

    static void runOld(PrintWriter out, String target, List<String> input) {
        LanguageJudge.Preset source = new LanguageJudge.Preset();
        TokenStream stream = oldFilter(target, source);
        for (String line : input) {
            out.print("in\t" + line + "\n");
            source.next = line;
            source.setReaderUnchecked(new StringReader(""));
            LanguageJudge.consume(out, stream);
        }
    }

    static void runLower(PrintWriter out, String tag, List<String> input) {
        Locale locale = Locale.forLanguageTag(tag);
        for (String line : input) {
            String s = LanguageJudge.unescape(line).toLowerCase(locale);
            out.print("in\t" + line + "\n");
            out.print("lower\t" + LanguageJudge.hex(s.toCharArray(), s.length()) + "\n");
        }
    }

    interface IntPredicate { boolean test(int c) throws Exception; }

    static void ranges(PrintWriter out, String name, int last, IntPredicate p) throws Exception {
        int start = -1;
        for (int c = 0; c <= last + 1; c++) {
            boolean in = c <= last && p.test(c);
            if (in && start < 0) start = c;
            if (!in && start >= 0) {
                out.printf("%s\t%x\t%x\n", name, start, c - 1);
                start = -1;
            }
        }
    }

    static void runTables(PrintWriter out) throws Exception {
        out.print("# java.version " + System.getProperty("java.version") + "\n");
        ranges(out, "letter", 0xFFFF, c -> Character.isLetter((char) c));
        ranges(out, "upper", 0xFFFF, c -> Character.isUpperCase((char) c));
        Method cased = Class.forName("java.lang.ConditionalSpecialCasing").getDeclaredMethod("isCased", int.class);
        cased.setAccessible(true);
        ranges(out, "cased", 0x10FFFF, c -> (Boolean) cased.invoke(null, c));
    }

    static Object field(Object o, String name) throws Exception {
        Class<?> c = o.getClass();
        while (c != null) {
            try {
                Field f = c.getDeclaredField(name);
                f.setAccessible(true);
                return f.get(o);
            } catch (NoSuchFieldException e) {
                c = c.getSuperclass();
            }
        }
        throw new NoSuchFieldException(name);
    }

    static String chars(Object a) {
        return a == null ? "-" : LanguageJudge.hex((char[]) a, ((char[]) a).length);
    }

    static void runRslp(PrintWriter out, String resource) throws Exception {
        Class<?> base = Class.forName("org.apache.lucene.analysis.pt.RSLPStemmerBase");
        Class<?> owner = resource.startsWith("galician")
            ? Class.forName("org.apache.lucene.analysis.gl.GalicianStemmer")
            : Class.forName("org.apache.lucene.analysis.pt.PortugueseStemmer");
        Method parse = base.getDeclaredMethod("parse", Class.class, String.class);
        parse.setAccessible(true);
        @SuppressWarnings("unchecked")
        Map<String, Object> steps = (Map<String, Object>) parse.invoke(null, owner, resource);
        for (String name : new TreeSet<>(steps.keySet())) {
            Object step = steps.get(name);
            char[][] suffixes = (char[][]) field(step, "suffixes");
            StringBuilder sb = new StringBuilder();
            if (suffixes != null) for (char[] s : suffixes) sb.append(sb.length() == 0 ? "" : ",").append(chars(s));
            out.print("step\t" + name + "\t" + field(step, "min") + "\t" + (suffixes == null ? "-" : sb) + "\n");
            for (Object rule : (Object[]) field(step, "rules")) {
                String kind = rule.getClass().getSimpleName();
                StringBuilder ex = new StringBuilder();
                if (kind.equals("RuleWithSuffixExceptions")) {
                    for (char[] e : (char[][]) field(rule, "exceptions")) ex.append(ex.length() == 0 ? "" : ",").append(chars(e));
                } else if (kind.equals("RuleWithSetExceptions")) {
                    List<String> words = new ArrayList<>();
                    for (Object w : (Iterable<?>) field(rule, "exceptions")) {
                        char[] cs = w instanceof char[] ? (char[]) w : w.toString().toCharArray();
                        words.add(chars(cs));
                    }
                    Collections.sort(words);
                    ex.append(String.join(",", words));
                }
                out.print("rule\t" + kind + "\t" + chars(field(rule, "suffix")) + "\t" + field(rule, "min")
                        + "\t" + chars(field(rule, "replacement")) + "\t" + (ex.length() == 0 ? "-" : ex) + "\n");
            }
        }
    }

    static String list(Object array) {
        StringBuilder sb = new StringBuilder();
        int n = Array.getLength(array);
        for (int i = 0; i < n; i++) {
            Object v = Array.get(array, i);
            sb.append(i == 0 ? "" : ",").append(v instanceof Boolean ? ((Boolean) v ? "1" : "0") : v.toString());
        }
        return sb.toString();
    }

    static void runBreaks(PrintWriter out) throws Exception {
        java.text.BreakIterator iterator = null;
        for (String tag : new String[] { "de-DE", "fr-FR", "nl-NL", "pt-BR" }) {
            java.text.BreakIterator b = java.text.BreakIterator.getWordInstance(Locale.forLanguageTag(tag));
            out.print("# " + tag + " " + b.getClass().getName() + " checksum " + field(b, "checksum") + "\n");
            if (iterator == null) iterator = b;
        }
        out.print("categories\t" + field(iterator, "numCategories") + "\n");
        out.print("forward\t" + list(field(iterator, "stateTable")) + "\n");
        out.print("backward\t" + list(field(iterator, "backwardsStateTable")) + "\n");
        out.print("end\t" + list(field(iterator, "endStates")) + "\n");
        out.print("lookahead\t" + list(field(iterator, "lookaheadStates")) + "\n");
        Method lookup = iterator.getClass().getDeclaredMethod("lookupCategory", int.class);
        lookup.setAccessible(true);
        int start = 0;
        int category = (Integer) lookup.invoke(iterator, 0);
        for (int c = 1; c <= 0x110000; c++) {
            int next = c <= 0x10FFFF ? (Integer) lookup.invoke(iterator, c) : Integer.MIN_VALUE;
            if (next != category) {
                out.printf("category\t%x\t%x\t%d\n", start, c - 1, category);
                start = c;
                category = next;
            }
        }
    }
}
