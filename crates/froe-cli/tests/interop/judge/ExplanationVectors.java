/*
 * Lucene's own `IndexSearcher.explain(query, doc).toString()`, the text of
 * Oak's `oak:scoreExplanation` column, as known-answer vectors.
 *
 * froe replays `explain` (QI §5.8, §6.8): `createNormalizedWeight`,
 * `ReaderUtil.subIndex`, every weight's `explain` (term, phrase exact and
 * sloppy, multi-phrase, Boolean with its coord and failure texts, constant
 * score over a query or a filter, match-all), `TFIDFSimilarity.explainScore`
 * and `Explanation.toString` with `Float.toString` values. The oracle is the
 * image's own oak-lucene jar and JVM.
 *
 * The index is the one `SearchVectors` wrote: the `index` rows of
 * `lucene-search-vectors.txt` are read back into a directory, so both
 * fixtures share one index byte for byte. The query corpus is
 * `SearchVectors.queries()` (by reflection, so the two stay one list)
 * followed by `extraQueries()` below.
 *
 * Writes one file, the second argument:
 *
 *   query    <qid>  <query.toString()>
 *   explain  <qid>  <doc>  <text>
 *
 * Every document holding a stored `:path` (the 40 rich documents, deleted
 * ones included) is explained, with every 1000th document from 500 (filler
 * documents), `maxDoc` and `Integer.MAX_VALUE` (the `HitQueue` sentinel's
 * document). The text is `explain(query, doc).toString()` with `\` as
 * `\\`, newline as `\n`, tab as `\t` and carriage return as `\r`; an
 * explain that throws prints `!<simple class name>: <message>`. The header
 * records the JVM's default locale and time zone.
 *
 * A second, single-segment index follows as `single-index <file> <hex>`
 * rows, with `single-query` and `single-explain` rows over
 * `singleQueries()` for every document, `maxDoc` and `Integer.MAX_VALUE`.
 * With one leaf the sentinel's document is the leaf's own `NO_MORE_DOCS`,
 * which an exhausted scorer reports as reached: Lucene then explains a
 * match with a stale frequency, or throws reading the norms.
 *
 * Run (see the fixture header for the exact podman line):
 *   javac -cp "$CP" -d /tmp/classes SearchVectors.java ExplanationVectors.java
 *   java -cp "/tmp/classes:$CP" ExplanationVectors \
 *       /fixtures/lucene-search-vectors.txt /out/lucene-explanation-vectors.tsv
 */
import java.io.IOException;
import java.io.PrintWriter;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardOpenOption;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.TimeZone;
import java.util.TreeMap;

import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.codecs.Codec;
import org.apache.lucene.document.Document;
import org.apache.lucene.document.Field;
import org.apache.lucene.document.FieldType;
import org.apache.lucene.document.StringField;
import org.apache.lucene.document.TextField;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexWriter;
import org.apache.lucene.index.IndexWriterConfig;
import org.apache.lucene.index.NoMergePolicy;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.BooleanClause.Occur;
import org.apache.lucene.search.BooleanQuery;
import org.apache.lucene.search.ConstantScoreQuery;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.MatchAllDocsQuery;
import org.apache.lucene.search.MultiPhraseQuery;
import org.apache.lucene.search.PhraseQuery;
import org.apache.lucene.search.PrefixQuery;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.store.Directory;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.store.IOContext;
import org.apache.lucene.store.IndexInput;
import org.apache.lucene.store.IndexOutput;
import org.apache.lucene.util.Version;

public final class ExplanationVectors {

