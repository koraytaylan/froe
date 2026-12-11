/*
 * Lucene's own `IndexSearcher`, as known-answer vectors: which documents a
 * search returns, in which order, with which score bits, page by page.
 *
 * froe replays `createNormalizedWeight` (rewrite, weight, normalization),
 * the per-leaf search loop, `TopScoreDocCollector` and `TopFieldCollector`
 * in and out of order, the STRING, LONG and DOUBLE comparators and
 * `searchAfter` (QI §5.1-§5.3, §5.7). Ties, missing sort values, NaN
 * scores and out-of-order Boolean collection only show up against Lucene
 * itself, so the oracle is the image's own oak-lucene jar.
 *
 * Writes one file, the path given as the only argument:
 *
 *   index    <file name>  <bytes in hex>
 *   query    <qid>        <query.toString()>
 *   sort     <sid>        <field> <STRING|LONG|DOUBLE> <asc|desc>, ...
 *   page     <qid> <sid or -> <n> <after or -> <totalHits> <hits>
 *
 * A page is `search(query, n[, sort])` when `after` is `-`, else
 * `searchAfter(after, query, n[, sort])` with the previous page's last
 * hit. Pages run n = 3, 6, 12, 24, 48 until one comes back empty; one more
 * page per unsorted query is `search(query, 100)`. Hits are `-` when there
 * are none. A hit is
 * `doc=scoreBits` and, when sorted, `/value|value...` per sort field: a
 * STRING value its bytes in hex or `null`, a LONG value in decimal, a
 * DOUBLE value its raw bits in hex. A search that throws prints
 * `!<simple class name>: <message>` as its totalHits and nothing else.
 *
 * The index (oakCodec, compound files, no merges) has three segments:
 * rich documents 0-19; 4000 filler documents with rich documents 20-29
 * among them; rich documents 30-39. Rich documents 3, 25 and 33 are
 * deleted after the last segment is written.
 *
 * Run (see the fixture header for the exact podman line):
 *   javac -cp "$CP" -d /tmp/classes SearchVectors.java
 *   java -cp "/tmp/classes:$CP" SearchVectors /out/lucene-search-vectors.txt
 */
import java.io.IOException;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.SplittableRandom;
import java.util.TreeMap;

import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.codecs.Codec;
import org.apache.lucene.document.Document;
import org.apache.lucene.document.DoubleDocValuesField;
import org.apache.lucene.document.DoubleField;
import org.apache.lucene.document.Field;
import org.apache.lucene.document.FieldType;
import org.apache.lucene.document.IntField;
import org.apache.lucene.document.LongField;
import org.apache.lucene.document.NumericDocValuesField;
import org.apache.lucene.document.SortedDocValuesField;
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
import org.apache.lucene.search.FieldDoc;
import org.apache.lucene.search.FuzzyQuery;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.MatchAllDocsQuery;
import org.apache.lucene.search.MultiPhraseQuery;
import org.apache.lucene.search.NumericRangeQuery;
import org.apache.lucene.search.PhraseQuery;
import org.apache.lucene.search.PrefixQuery;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.RegexpQuery;
import org.apache.lucene.search.ScoreDoc;
import org.apache.lucene.search.Sort;
import org.apache.lucene.search.SortField;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.search.TermRangeQuery;
import org.apache.lucene.search.TopDocs;
import org.apache.lucene.search.WildcardQuery;
import org.apache.lucene.store.Directory;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.store.IOContext;
import org.apache.lucene.store.IndexInput;
import org.apache.lucene.util.BytesRef;
import org.apache.lucene.util.Version;

public final class SearchVectors {

    private static final long SEED = 20261211L;
    private static final int RICH = 40;
    private static final int FILLER = 4000;

