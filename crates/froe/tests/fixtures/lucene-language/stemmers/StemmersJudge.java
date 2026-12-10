// The stemmers group's judge, beside ../LanguageJudge.java and compiled with
// it (it reuses its preset tokenizer and output format). See README.md.
//
// Usage: java StemmersJudge <jobs.tsv>
//
// Job line: <output>\t<kind>\t<target>\t<params>\t<input>
//   filter: delegated to LanguageJudge (SPI factory over preset tokens).
//   old:    target french|dutch|dutch-dict|brazilian|german — the filter class
//           built directly (the first two are not registered with SPI; the
//           analyzers reach them for matchVersion < 3.1), over preset tokens.
//           dutch-dict passes DutchAnalyzer's default stem dictionary.
//   lower:  target is a locale tag; each input line (escaped) is lower-cased
//           with String.toLowerCase(locale); output `lower <hex>`.
//   rslp:   target is portuguese.rslp or galician.rslp; dumps the steps
//           RSLPStemmerBase.parse builds from the bundled file.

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
                    case "rslp": runRslp(out, f[2]); break;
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
}