    public static void main(String[] arguments) throws Exception {
        if (arguments.length != 2) {
            throw new IllegalArgumentException(
                "usage: ExplanationVectors <lucene-search-vectors.txt> <output file>");
        }
        Path directory = Files.createTempDirectory("explanation-index");
        readIndex(Paths.get(arguments[0]), directory);
        List<Query> queries = queries();
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Paths.get(arguments[1]),
                StandardCharsets.UTF_8));
             DirectoryReader reader = DirectoryReader.open(FSDirectory.open(directory.toFile()))) {
            header(out);
            IndexSearcher searcher = new IndexSearcher(reader);
            List<Integer> docs = new ArrayList<>();
            for (int doc = 0; doc < reader.maxDoc(); doc++) {
                if (reader.document(doc).get(":path") != null || doc % 1000 == 500) {
                    docs.add(doc);
                }
            }
            docs.add(reader.maxDoc());
            docs.add(Integer.MAX_VALUE);
            explainAll(out, "", searcher, queries, docs);
        }
        Path single = Files.createTempDirectory("explanation-single");
        writeSingle(single);
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(Paths.get(arguments[1]),
                StandardCharsets.UTF_8, StandardOpenOption.APPEND));
             DirectoryReader reader = DirectoryReader.open(FSDirectory.open(single.toFile()))) {
            dumpIndex(out, single);
            List<Integer> docs = new ArrayList<>();
            for (int doc = 0; doc <= reader.maxDoc(); doc++) {
                docs.add(doc);
            }
            docs.add(Integer.MAX_VALUE);
            explainAll(out, "single-", new IndexSearcher(reader), singleQueries(), docs);
        }
    }

    private static void explainAll(PrintWriter out, String prefix, IndexSearcher searcher,
            List<Query> queries, List<Integer> docs) {
        for (int q = 0; q < queries.size(); q++) {
            Query query = queries.get(q);
            out.println(prefix + "query\t" + q + "\t" + query);
            for (int doc : docs) {
                String text;
                try {
                    text = escape(searcher.explain(query, doc).toString());
                } catch (RuntimeException | IOException e) {
                    text = "!" + e.getClass().getSimpleName() + ": " + e.getMessage();
                }
                out.println(prefix + "explain\t" + q + "\t" + doc + "\t" + text);
            }
        }
    }

    // ------------------------------------------------- the single-leaf index

    /**
     * One segment, so a sentinel hit's `Integer.MAX_VALUE` is the leaf's
     * own `NO_MORE_DOCS` and an exhausted scorer "matches" it: `f` has
     * norms, `g` omits them, and document 5 is deleted.
     */
    private static void writeSingle(Path directory) throws IOException {
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47,
            new WhitespaceAnalyzer(Version.LUCENE_47));
        config.setCodec(Codec.forName("oakCodec"));
        config.setUseCompoundFile(true);
        config.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
        FieldType noNorms = new FieldType(TextField.TYPE_NOT_STORED);
        noNorms.setOmitNorms(true);
        noNorms.freeze();
        String[] texts = {"a b", "a a c", "b c a", "c c", "a b a b", "a d"};
        try (Directory index = FSDirectory.open(directory.toFile());
             IndexWriter writer = new IndexWriter(index, config)) {
            for (int i = 0; i < texts.length; i++) {
                Document document = new Document();
                document.add(new StringField("id", Integer.toString(i), Field.Store.YES));
                document.add(new TextField("f", texts[i], Field.Store.NO));
                document.add(new Field("g", texts[i], noNorms));
                writer.addDocument(document);
            }
            writer.commit();
            writer.deleteDocuments(new Term("id", "5"));
            writer.commit();
        }
    }

    private static void dumpIndex(PrintWriter out, Path directory) throws IOException {
        TreeMap<String, String> files = new TreeMap<>();
        try (Directory index = FSDirectory.open(directory.toFile())) {
            for (String name : index.listAll()) {
                try (IndexInput input = index.openInput(name, IOContext.READONCE)) {
                    byte[] bytes = new byte[(int) input.length()];
                    input.readBytes(bytes, 0, bytes.length);
                    files.put(name, hex(bytes));
                }
            }
        }
        for (var entry : files.entrySet()) {
            out.println("single-index\t" + entry.getKey() + "\t" + entry.getValue());
        }
    }

    /** The single-leaf corpus; Rust's `single_queries` builds the same, in order. */
    private static List<Query> singleQueries() {
        List<Query> queries = new ArrayList<>();
        queries.add(new TermQuery(new Term("f", "a")));
        queries.add(new TermQuery(new Term("f", "d")));
        queries.add(new TermQuery(new Term("g", "a")));
        TermQuery negative = new TermQuery(new Term("f", "a"));
        negative.setBoost(Float.NEGATIVE_INFINITY);
        queries.add(negative);
        PhraseQuery exact = new PhraseQuery();
        exact.add(new Term("g", "a"));
        exact.add(new Term("g", "b"));
        queries.add(exact);
        PhraseQuery sloppy = new PhraseQuery();
        sloppy.add(new Term("g", "b"));
        sloppy.add(new Term("g", "a"));
        sloppy.setSlop(2);
        queries.add(sloppy);
        PhraseQuery normed = new PhraseQuery();
        normed.add(new Term("f", "a"));
        normed.add(new Term("f", "b"));
        queries.add(normed);
        queries.add(new MatchAllDocsQuery());
        queries.add(new ConstantScoreQuery(new TermQuery(new Term("g", "c"))));
        queries.add(new PrefixQuery(new Term("g", "a")));
        BooleanQuery must = new BooleanQuery();
        must.add(new TermQuery(new Term("g", "a")), Occur.MUST);
        must.add(new TermQuery(new Term("g", "c")), Occur.SHOULD);
        queries.add(must);
        BooleanQuery not = new BooleanQuery();
        not.add(new TermQuery(new Term("g", "b")), Occur.SHOULD);
        not.add(new TermQuery(new Term("g", "c")), Occur.MUST_NOT);
        queries.add(not);
        return queries;
    }

    private static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder();
        for (byte b : bytes) {
            text.append(String.format("%02x", b));
        }
        return text.toString();
    }

    private static void header(PrintWriter out) {
        String[] lines = {
            "Lucene 4.7.2's IndexSearcher.explain(query, doc).toString() over the",
            "index of lucene-search-vectors.txt, as known-answer vectors. Generated by",
            "running the judge's ExplanationVectors class inside the pinned Sling image,",
            "against its own oak-lucene jar and JVM (linux/amd64):",
            "  podman run --rm --pull=never --network none --platform linux/amd64 \\",
            "    --user 0 --entrypoint /bin/sh \\",
            "    -v crates/froe-cli/tests/interop/judge:/judge:ro \\",
            "    -v crates/froe/tests/fixtures:/fixtures:ro -v <out>:/out \\",
            "    docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \\",
            "    -c 'CP=$(find /opt/sling/artifacts -name \"*.jar\" | tr \"\\n\" \":\"); \\",
            "        mkdir -p /tmp/classes && javac -nowarn -cp \"$CP\" -d /tmp/classes \\",
            "          /judge/SearchVectors.java /judge/ExplanationVectors.java \\",
            "        && java -cp \"/tmp/classes:$CP\" ExplanationVectors \\",
            "          /fixtures/lucene-search-vectors.txt /out/lucene-explanation-vectors.tsv'",
            "Row kinds are described at the top of ExplanationVectors.java.",
            "java.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.vm.version")
                + " " + System.getProperty("os.arch"),
            "default locale: " + Locale.getDefault() + ", time zone: " + TimeZone.getDefault().getID(),
        };
        for (String line : lines) {
            out.println("# " + line);
        }
    }

    private static void readIndex(Path vectors, Path directory) throws IOException {
        try (Directory index = FSDirectory.open(directory.toFile())) {
            for (String line : Files.readAllLines(vectors, StandardCharsets.UTF_8)) {
                if (!line.startsWith("index\t")) {
                    continue;
                }
                String[] fields = line.split("\t", -1);
                byte[] bytes = unhex(fields[2]);
                try (IndexOutput output = index.createOutput(fields[1], IOContext.DEFAULT)) {
                    output.writeBytes(bytes, bytes.length);
                }
            }
        }
    }

    @SuppressWarnings("unchecked")
    private static List<Query> queries() throws Exception {
        Method method = SearchVectors.class.getDeclaredMethod("queries");
        method.setAccessible(true);
        List<Query> queries = new ArrayList<>((List<Query>) method.invoke(null));
        queries.addAll(extraQueries());
        return queries;
    }

    private static Term term(String field, String text) {
        return new Term(field, text);
    }

    private static TermQuery termQuery(String text, float boost) {
        TermQuery query = new TermQuery(term(":fulltext", text));
        query.setBoost(boost);
        return query;
    }

    private static BooleanQuery bool(boolean disableCoord, int minShouldMatch, float boost, Object... clauses) {
        BooleanQuery query = new BooleanQuery(disableCoord);
        query.setMinimumNumberShouldMatch(minShouldMatch);
        query.setBoost(boost);
        for (int i = 0; i < clauses.length; i += 2) {
            Object clause = clauses[i + 1];
            Query sub = clause instanceof Query ? (Query) clause : termQuery((String) clause, 1f);
            query.add(sub, (Occur) clauses[i]);
        }
        return query;
    }

    /** Shapes `SearchVectors` lacks; Rust's `extra_queries` builds the same, in order. */
    private static List<Query> extraQueries() {
        List<Query> queries = new ArrayList<>();
        Occur must = Occur.MUST;
        Occur should = Occur.SHOULD;
        Occur not = Occur.MUST_NOT;
        // 34: match-all with a boost
        MatchAllDocsQuery all = new MatchAllDocsQuery();
        all.setBoost(2.5f);
        queries.add(all);
        // 35: a boosted exact phrase
        PhraseQuery boosted = new PhraseQuery();
        boosted.add(term(":fulltext", "quick"));
        boosted.add(term(":fulltext", "fox"));
        boosted.setBoost(3f);
        queries.add(boosted);
        // 36: a sloppy multi-phrase
        MultiPhraseQuery sloppy = new MultiPhraseQuery();
        sloppy.add(new Term[] {term(":fulltext", "the"), term(":fulltext", "a")});
        sloppy.add(term(":fulltext", "dog"));
        sloppy.setSlop(1);
        queries.add(sloppy);
        // 37: a required term only one leaf holds
        queries.add(bool(false, 0, 1f, must, "zebra", should, "quick"));
        // 38: a prohibited clause that matches
        queries.add(bool(false, 0, 1f, must, "the", not, "dog"));
        // 39: a prefix over the fillers, rewritten to a filter
        queries.add(new PrefixQuery(term(":fulltext", "fil")));
        // 40: match-all beside a term, coord(1/2)
        queries.add(bool(false, 0, 1f, should, new MatchAllDocsQuery(), should, "quick"));
        // 41: a constant score over a multi-term query
        ConstantScoreQuery constantPrefix = new ConstantScoreQuery(new PrefixQuery(term(":fulltext", "qu")));
        constantPrefix.setBoost(1.5f);
        queries.add(constantPrefix);
        // 42: a sloppy boosted phrase inside a boosted Boolean
        PhraseQuery lazyDog = new PhraseQuery();
        lazyDog.add(term(":fulltext", "lazy"));
        lazyDog.add(term(":fulltext", "dog"));
        lazyDog.setSlop(3);
        lazyDog.setBoost(0.5f);
        queries.add(bool(false, 0, 2f, must, lazyDog, should, "sun"));
        // 43: a term of an absent field
        queries.add(new TermQuery(term("nofield", "x")));
        // 44: a required term no leaf holds
        queries.add(bool(false, 0, 1f, must, "absent", should, "quick"));
        // 45: nested Booleans with coord at both levels
        queries.add(bool(false, 0, 1f, should, bool(false, 0, 1f, should, "fox", should, "zebu", should, "red"),
            should, "dog", should, "sleeps"));
        // 46-47: values printed in E notation, below 1e-3 and from 1e7
        queries.add(bool(false, 0, 1f, should, termQuery("quick", 1.0E-5f), should, "dog"));
        ConstantScoreQuery tiny = new ConstantScoreQuery(termQuery("lazy", 1f));
        tiny.setBoost(0.002f);
        queries.add(bool(false, 0, 1f, should, tiny, should, termQuery("fox", 1.0E7f)));
        return queries;
    }

    private static String escape(String text) {
        StringBuilder out = new StringBuilder(text.length() + 16);
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            switch (c) {
                case '\\': out.append("\\\\"); break;
                case '\n': out.append("\\n"); break;
                case '\t': out.append("\\t"); break;
                case '\r': out.append("\\r"); break;
                default: out.append(c);
            }
        }
        return out.toString();
    }

    private static byte[] unhex(String text) {
        byte[] bytes = new byte[text.length() / 2];
        for (int i = 0; i < bytes.length; i++) {
            bytes[i] = (byte) Integer.parseInt(text.substring(2 * i, 2 * i + 2), 16);
        }
        return bytes;
    }
}