    private static final String[] WORDS = {
        "the", "quick", "brown", "fox", "dog", "lazy", "a", "red", "jumps", "over",
        "sleeps", "quack", "quirk", "quicker", "runs", "barks", "sun", "day",
    };
    private static final String[] TITLES = {
        "apple", "Apple", "banana", "\u00e9clair", "\ud83d\ude00smile", "zulu", "", "apple pie",
    };
    private static final long[] LONGS = {0L, -5L, 7L, 7L, Long.MIN_VALUE, 3L, Long.MAX_VALUE};
    private static final double[] DOUBLES = {0.0, -0.0, Double.NaN, -1.5, 2.25, 2.25, 1e300};

    private static PrintWriter out;
    private static IndexSearcher searcher;

    public static void main(String[] arguments) throws Exception {
        if (arguments.length != 1) {
            throw new IllegalArgumentException("usage: SearchVectors <output file>");
        }
        Path directory = Files.createTempDirectory("search-index");
        writeIndex(directory);
        try (PrintWriter writer = new PrintWriter(Files.newBufferedWriter(Paths.get(arguments[0]),
                StandardCharsets.UTF_8))) {
            out = writer;
            header();
            dumpIndex(directory);
            try (DirectoryReader reader = DirectoryReader.open(FSDirectory.open(directory.toFile()))) {
                searcher = new IndexSearcher(reader);
                List<Query> queries = queries();
                List<Sort> sorts = sorts();
                for (int s = 0; s < sorts.size(); s++) {
                    out.println("sort\t" + s + "\t" + describe(sorts.get(s)));
                }
                for (int q = 0; q < queries.size(); q++) {
                    Query query = queries.get(q);
                    out.println("query\t" + q + "\t" + query);
                    pages(q, query, -1, null);
                    page(q, query, -1, null, 100, null);
                }
                int[] sortedQueries = {0, 9, 12, 14, 19, 21};
                for (int q : sortedQueries) {
                    for (int s = 0; s < sorts.size(); s++) {
                        pages(q, queries.get(q), s, sorts.get(s));
                    }
                }
            }
        }
    }

