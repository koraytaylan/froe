// The judge behind the language-analysis vectors: runs the image's own
// lucene-analyzers-common 4.7.2 classes (embedded in oak-lucene 1.90.0)
// over generated inputs and writes what they produce. See README.md.
//
// Usage: java LanguageJudge <jobs.tsv>
//
// Each job line: <output>\t<kind>\t<target>\t<params>\t<input>
//   kind filter:   target is an SPI factory name, or several joined by '>'
//                  for a chain whose params are prefixed "<index>.";
//                  params are k=v pairs
//                  joined by '|' (with %7C, %3D, %25 escapes) and always
//                  get luceneMatchVersion=LUCENE_47 unless given. Each
//                  input line is one stream: TAB-separated tokens, each
//                  `[!]text[@@type]` (! marks a keyword), text escaped.
//   analyzer:      target is an Analyzer class; params may hold
//                  version=<Version> and stopwords=<resource>; each input
//                  line is one text, escaped.
// Escapes in inputs: a backslash followed by a backslash, t, n or r, or by
// u and four hex digits for one UTF-16 unit (lone surrogates allowed).
//
// Resources a factory names are read from ./resources/<name> when such a
// file exists, else from the class path, as Oak's NodeStateResourceLoader
// reads a child node first and its class path second.

import java.io.*;
import java.lang.reflect.Constructor;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.Tokenizer;
import org.apache.lucene.analysis.tokenattributes.*;
import org.apache.lucene.analysis.util.*;
import org.apache.lucene.util.Version;

public class LanguageJudge {

