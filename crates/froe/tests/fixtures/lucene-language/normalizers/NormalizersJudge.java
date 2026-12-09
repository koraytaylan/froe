// The normalizers group's judge: ../LanguageJudge.java with two changes
// (see README.md here):
//  * the preset tokenizer interns the types it sets, as every type a real
//    tokenizer sets is an interned literal -- CJKBigramFilter compares
//    types by identity, and an un-interned substring would never match;
//  * a third kind, charfilter: target is a CharFilterFactory SPI name;
//    each input line is one text (escaped); the output is one token whose
//    term is the whole filtered text, start correctOffset(0), end
//    correctOffset(filtered length), type "charfilter", then an end line
//    with the filtered length;
//  * a preset token may carry explicit offsets and an increment,
//    `[!]text##start,end,increment[@@type]`; the next unmarked token then
//    starts one past that end, and end() reports the last end.
//
// The original header follows.
// The judge behind the language-analysis vectors: runs the image's own
// lucene-analyzers-common 4.7.2 classes (embedded in oak-lucene 1.90.0)
// over generated inputs and writes what they produce. See README.md.
//
// Usage: java NormalizersJudge <jobs.tsv>
//
// Each job line: <output>\t<kind>\t<target>\t<params>\t<input>
//   kind filter:   target is an SPI factory name; params are k=v pairs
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

public class NormalizersJudge {

    public static void main(String[] args) throws Exception {
        for (String job : Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8)) {
            if (job.isEmpty() || job.startsWith("#")) continue;
            String[] f = job.split("\t", -1);
            List<String> input = Files.readAllLines(Paths.get(f[4]), StandardCharsets.UTF_8);
            try (PrintWriter out = new PrintWriter(new OutputStreamWriter(
                    new FileOutputStream(f[0]), StandardCharsets.UTF_8))) {
                out.print("job\t" + f[1] + "\t" + f[2] + (f[3].isEmpty() ? "" : "\t" + f[3]) + "\n");
                if (f[1].equals("filter")) runFilter(out, f[2], params(f[3]), input);
                else if (f[1].equals("analyzer")) runAnalyzer(out, f[2], params(f[3]), input);
                else if (f[1].equals("charfilter")) runCharFilter(out, f[2], params(f[3]), input);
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
        final ResourceLoader classpath = new ClasspathResourceLoader(NormalizersJudge.class.getClassLoader());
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
        Map<String, String> args = new HashMap<>(p);
        if (!args.containsKey("luceneMatchVersion")) args.put("luceneMatchVersion", "LUCENE_47");
        else if (args.get("luceneMatchVersion").equals("<absent>")) args.remove("luceneMatchVersion");
        Preset source = new Preset();
        TokenStream stream;
        try {
            TokenFilterFactory factory = TokenFilterFactory.forName(name, args);
            if (factory instanceof ResourceLoaderAware) ((ResourceLoaderAware) factory).inform(new Loader());
            stream = factory.create(source);
        } catch (Throwable t) {
            error(out, t);
            return;
        }
        for (String line : input) {
            out.print((line.isEmpty() ? "in" : "in\t" + line) + "\n");
            source.next = line;
            source.setReaderUnchecked(new StringReader(""));
            consume(out, stream);
        }
    }

    static void runCharFilter(PrintWriter out, String name, Map<String, String> p, List<String> input) {
        Map<String, String> args = new HashMap<>(p);
        if (!args.containsKey("luceneMatchVersion")) args.put("luceneMatchVersion", "LUCENE_47");
        CharFilterFactory factory;
        try {
            factory = CharFilterFactory.forName(name, args);
        } catch (Throwable t) {
            error(out, t);
            return;
        }
        for (String line : input) {
            out.print((line.isEmpty() ? "in" : "in\t" + line) + "\n");
            try {
                org.apache.lucene.analysis.CharFilter filter =
                        (org.apache.lucene.analysis.CharFilter) factory.create(new StringReader(unescape(line)));
                StringBuilder b = new StringBuilder();
                char[] chunk = new char[7];
                for (int n; (n = filter.read(chunk, 0, chunk.length)) > 0; ) b.append(chunk, 0, n);
                char[] text = b.toString().toCharArray();
                out.print("token\t" + hex(text, text.length) + "\t1\t1\t" + filter.correctOffset(0) + "\t"
                        + filter.correctOffset(text.length) + "\tcharfilter\t0\n");
                out.print("end\t0\t" + text.length + "\n");
            } catch (Throwable t) {
                error(out, t);
            }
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
            out.print((line.isEmpty() ? "in" : "in\t" + line) + "\n");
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
        // Unlike LanguageJudge, the root cause is appended (SPI wraps the
        // factory's own refusal) and the message trimmed, so that no line
        // ends in whitespace.
        String m = String.valueOf(t.getMessage());
        Throwable cause = t.getCause();
        while (cause != null && cause.getCause() != null) cause = cause.getCause();
        if (cause != null) m += " | " + cause.getClass().getName() + ": " + cause.getMessage();
        m = m.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ').trim();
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
                    String placed = "";
                    int hash = t.indexOf("##");
                    if (hash >= 0) { placed = t.substring(hash + 2); t = t.substring(0, hash); }
                    tokens.add(new String[] { unescape(t), ty, keyword ? "1" : "0", placed });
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
            type.setType(t[1].intern());
            kw.setKeyword(t[2].equals("1"));
            if (t[3].isEmpty()) {
                off.setOffset(offset, offset + t[0].length());
                offset += t[0].length() + 1;
            } else {
                String[] placed = t[3].split(",");
                int start = Integer.parseInt(placed[0]);
                int end = Integer.parseInt(placed[1]);
                off.setOffset(start, end);
                inc.setPositionIncrement(Integer.parseInt(placed[2]));
                offset = end + 1;
            }
            return true;
        }

        @Override public void end() throws IOException {
            super.end();
            int last = Math.max(0, offset - 1);
            off.setOffset(last, last);
        }
    }
}