    private static void header() {
        String[] lines = {
            "Lucene 4.7.2's IndexSearcher over a three-segment index with deletions",
            "and doc values, as known-answer vectors. Generated by running the",
            "judge's SearchVectors class inside the pinned Sling image, against its",
            "own oak-lucene jar and JVM (linux/amd64):",
            "  podman run --rm --pull=never --network none --platform linux/amd64 \\",
            "    --user 0 --entrypoint /bin/sh \\",
            "    -v crates/froe-cli/tests/interop/judge:/judge:ro -v <out>:/out \\",
            "    docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \\",
            "    -c 'CP=$(find /opt/sling/artifacts -name \"*.jar\" | tr \"\\n\" \":\"); \\",
            "        mkdir -p /tmp/classes && javac -nowarn -cp \"$CP\" -d /tmp/classes /judge/SearchVectors.java \\",
            "        && java -cp \"/tmp/classes:$CP\" SearchVectors /out/lucene-search-vectors.txt'",
            "Row kinds are described at the top of SearchVectors.java.",
            "java.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.vm.version")
                + " " + System.getProperty("os.arch"),
        };
        for (String line : lines) {
            out.println("# " + line);
        }
    }

    // ------------------------------------------------------------- the index

    private static void writeIndex(Path directory) throws IOException {
        Analyzer analyzer = new WhitespaceAnalyzer(Version.LUCENE_47);
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, analyzer);
        config.setCodec(Codec.forName("oakCodec"));
        config.setUseCompoundFile(true);
        config.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
        FieldType noNorms = new FieldType(TextField.TYPE_NOT_STORED);
        noNorms.setOmitNorms(true);
        noNorms.freeze();
        SplittableRandom random = new SplittableRandom(SEED);
        try (Directory index = FSDirectory.open(directory.toFile());
             IndexWriter writer = new IndexWriter(index, config)) {
            for (int i = 0; i < 20; i++) {
                writer.addDocument(rich(i, random, noNorms));
            }
            writer.commit();
            int next = 20;
            for (int f = 0; f < FILLER; f++) {
                if (f % 400 == 7 && next < 30) {
                    writer.addDocument(rich(next++, random, noNorms));
                }
                Document filler = new Document();
                filler.add(new TextField(":fulltext", "filler", Field.Store.NO));
                writer.addDocument(filler);
            }
            while (next < 30) {
                writer.addDocument(rich(next++, random, noNorms));
            }
            writer.commit();
            for (int i = 30; i < RICH; i++) {
                writer.addDocument(rich(i, random, noNorms));
            }
            writer.commit();
            for (int deleted : new int[] {3, 25, 33}) {
                writer.deleteDocuments(new Term(":path", "/content/d" + deleted));
            }
            writer.commit();
        }
    }

    private static Document rich(int i, SplittableRandom random, FieldType noNorms) {
        StringBuilder text = new StringBuilder();
        int length = random.nextInt(1, 13);
        for (int w = 0; w < length; w++) {
            text.append(w == 0 ? "" : " ").append(WORDS[random.nextInt(0, WORDS.length)]);
        }
        // A few terms in very few documents, for the auto rewrite's term list.
        if (i == 5) {
            text.append(" zebra");
        }
        if (i == 22) {
            text.append(" zebu");
        }
        if (i == 36) {
            text.append(" zebrafish");
        }
        Document document = new Document();
        document.add(new StringField(":path", "/content/d" + i, Field.Store.YES));
        Field fulltext = new TextField(":fulltext", text.toString(), Field.Store.NO);
        if (i % 9 == 4) {
            fulltext.setBoost(i % 2 == 0 ? 2.5f : 0.3f);
        }
        document.add(fulltext);
        document.add(new Field("full:title", text.toString(), noNorms));
        if (random.nextInt(0, 5) != 0) {
            document.add(new SortedDocValuesField(":dvtitle",
                new BytesRef(TITLES[random.nextInt(0, TITLES.length)])));
        }
        if (random.nextInt(0, 5) != 0) {
            document.add(new NumericDocValuesField(":dvlong", LONGS[random.nextInt(0, LONGS.length)]));
        }
        if (random.nextInt(0, 5) != 0) {
            document.add(new DoubleDocValuesField(":dvdouble", DOUBLES[random.nextInt(0, DOUBLES.length)]));
        }
        document.add(new LongField("num", (long) random.nextInt(-50, 50) * 1_000_003L, Field.Store.NO));
        document.add(new IntField("inum", random.nextInt(0, 10), Field.Store.NO));
        document.add(new DoubleField("dnum", random.nextDouble(-10.0, 10.0), Field.Store.NO));
        return document;
    }

    private static void dumpIndex(Path directory) throws IOException {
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
            out.println("index\t" + entry.getKey() + "\t" + entry.getValue());
        }
    }

    // ------------------------------------------------------------ the search

    private static void pages(int qid, Query query, int sid, Sort sort) {
        ScoreDoc after = null;
        for (int n = 3; n <= 48; n *= 2) {
            ScoreDoc[] hits = page(qid, query, sid, sort, n, after);
            if (hits == null || hits.length == 0) {
                return;
            }
            after = hits[hits.length - 1];
        }
    }

    private static ScoreDoc[] page(int qid, Query query, int sid, Sort sort, int n, ScoreDoc after) {
        StringBuilder row = new StringBuilder("page\t").append(qid).append('\t')
            .append(sid < 0 ? "-" : Integer.toString(sid)).append('\t').append(n).append('\t')
            .append(after == null ? "-" : hit(after)).append('\t');
        TopDocs docs;
        try {
            if (sort == null) {
                docs = after == null ? searcher.search(query, n) : searcher.searchAfter(after, query, n);
            } else {
                docs = after == null ? searcher.search(query, n, sort) : searcher.searchAfter(after, query, n, sort);
            }
        } catch (RuntimeException | IOException e) {
            out.println(row.append('!').append(e.getClass().getSimpleName()).append(": ").append(e.getMessage()));
            return null;
        }
        row.append(docs.totalHits).append('\t');
        for (int i = 0; i < docs.scoreDocs.length; i++) {
            row.append(i == 0 ? "" : ",").append(hit(docs.scoreDocs[i]));
        }
        if (docs.scoreDocs.length == 0) {
            row.append('-');
        }
        out.println(row);
        return docs.scoreDocs;
    }

    private static String hit(ScoreDoc hit) {
        StringBuilder text = new StringBuilder().append(hit.doc).append('=')
            .append(String.format("%08x", Float.floatToRawIntBits(hit.score)));
        if (hit instanceof FieldDoc) {
            Object[] fields = ((FieldDoc) hit).fields;
            for (int i = 0; i < fields.length; i++) {
                text.append(i == 0 ? '/' : '|');
                Object value = fields[i];
                if (value == null) {
                    text.append("null");
                } else if (value instanceof BytesRef) {
                    BytesRef bytes = (BytesRef) value;
                    byte[] copy = new byte[bytes.length];
                    System.arraycopy(bytes.bytes, bytes.offset, copy, 0, bytes.length);
                    text.append(hex(copy));
                } else if (value instanceof Long) {
                    text.append(value);
                } else if (value instanceof Double) {
                    text.append(String.format("%016x", Double.doubleToRawLongBits((Double) value)));
                } else {
                    throw new IllegalStateException("sort value " + value.getClass());
                }
            }
        }
        return text.toString();
    }

    private static String describe(Sort sort) {
        StringBuilder text = new StringBuilder();
        SortField[] fields = sort.getSort();
        for (int i = 0; i < fields.length; i++) {
            text.append(i == 0 ? "" : ", ").append(fields[i].getField()).append(' ')
                .append(fields[i].getType()).append(' ').append(fields[i].getReverse() ? "desc" : "asc");
        }
        return text.toString();
    }

    private static List<Sort> sorts() {
        List<Sort> sorts = new ArrayList<>();
        sorts.add(new Sort(new SortField(":dvtitle", SortField.Type.STRING, false)));
        sorts.add(new Sort(new SortField(":dvtitle", SortField.Type.STRING, true)));
        sorts.add(new Sort(new SortField(":dvlong", SortField.Type.LONG, false)));
        sorts.add(new Sort(new SortField(":dvlong", SortField.Type.LONG, true)));
        sorts.add(new Sort(new SortField(":dvdouble", SortField.Type.DOUBLE, false)));
        sorts.add(new Sort(new SortField(":dvdouble", SortField.Type.DOUBLE, true)));
        sorts.add(new Sort(new SortField(":dvtitle", SortField.Type.STRING, false),
            new SortField(":dvlong", SortField.Type.LONG, true)));
        sorts.add(new Sort(new SortField(":dvdouble", SortField.Type.DOUBLE, true),
            new SortField(":dvtitle", SortField.Type.STRING, true),
            new SortField(":dvlong", SortField.Type.LONG, false)));
        sorts.add(new Sort(new SortField(":dvnone", SortField.Type.STRING, false)));
        sorts.add(new Sort(new SortField(":dvnone", SortField.Type.LONG, true)));
        sorts.add(new Sort(new SortField(":dvtitle", SortField.Type.LONG, false)));
        sorts.add(new Sort(new SortField(":dvlong", SortField.Type.STRING, false)));
        sorts.add(new Sort(new SortField(":dvlong", SortField.Type.DOUBLE, false)));
        return sorts;
    }

    private static Term term(String field, String text) {
        return new Term(field, text);
    }

    private static TermQuery termQuery(String text, float boost) {
        TermQuery query = new TermQuery(term(":fulltext", text));
        query.setBoost(boost);
        return query;
    }

    private static PhraseQuery phrase(int slop, String... words) {
        PhraseQuery query = new PhraseQuery();
        query.setSlop(slop);
        for (String word : words) {
            query.add(term(":fulltext", word));
        }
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

    /** The corpus; Rust's `search_vectors::queries` builds the same, in order. */
    private static List<Query> queries() {
        List<Query> queries = new ArrayList<>();
        Occur must = Occur.MUST;
        Occur should = Occur.SHOULD;
        Occur not = Occur.MUST_NOT;
        // 0-3: terms
        queries.add(termQuery("quick", 1f));
        queries.add(termQuery("fox", 2.5f));
        queries.add(new TermQuery(term("full:title", "dog")));
        queries.add(termQuery("absent", 1f));
        // 4-8: phrases
        queries.add(phrase(0, "quick", "fox"));
        queries.add(phrase(2, "the", "dog"));
        queries.add(phrase(0, "lazy"));
        MultiPhraseQuery multi = new MultiPhraseQuery();
        multi.add(new Term[] {term(":fulltext", "the"), term(":fulltext", "a")});
        multi.add(term(":fulltext", "dog"));
        queries.add(multi);
        MultiPhraseQuery single = new MultiPhraseQuery();
        single.add(new Term[] {term(":fulltext", "quack"), term(":fulltext", "quirk")});
        queries.add(single);
        // 9-10: match all
        queries.add(new MatchAllDocsQuery());
        queries.add(bool(false, 0, 1f, should, new MatchAllDocsQuery(), not, "fox"));
        // 11-20: Booleans
        queries.add(bool(false, 0, 1f, must, "quick", must, "fox"));
        queries.add(bool(false, 0, 1f, should, "quick", should, "fox", should, "dog"));
        queries.add(bool(true, 0, 1f, should, "quick", should, "lazy", should, "sun"));
        queries.add(bool(false, 0, 1f, must, "the", should, "brown", should, "lazy"));
        queries.add(bool(false, 0, 1f, should, "fox", not, "quick"));
        queries.add(bool(false, 2, 1f, should, "quick", should, "fox", should, "dog", should, "red"));
        queries.add(bool(false, 0, 1.9f, must, "the",
            must, bool(false, 0, 0.7f, should, "quick", should, "brown"), should, "dog"));
        queries.add(bool(false, 0, 3f, should, "dog"));
        queries.add(bool(false, 0, 1f, should, "filler", should, "quick"));
        queries.add(bool(false, 0, 1f, should, termQuery("quick", -2f), should, "dog"));
        // 21-29: multi-term
        queries.add(new PrefixQuery(term(":fulltext", "qu")));
        queries.add(new PrefixQuery(term(":fulltext", "zeb")));
        queries.add(bool(false, 0, 1f, must, new PrefixQuery(term(":fulltext", "zeb")), must, "the"));
        queries.add(new WildcardQuery(term(":fulltext", "?u*k")));
        queries.add(new RegexpQuery(term(":fulltext", "(qu|d)[a-z]+")));
        queries.add(new FuzzyQuery(term(":fulltext", "quick")));
        queries.add(new TermRangeQuery(":fulltext", new BytesRef("dog"), new BytesRef("lazy"), true, false));
        queries.add(NumericRangeQuery.newLongRange("num", -20_000_000L, 20_000_000L, true, true));
        queries.add(bool(false, 0, 1f,
            should, NumericRangeQuery.newIntRange("inum", 2, 5, false, true),
            should, NumericRangeQuery.newDoubleRange("dnum", -1.0, null, true, false),
            should, "quick"));
        // 30-33: constant scores and odd boosts
        ConstantScoreQuery constant = new ConstantScoreQuery(termQuery("dog", 1f));
        constant.setBoost(3f);
        queries.add(constant);
        ConstantScoreQuery boolConstant = new ConstantScoreQuery(
            bool(false, 0, 1f, should, "lazy", should, "red"));
        boolConstant.setBoost(0.5f);
        queries.add(boolConstant);
        queries.add(bool(false, 0, 1f, should, termQuery("quick", Float.POSITIVE_INFINITY), should, "dog"));
        queries.add(bool(false, 0, 1f, must, termQuery("brown", Float.MAX_VALUE), should, "fox"));
        return queries;
    }

    private static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder();
        for (byte b : bytes) {
            text.append(String.format("%02x", b));
        }
        return text.toString();
    }
}