    public static void main(String[] args) throws Exception {
        for (String job : Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8)) {
            if (job.isEmpty() || job.startsWith("#")) continue;
            String[] f = job.split("\t", -1);
            List<String> input = Files.readAllLines(Paths.get(f[4]), StandardCharsets.UTF_8);
            try (PrintWriter out = new PrintWriter(new OutputStreamWriter(
                    new FileOutputStream(f[0]), StandardCharsets.UTF_8))) {
                out.print("job\t" + f[1] + "\t" + f[2] + "\t" + f[3] + "\n");
                if (f[1].equals("filter")) runFilter(out, f[2], params(f[3]), input);
                else if (f[1].equals("analyzer")) runAnalyzer(out, f[2], params(f[3]), input);
                else throw new IllegalArgumentException("kind " + f[1]);
            }
        }
    }

    static Map<String, String> params(String text) {
        Map<String, String> map = new LinkedHashMap<>();
        if (text.isEmpty()) return map;
        for (String pair : text.split("\\|", -1)) {
            int eq = pair.indexOf('=');
            map.put(unpercent(pair.substring(0, eq)), unpercent(pair.substring(eq + 1)));
        }
        return map;
    }

    static String unpercent(String s) {
        return s.replace("%7C", "|").replace("%3D", "=").replace("%25", "%");
    }

    static final class Loader implements ResourceLoader {
        final ResourceLoader classpath = new ClasspathResourceLoader(LanguageJudge.class.getClassLoader());
        public InputStream openResource(String resource) throws IOException {
            Path p = Paths.get("resources").resolve(resource);
            if (!resource.isEmpty() && Files.isRegularFile(p)) return Files.newInputStream(p);
            return classpath.openResource(resource);
        }
        public <T> Class<? extends T> findClass(String cname, Class<T> expectedType) {
            return classpath.findClass(cname, expectedType);
        }
        public <T> T newInstance(String cname, Class<T> expectedType) {
            return classpath.newInstance(cname, expectedType);
        }
    }

    static void runFilter(PrintWriter out, String name, Map<String, String> p, List<String> input) {
        Preset source = new Preset();
        TokenStream stream = source;
        try {
            // A chain names its factories joined by '>', and each factory's
            // params carry its index: "0.articles=x".
            String[] names = name.split(">");
            for (int i = 0; i < names.length; i++) {
                Map<String, String> args = new HashMap<>();
                for (Map.Entry<String, String> e : p.entrySet()) {
                    String key = e.getKey();
                    if (names.length > 1) {
                        if (!key.startsWith(i + ".")) continue;
                        key = key.substring((i + ".").length());
                    }
                    args.put(key, e.getValue());
                }
                if (!args.containsKey("luceneMatchVersion")) args.put("luceneMatchVersion", "LUCENE_47");
                else if (args.get("luceneMatchVersion").equals("<absent>")) args.remove("luceneMatchVersion");
                TokenFilterFactory factory = TokenFilterFactory.forName(names[i], args);
                if (factory instanceof ResourceLoaderAware) ((ResourceLoaderAware) factory).inform(new Loader());
                stream = factory.create(stream);
            }
        } catch (Throwable t) {
            error(out, t);
            return;
        }
        for (String line : input) {
            out.print("in\t" + line + "\n");
            source.next = line;
            source.setReaderUnchecked(new StringReader(""));
            consume(out, stream);
        }
    }

    static void runAnalyzer(PrintWriter out, String clazz, Map<String, String> p, List<String> input) {
        Analyzer analyzer;
        try {
            Version version = Version.parseLeniently(p.getOrDefault("version", "LUCENE_47"));
            Class<? extends Analyzer> c = Class.forName(clazz).asSubclass(Analyzer.class);
            // As Oak's createAnalyzerViaReflection: a stop set only for a
            // StopwordAnalyzerBase, read with replacement of malformed input.
            if (p.containsKey("stopwords") && StopwordAnalyzerBase.class.isAssignableFrom(c)) {
                Reader r = new InputStreamReader(new Loader().openResource(p.get("stopwords")), StandardCharsets.UTF_8);
                CharArraySet stop = WordlistLoader.getWordSet(r, version);
                analyzer = c.getConstructor(Version.class, CharArraySet.class).newInstance(version, stop);
            } else {
                analyzer = c.getConstructor(Version.class).newInstance(version);
            }
        } catch (Throwable t) {
            error(out, t);
            return;
        }
        for (String line : input) {
            out.print("in\t" + line + "\n");
            try {
                consume(out, analyzer.tokenStream("f", unescape(line)));
            } catch (Throwable t) {
                error(out, t);
            }
        }
    }

    static void consume(PrintWriter out, TokenStream stream) {
        try {
            CharTermAttribute term = stream.addAttribute(CharTermAttribute.class);
            PositionIncrementAttribute inc = stream.addAttribute(PositionIncrementAttribute.class);
            PositionLengthAttribute len = stream.addAttribute(PositionLengthAttribute.class);
            OffsetAttribute off = stream.addAttribute(OffsetAttribute.class);
            TypeAttribute type = stream.addAttribute(TypeAttribute.class);
            KeywordAttribute kw = stream.addAttribute(KeywordAttribute.class);
            stream.reset();
            while (stream.incrementToken()) {
                out.print("token\t" + hex(term.buffer(), term.length()) + "\t" + inc.getPositionIncrement()
                        + "\t" + len.getPositionLength() + "\t" + off.startOffset() + "\t" + off.endOffset()
                        + "\t" + type.type() + "\t" + (kw.isKeyword() ? 1 : 0) + "\n");
            }
            stream.end();
            out.print("end\t" + inc.getPositionIncrement() + "\t" + off.endOffset() + "\n");
            stream.close();
        } catch (Throwable t) {
            error(out, t);
            try { stream.close(); } catch (Throwable ignored) { }
        }
    }

    static void error(PrintWriter out, Throwable t) {
        String m = String.valueOf(t.getMessage()).replace('\t', ' ').replace('\n', ' ').replace('\r', ' ');
        out.print("error\t" + t.getClass().getName() + "\t" + m + "\n");
    }

    static String hex(char[] buffer, int length) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < length; i++) b.append(String.format("%04x", (int) buffer[i]));
        return b.toString();
    }

    static String unescape(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c != '\\') { b.append(c); continue; }
            char e = s.charAt(++i);
            switch (e) {
                case 't': b.append('\t'); break;
                case 'n': b.append('\n'); break;
                case 'r': b.append('\r'); break;
                case '\\': b.append('\\'); break;
                case 'u': b.append((char) Integer.parseInt(s.substring(i + 1, i + 5), 16)); i += 4; break;
                default: throw new IllegalArgumentException("escape " + e);
            }
        }
        return b.toString();
    }

    /** A tokenizer that replays the tokens of one input line. */
    static final class Preset extends Tokenizer {
        final CharTermAttribute term = addAttribute(CharTermAttribute.class);
        final OffsetAttribute off = addAttribute(OffsetAttribute.class);
        final TypeAttribute type = addAttribute(TypeAttribute.class);
        final KeywordAttribute kw = addAttribute(KeywordAttribute.class);
        final PositionIncrementAttribute inc = addAttribute(PositionIncrementAttribute.class);
        String next = "";
        List<String[]> tokens = new ArrayList<>();
        int at;
        int offset;

        Preset() { super(new StringReader("")); }

        void setReaderUnchecked(Reader r) {
            try { setReader(r); } catch (IOException e) { throw new UncheckedIOException(e); }
        }

        @Override public void reset() throws IOException {
            super.reset();
            tokens.clear();
            if (!next.isEmpty()) {
                for (String t : next.split("\t", -1)) {
                    boolean keyword = t.startsWith("!");
                    if (keyword) t = t.substring(1);
                    String ty = "word";
                    int sep = t.indexOf("@@");
                    if (sep >= 0) { ty = t.substring(sep + 2); t = t.substring(0, sep); }
                    tokens.add(new String[] { unescape(t), ty, keyword ? "1" : "0" });
                }
            }
            at = 0;
            offset = 0;
        }

        @Override public boolean incrementToken() {
            if (at >= tokens.size()) return false;
            clearAttributes();
            String[] t = tokens.get(at++);
            term.setEmpty().append(t[0]);
            // Interned, as every type a real tokenizer sets is a literal:
            // CJKBigramFilter compares types by identity.
            type.setType(t[1].intern());
            kw.setKeyword(t[2].equals("1"));
            off.setOffset(offset, offset + t[0].length());
            offset += t[0].length() + 1;
            return true;
        }

        @Override public void end() throws IOException {
            super.end();
            int last = Math.max(0, offset - 1);
            off.setOffset(last, last);
        }
    }
}
