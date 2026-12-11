/*
 * Lucene's own scoring arithmetic, as known-answer vectors.
 *
 * froe replays `DefaultSimilarity`, the normalization `IndexSearcher`
 * performs in `createNormalizedWeight`, and the sums and coord products the
 * Boolean scorers form, in Java's float and double order. A port that is
 * off by one bit in one of them still ranks almost every document the same
 * way, so no self-consistent test can catch it: the oracle is Lucene itself,
 * run inside the image over fixed and seeded inputs.
 *
 * Prints `<kind>\t<input>\t<expected>` on standard output, one case per
 * line; every float is its raw bits as eight lower-case hex digits. Writes
 * the small index the `search` rows score, file by file as hex, to the path
 * given as the only argument.
 *
 * Formula rows (froe's similarity module replays them all):
 *
 *   idf              docFreq,maxDoc                  idf
 *   idf-digest       maxDoc bound                    CRC-32 of every idf(df, n), 0 <= df <= n <= bound
 *   phrase-idf       maxDoc;df,df,...                the summed idf
 *   tf               freq                            tf
 *   sloppy-freq      distance                        sloppyFreq
 *   length-norm      boost,length,numOverlap         lengthNorm,norm byte
 *   decode-norm      norm byte                       decodeNormValue
 *   encode-norm      float                           norm byte
 *   query-norm       sumOfSquaredWeights             queryNorm
 *   sim-coord        overlap,maxOverlap              DefaultSimilarity.coord
 *   coord            overlap,maxOverlap              BooleanWeight.coord
 *   idf-weight       boost;maxDoc;df,...;norm,tlb    valueForNormalization,value
 *   sim-score        value,freq,norm byte or -       TFIDFSimScorer.score
 *   normalized       sumOfSquaredWeights             the norm createNormalizedWeight passes down
 *   boolean-norm     tree                            v;norm;each leaf's topLevelBoost
 *   constant         boost                           ConstantScoreQuery's score
 *
 * Scorer rows (replayed by the Boolean and search tasks):
 *
 *   boolean          mode;disableCoord;clauses       doc=score,... in collection order
 *   search           query                           doc=score,... in rank order
 *
 * A `search` row's query is its `toString()`, prefixed `coord-disabled `
 * when it is a BooleanQuery built with `disableCoord`; its hits are
 * `IndexSearcher.search(query, 100)`'s, global document ids.
 */
import java.io.IOException;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.SplittableRandom;
import java.util.TreeMap;
import java.util.zip.CRC32;

import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.codecs.Codec;
import org.apache.lucene.document.Document;
import org.apache.lucene.document.Field;
import org.apache.lucene.document.FieldType;
import org.apache.lucene.document.StringField;
import org.apache.lucene.document.TextField;
import org.apache.lucene.index.AtomicReaderContext;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.FieldInvertState;
import org.apache.lucene.index.IndexWriter;
import org.apache.lucene.index.IndexWriterConfig;
import org.apache.lucene.index.NoMergePolicy;
import org.apache.lucene.index.NumericDocValues;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.BooleanClause.Occur;
import org.apache.lucene.search.BooleanQuery;
import org.apache.lucene.search.CollectionStatistics;
import org.apache.lucene.search.Collector;
import org.apache.lucene.search.ConstantScoreQuery;
import org.apache.lucene.search.Explanation;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.MatchAllDocsQuery;
import org.apache.lucene.search.PhraseQuery;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.ScoreDoc;
import org.apache.lucene.search.Scorer;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.search.TermStatistics;
import org.apache.lucene.search.Weight;
import org.apache.lucene.search.similarities.DefaultSimilarity;
import org.apache.lucene.search.similarities.Similarity;
import org.apache.lucene.store.Directory;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.store.IOContext;
import org.apache.lucene.store.IndexInput;
import org.apache.lucene.util.Bits;
import org.apache.lucene.util.BytesRef;
import org.apache.lucene.util.SmallFloat;
import org.apache.lucene.util.Version;

public final class ScoringVectors {

    private static final DefaultSimilarity SIMILARITY = new DefaultSimilarity();
    private static final long SEED = 20261211L;

    private static IndexSearcher searcher;
    private static DirectoryReader reader;

    public static void main(String[] arguments) throws Exception {
        if (arguments.length != 1) {
            throw new IllegalArgumentException("usage: ScoringVectors <index output file>");
        }
        Path directory = Files.createTempDirectory("scoring-index");
        writeIndex(directory, Paths.get(arguments[0]));
        reader = DirectoryReader.open(FSDirectory.open(directory.toFile()));
        searcher = new IndexSearcher(reader);

        header();
        idf();
        idfDigest(1024);
        phraseIdf();
        tf();
        sloppyFreq();
        lengthNorm();
        norms();
        queryNorm();
        coord();
        idfWeight();
        simScore();
        normalized();
        booleanNorm();
        constant();
        booleans();
        search();
        reader.close();
    }

    // ---------------------------------------------------------------- output

    private static String bits(float value) {
        return String.format("%08x", Float.floatToRawIntBits(value));
    }

    private static float floatOf(String hex) {
        return Float.intBitsToFloat(Integer.parseUnsignedInt(hex, 16));
    }

    /** One row; an empty expected column (no hits) is written `-`. */
    private static void emit(String kind, String input, String expected) {
        System.out.println(kind + "\t" + input + "\t" + (expected.isEmpty() ? "-" : expected));
    }

    private static void header() {
        String[] lines = {
            "Lucene 4.7.2's own scoring arithmetic, as known-answer vectors.",
            "",
            "Generated by running the judge's ScoringVectors class inside the pinned",
            "Sling image, against its own oak-lucene jar and JVM (linux/amd64):",
            "",
            "  podman run --rm --pull=never --network none --platform linux/amd64 \\",
            "    --user 0 --entrypoint /bin/sh \\",
            "    -v crates/froe-cli/tests/interop/judge:/judge:ro -v <out>:/out \\",
            "    docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \\",
            "    -c 'CP=$(find /opt/sling/artifacts -name \"*.jar\" | tr \"\\n\" \":\"); \\",
            "        mkdir -p /tmp/classes && javac -nowarn -cp \"$CP\" -d /tmp/classes /judge/ScoringVectors.java \\",
            "        && java -cp \"/tmp/classes:$CP\" ScoringVectors /out/lucene-scoring-index.txt'",
            "",
            "stdout redirected here; the index goes to lucene-scoring-index.txt.",
            "Columns: <kind>\\t<input>\\t<expected>, every float as its raw bits in",
            "hex. The row kinds and their inputs are described at the top of",
            "ScoringVectors.java. Seeded rows use java.util.SplittableRandom(" + SEED + " + k).",
            "java.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.runtime.version")
                + " " + System.getProperty("os.arch"),
        };
        for (String line : lines) {
            System.out.println(line.isEmpty() ? "#" : "# " + line);
        }
    }

    // -------------------------------------------------------------- formulas

    /**
     * Hard cases of `(float)(Math.log(x) + 1.0)`: pairs whose float idf
     * changes if `Math.log` is off by one unit in the last place, so they
     * test the JVM's logarithm itself. froe's search found none with
     * `maxDoc <= 30000` (every docFreq) and this one in 2 * 10^8 random
     * pairs below 2^31.
     */
    private static final long[][] IDF_HARD = {
        {5692321L, 41442003L},
    };

    private static void idf() {
        List<long[]> cases = new ArrayList<>();
        long[] maxDocs = {0, 1, 2, 3, 7, 10, 100, 1000, 65535, 65536, 1000000, 16777216, 16777217,
            Integer.MAX_VALUE - 1L, Integer.MAX_VALUE, 1L << 40, Long.MAX_VALUE};
        for (long maxDoc : maxDocs) {
            for (long docFreq : new long[] {0, 1, 2, 3, maxDoc / 3, maxDoc / 2, maxDoc - 1, maxDoc,
                    maxDoc + 1, 2 * maxDoc + 1}) {
                if (docFreq >= 0) {
                    cases.add(new long[] {docFreq, maxDoc});
                }
            }
        }
        cases.add(new long[] {Long.MAX_VALUE, 5});
        cases.add(new long[] {-1, 5});
        cases.add(new long[] {-2, 5});
        cases.addAll(Arrays.asList(IDF_HARD));
        SplittableRandom random = new SplittableRandom(SEED);
        for (int i = 0; i < 4000; i++) {
            // log-uniform maxDoc up to 2^31 - 1, docFreq uniform or log-uniform below it
            long maxDoc = (long) Math.floor(Math.pow(2.0, random.nextDouble(0.0, 31.0)));
            long docFreq = (i % 2 == 0)
                ? random.nextLong(0, maxDoc + 1)
                : Math.min(maxDoc, (long) Math.floor(Math.pow(2.0, random.nextDouble(0.0, 31.0))) - 1);
            cases.add(new long[] {docFreq, maxDoc});
        }
        for (long[] c : cases) {
            emit("idf", c[0] + "," + c[1], bits(SIMILARITY.idf(c[0], c[1])));
        }
    }

    private static void idfDigest(int bound) {
        CRC32 crc = new CRC32();
        byte[] word = new byte[4];
        for (long maxDoc = 0; maxDoc <= bound; maxDoc++) {
            for (long docFreq = 0; docFreq <= maxDoc; docFreq++) {
                int value = Float.floatToRawIntBits(SIMILARITY.idf(docFreq, maxDoc));
                word[0] = (byte) (value >>> 24);
                word[1] = (byte) (value >>> 16);
                word[2] = (byte) (value >>> 8);
                word[3] = (byte) value;
                crc.update(word, 0, 4);
            }
        }
        emit("idf-digest", Integer.toString(bound), String.format("%08x", crc.getValue()));
    }

    private static void phraseIdf() {
        SplittableRandom random = new SplittableRandom(SEED + 1);
        List<String> inputs = new ArrayList<>(List.of("10;1,1", "10;0,10", "1000;3,7,999", "5;6,7",
            "2147483647;1,2,3,4,5,6,7,8"));
        for (int i = 0; i < 300; i++) {
            long maxDoc = (long) Math.floor(Math.pow(2.0, random.nextDouble(0.0, 31.0)));
            int terms = random.nextInt(2, 7);
            StringBuilder input = new StringBuilder().append(maxDoc).append(';');
            for (int t = 0; t < terms; t++) {
                input.append(t == 0 ? "" : ",").append(random.nextLong(0, maxDoc + 1));
            }
            inputs.add(input.toString());
        }
        for (String input : inputs) {
            String[] parts = input.split(";");
            long maxDoc = Long.parseLong(parts[0]);
            String[] dfs = parts[1].split(",");
            TermStatistics[] statistics = new TermStatistics[dfs.length];
            for (int t = 0; t < dfs.length; t++) {
                statistics[t] = new TermStatistics(new BytesRef("t" + t), Long.parseLong(dfs[t]), -1);
            }
            CollectionStatistics collection = new CollectionStatistics("f", maxDoc, -1, -1, -1);
            emit("phrase-idf", input, bits(SIMILARITY.idfExplain(collection, statistics).getValue()));
        }
    }

    private static void tf() {
        List<Float> freqs = new ArrayList<>();
        for (int i = 0; i <= 300; i++) {
            freqs.add((float) i);
        }
        for (float f : new float[] {1000f, 65536f, 16777215f, 16777216f, 2.1474836E9f, Float.MAX_VALUE,
                Float.MIN_VALUE, 0.5f, 1.5f, 1f / 3f, 0.33333334f + 0.25f, -0f, -1f, Float.POSITIVE_INFINITY,
                Float.NaN}) {
            freqs.add(f);
        }
        SplittableRandom random = new SplittableRandom(SEED + 2);
        for (int i = 0; i < 500; i++) {
            // sloppy-phrase frequencies: sums of 1/(d+1) in float
            float sum = 0f;
            int matches = random.nextInt(1, 12);
            for (int m = 0; m < matches; m++) {
                sum += SIMILARITY.sloppyFreq(random.nextInt(0, 9));
            }
            freqs.add(sum);
        }
        for (float f : freqs) {
            emit("tf", bits(f), bits(SIMILARITY.tf(f)));
        }
    }

    private static void sloppyFreq() {
        List<Integer> distances = new ArrayList<>();
        for (int d = -3; d <= 200; d++) {
            distances.add(d);
        }
        distances.addAll(List.of(1000, 16777215, 16777216, Integer.MAX_VALUE, Integer.MIN_VALUE));
        for (int d : distances) {
            emit("sloppy-freq", Integer.toString(d), bits(SIMILARITY.sloppyFreq(d)));
        }
    }

    private static void lengthNorm() {
        List<long[]> cases = new ArrayList<>();
        float[] boosts = {1f, 0f, 0.5f, 2f, 2.5f, 1.3f, 100f, -1f, Float.MAX_VALUE};
        int[] lengths = {0, 1, 2, 3, 4, 5, 9, 10, 16, 17, 100, 1000, 3081530, Integer.MAX_VALUE};
        for (float boost : boosts) {
            for (int length : lengths) {
                for (int overlap : new int[] {0, 1, length}) {
                    cases.add(new long[] {Float.floatToRawIntBits(boost), length, overlap});
                }
            }
        }
        for (long[] c : cases) {
            float boost = Float.intBitsToFloat((int) c[0]);
            FieldInvertState state = new FieldInvertState("f", 0, (int) c[1], (int) c[2], 0, boost);
            float norm = SIMILARITY.lengthNorm(state);
            emit("length-norm", bits(boost) + "," + c[1] + "," + c[2],
                bits(norm) + "," + String.format("%02x", SIMILARITY.encodeNormValue(norm) & 0xff));
        }
    }

    private static void norms() {
        for (int b = 0; b < 256; b++) {
            emit("decode-norm", Integer.toString(b), bits(SIMILARITY.decodeNormValue(b)));
        }
        // decodeNormValue masks: a sign-extended byte decodes like its low eight bits
        emit("decode-norm", "-1", bits(SIMILARITY.decodeNormValue(-1L)));
        emit("decode-norm", "256", bits(SIMILARITY.decodeNormValue(256L)));
        List<Float> values = new ArrayList<>(List.of(0f, -0f, 1f, -1f, Float.MIN_VALUE, Float.MAX_VALUE,
            Float.POSITIVE_INFINITY, Float.NEGATIVE_INFINITY, 5.820766E-10f, 5.8207661E-10f, 7.5161928E9f,
            7.5161929E9f, 0.5f, 0.70710677f, 0.57735026f, 1e-20f, 1e20f));
        for (int b = 1; b < 256; b++) {
            float decoded = SmallFloat.byte315ToFloat((byte) b);
            values.add(decoded);
            values.add(Math.nextUp(decoded));
            values.add(Math.nextDown(decoded));
        }
        for (float v : values) {
            emit("encode-norm", bits(v), String.format("%02x", SIMILARITY.encodeNormValue(v) & 0xff));
        }
    }

    private static void queryNorm() {
        List<Float> values = new ArrayList<>(List.of(0f, -0f, 1f, 2f, 4f, 0.25f, 3f, Float.MIN_VALUE,
            Float.MAX_VALUE, Float.POSITIVE_INFINITY, Float.NaN, -1f, 1e-30f, 1e30f));
        SplittableRandom random = new SplittableRandom(SEED + 3);
        for (int i = 0; i < 1000; i++) {
            values.add((float) Math.pow(10.0, random.nextDouble(-6.0, 6.0)));
        }
        for (float v : values) {
            emit("query-norm", bits(v), bits(SIMILARITY.queryNorm(v)));
        }
    }

    /** Reaches `BooleanWeight.coord`, a protected inner class's method. */
    private static final class CoordQuery extends BooleanQuery {
        float coord(int overlap, int maxOverlap) throws IOException {
            return new BooleanWeight(searcher, false).coord(overlap, maxOverlap);
        }
    }

    private static void coord() throws IOException {
        CoordQuery query = new CoordQuery();
        List<int[]> cases = new ArrayList<>();
        for (int max = 0; max <= 40; max++) {
            for (int overlap = 0; overlap <= max; overlap++) {
                cases.add(new int[] {overlap, max});
            }
        }
        cases.add(new int[] {3, 0});
        cases.add(new int[] {0, 1});
        cases.add(new int[] {16777217, 16777219});
        cases.add(new int[] {Integer.MAX_VALUE, Integer.MAX_VALUE});
        for (int[] c : cases) {
            emit("sim-coord", c[0] + "," + c[1], bits(SIMILARITY.coord(c[0], c[1])));
            emit("coord", c[0] + "," + c[1], bits(query.coord(c[0], c[1])));
        }
    }

    /** A leaf without the field `absent`: `TFIDFSimScorer` sees no norms. */
    private static AtomicReaderContext leaf() {
        return reader.leaves().get(0);
    }

    private static float weightValue(Similarity.SimWeight weight) throws IOException {
        // tf(1) is exactly 1, and no norms: the score is the weight's value
        return SIMILARITY.simScorer(weight, leaf()).score(0, 1f);
    }

    private static void idfWeight() throws IOException {
        SplittableRandom random = new SplittableRandom(SEED + 4);
        List<String> inputs = new ArrayList<>(List.of(
            "3f800000;10;3;3f800000,3f800000", "40200000;10;3;3f800000,3f800000",
            "3f800000;10;3,4;3f800000,3f800000", "00000000;10;3;7f800000,3f800000"));
        for (int i = 0; i < 1000; i++) {
            long maxDoc = (long) Math.floor(Math.pow(2.0, random.nextDouble(0.0, 31.0)));
            int terms = (i % 3 == 0) ? random.nextInt(2, 5) : 1;
            StringBuilder dfs = new StringBuilder();
            for (int t = 0; t < terms; t++) {
                dfs.append(t == 0 ? "" : ",").append(random.nextLong(0, maxDoc + 1));
            }
            float boost = (i % 4 == 0) ? 1f : (float) Math.pow(10.0, random.nextDouble(-2.0, 2.0));
            float norm = (float) Math.pow(10.0, random.nextDouble(-3.0, 1.0));
            float tlb = (i % 5 == 0) ? 1f : (float) Math.pow(10.0, random.nextDouble(-2.0, 2.0));
            inputs.add(bits(boost) + ";" + maxDoc + ";" + dfs + ";" + bits(norm) + "," + bits(tlb));
        }
        for (String input : inputs) {
            String[] parts = input.split(";");
            float boost = floatOf(parts[0]);
            long maxDoc = Long.parseLong(parts[1]);
            String[] dfs = parts[2].split(",");
            String[] normalization = parts[3].split(",");
            TermStatistics[] statistics = new TermStatistics[dfs.length];
            for (int t = 0; t < dfs.length; t++) {
                statistics[t] = new TermStatistics(new BytesRef("t" + t), Long.parseLong(dfs[t]), -1);
            }
            Similarity.SimWeight weight = SIMILARITY.computeWeight(boost,
                new CollectionStatistics("absent", maxDoc, -1, -1, -1), statistics);
            float v = weight.getValueForNormalization();
            weight.normalize(floatOf(normalization[0]), floatOf(normalization[1]));
            emit("idf-weight", input, bits(v) + "," + bits(weightValue(weight)));
        }
    }

    private static void simScore() throws IOException {
        SplittableRandom random = new SplittableRandom(SEED + 5);
        for (AtomicReaderContext context : reader.leaves()) {
            NumericDocValues norms = context.reader().getNormValues(":fulltext");
            for (int doc = 0; doc < context.reader().maxDoc(); doc++) {
                for (int k = 0; k < 4; k++) {
                    float boost = (float) Math.pow(10.0, random.nextDouble(-2.0, 2.0));
                    long docFreq = random.nextLong(0, 1001);
                    float norm = (float) Math.pow(10.0, random.nextDouble(-3.0, 1.0));
                    // the same weight twice: over a field the leaf lacks, for its
                    // value, and over :fulltext, for the scores with norms
                    Similarity.SimWeight bare = SIMILARITY.computeWeight(boost,
                        new CollectionStatistics("absent", 1000, -1, -1, -1),
                        new TermStatistics(new BytesRef("x"), docFreq, -1));
                    Similarity.SimWeight weight = SIMILARITY.computeWeight(boost,
                        new CollectionStatistics(":fulltext", 1000, -1, -1, -1),
                        new TermStatistics(new BytesRef("x"), docFreq, -1));
                    bare.normalize(norm, 1f);
                    weight.normalize(norm, 1f);
                    float value = weightValue(bare);
                    float freq = (k == 3) ? SIMILARITY.sloppyFreq(random.nextInt(0, 5)) + 1f
                        : random.nextInt(0, 40);
                    float score = SIMILARITY.simScorer(weight, context).score(doc, freq);
                    emit("sim-score", bits(value) + "," + bits(freq) + ","
                        + String.format("%02x", norms.get(doc) & 0xff), bits(score));
                }
            }
        }
    }

    // -------------------------------------------------- fixed-score queries

    /** A query whose weight value, matches and per-document scores are given. */
    private static final class FixedQuery extends Query {
        final float value;
        final long cost;
        final int[] docs;
        final float[] scores;
        float receivedNorm = Float.NaN;
        float receivedBoost = Float.NaN;

        FixedQuery(float value, long cost, int[] docs, float[] scores) {
            this.value = value;
            this.cost = cost;
            this.docs = docs;
            this.scores = scores;
        }

        @Override
        public String toString(String field) {
            StringBuilder text = new StringBuilder().append(bits(value)).append('/').append(cost);
            for (int i = 0; i < docs.length; i++) {
                text.append(i == 0 ? "/" : "|").append(docs[i]).append('=').append(bits(scores[i]));
            }
            return text.toString();
        }

        @Override
        public boolean equals(Object other) {
            return this == other;
        }

        @Override
        public int hashCode() {
            return System.identityHashCode(this);
        }

        @Override
        public Weight createWeight(IndexSearcher searcher) {
            return new Weight() {
                @Override
                public Explanation explain(AtomicReaderContext context, int doc) {
                    throw new UnsupportedOperationException();
                }

                @Override
                public Query getQuery() {
                    return FixedQuery.this;
                }

                @Override
                public float getValueForNormalization() {
                    return value;
                }

                @Override
                public void normalize(float norm, float topLevelBoost) {
                    receivedNorm = norm;
                    receivedBoost = topLevelBoost;
                }

                @Override
                public Scorer scorer(AtomicReaderContext context, boolean inOrder, boolean top, Bits accept) {
                    return context.docBase == 0 ? new FixedScorer(this) : null;
                }
            };
        }

        private final class FixedScorer extends Scorer {
            int at = -1;

            FixedScorer(Weight weight) {
                super(weight);
            }

            @Override
            public float score() {
                return scores[at];
            }

            @Override
            public int freq() {
                return 1;
            }

            @Override
            public int docID() {
                return at < 0 ? -1 : at >= docs.length ? NO_MORE_DOCS : docs[at];
            }

            @Override
            public int nextDoc() {
                at++;
                return docID();
            }

            @Override
            public int advance(int target) {
                int doc;
                while ((doc = nextDoc()) < target) {
                    // linear: the lists are short
                }
                return doc;
            }

            @Override
            public long cost() {
                return cost;
            }
        }
    }

    private static void normalized() throws IOException {
        float[] values = {0f, -0f, 1f, 4f, 0.01f, 3f, 7.5f, Float.MIN_VALUE, Float.MAX_VALUE,
            Float.POSITIVE_INFINITY, Float.NaN, -1f, 1e-40f};
        for (float v : values) {
            FixedQuery query = new FixedQuery(v, 1, new int[0], new float[0]);
            searcher.createNormalizedWeight(query);
            emit("normalized", bits(v), bits(query.receivedNorm));
        }
    }

    /**
     * `top-boost;occur:value,...;sub-boost;occur:value,...`: a BooleanQuery
     * whose clauses are fixed queries, the last of them a nested BooleanQuery
     * of fixed queries. Every level has at least two clauses, so no rewrite
     * unwraps it.
     */
    private static void booleanNorm() throws IOException {
        SplittableRandom random = new SplittableRandom(SEED + 6);
        String[] occurs = {"+", "-", "?"};
        for (int i = 0; i < 300; i++) {
            BooleanQuery top = new BooleanQuery();
            BooleanQuery sub = new BooleanQuery();
            float topBoost = (i % 3 == 0) ? 1f : (float) Math.pow(10.0, random.nextDouble(-1.0, 1.0));
            float subBoost = (i % 4 == 0) ? 1f : (float) Math.pow(10.0, random.nextDouble(-1.0, 1.0));
            top.setBoost(topBoost);
            sub.setBoost(subBoost);
            List<FixedQuery> leaves = new ArrayList<>();
            StringBuilder input = new StringBuilder(bits(topBoost)).append(';');
            int topClauses = random.nextInt(1, 4);
            for (int c = 0; c < topClauses; c++) {
                String occur = occurs[random.nextInt(0, 3)];
                FixedQuery leaf = new FixedQuery((float) random.nextDouble(0.0, 3.0), 1, new int[0], new float[0]);
                leaves.add(leaf);
                top.add(leaf, occurOf(occur));
                input.append(c == 0 ? "" : ",").append(occur).append(':').append(bits(leaf.value));
            }
            input.append(';').append(bits(subBoost)).append(';');
            int subClauses = random.nextInt(2, 4);
            for (int c = 0; c < subClauses; c++) {
                String occur = occurs[random.nextInt(0, 3)];
                FixedQuery leaf = new FixedQuery((float) random.nextDouble(0.0, 3.0), 1, new int[0], new float[0]);
                leaves.add(leaf);
                sub.add(leaf, occurOf(occur));
                input.append(c == 0 ? "" : ",").append(occur).append(':').append(bits(leaf.value));
            }
            top.add(sub, random.nextBoolean() ? Occur.MUST : Occur.SHOULD);
            Weight weight = top.createWeight(searcher);
            float v = weight.getValueForNormalization();
            searcher.createNormalizedWeight(top);
            StringBuilder expected = new StringBuilder(bits(v)).append(';')
                .append(bits(leaves.get(0).receivedNorm));
            for (FixedQuery leaf : leaves) {
                expected.append(';').append(bits(leaf.receivedBoost));
            }
            emit("boolean-norm", input.toString(), expected.toString());
        }
    }

    private static Occur occurOf(String symbol) {
        switch (symbol) {
            case "+": return Occur.MUST;
            case "-": return Occur.MUST_NOT;
            default: return Occur.SHOULD;
        }
    }

    private static void constant() throws IOException {
        SplittableRandom random = new SplittableRandom(SEED + 7);
        List<Float> boosts = new ArrayList<>(List.of(1f, 2f, 3f, 0.5f, 0.1f, 2.5f, 7f, 1e-20f, 1e20f));
        for (int i = 0; i < 300; i++) {
            boosts.add((float) Math.pow(10.0, random.nextDouble(-3.0, 3.0)));
        }
        for (float boost : boosts) {
            Query query = new ConstantScoreQuery(new TermQuery(new Term(":fulltext", "quick")));
            query.setBoost(boost);
            ScoreDoc[] hits = searcher.search(query, 1).scoreDocs;
            emit("constant", bits(boost), bits(hits[0].score));
        }
    }

    // --------------------------------------------------------------- scorers

    /** Records every collected document and its score, in collection order. */
    private static final class Recorder extends Collector {
        final boolean outOfOrder;
        final StringBuilder collected = new StringBuilder();
        Scorer scorer;
        int docBase;

        Recorder(boolean outOfOrder) {
            this.outOfOrder = outOfOrder;
        }

        @Override
        public void setScorer(Scorer scorer) {
            this.scorer = scorer;
        }

        @Override
        public void collect(int doc) throws IOException {
            collected.append(collected.length() == 0 ? "" : ",")
                .append(docBase + doc).append('=').append(bits(scorer.score()));
        }

        @Override
        public void setNextReader(AtomicReaderContext context) {
            docBase = context.docBase;
        }

        @Override
        public boolean acceptsDocsOutOfOrder() {
            return outOfOrder;
        }
    }

    /**
     * `mode;disableCoord;minShouldMatch;clause clause ...`, each clause
     * `occur/value/cost/doc=score|...` as `FixedQuery.toString` prints it
     * after the occur. Mode `out` lets `BooleanScorer` run where Lucene
     * would choose it; mode `in` demands documents in order.
     */
    private static void booleans() throws IOException {
        SplittableRandom random = new SplittableRandom(SEED + 8);
        String[] occurs = {"+", "-", "?", "?"};
        for (int i = 0; i < 600; i++) {
            boolean disableCoord = i % 7 == 0;
            BooleanQuery query = new BooleanQuery(disableCoord);
            int minShouldMatch = (i % 11 == 0) ? random.nextInt(0, 3) : 0;
            query.setMinimumNumberShouldMatch(minShouldMatch);
            int clauses = random.nextInt(2, 6);
            StringBuilder input = new StringBuilder();
            for (int c = 0; c < clauses; c++) {
                String occur = occurs[random.nextInt(0, occurs.length)];
                List<Integer> docs = new ArrayList<>();
                for (int doc = 0; doc < 12; doc++) {
                    if (random.nextInt(0, 3) != 0) {
                        docs.add(doc);
                    }
                }
                int[] docArray = docs.stream().mapToInt(Integer::intValue).toArray();
                float[] scores = new float[docArray.length];
                for (int d = 0; d < scores.length; d++) {
                    scores[d] = (float) Math.pow(10.0, random.nextDouble(-3.0, 1.0));
                }
                FixedQuery leaf = new FixedQuery(1f, random.nextLong(1, 20), docArray, scores);
                query.add(leaf, occurOf(occur));
                input.append(c == 0 ? "" : " ").append(occur).append('/').append(leaf.toString(""));
            }
            for (boolean outOfOrder : new boolean[] {true, false}) {
                Recorder recorder = new Recorder(outOfOrder);
                searcher.search(query, recorder);
                emit("boolean", (outOfOrder ? "out" : "in") + ";" + disableCoord + ";" + minShouldMatch + ";"
                    + input, recorder.collected.toString());
            }
        }
    }

    // ------------------------------------------------------- the small index

    private static final String[] TEXTS = {
        "the quick brown fox jumps over the lazy dog",
        "quick quick quick fox",
        "a lazy dog sleeps",
        "the fox",
        "brown dog brown dog brown dog brown dog",
        "quick",
        "the quick red fox and the quick brown fox",
        "fox quick",
        "nothing to see here at all really nothing",
        "the dog barks at the quick fox in the lazy afternoon sun of a long summer day",
        "brown fox brown fox",
        "quick brown",
        "dog",
        "the lazy brown fox sleeps while the quick dog runs",
    };

    private static void writeIndex(Path directory, Path output) throws IOException {
        Analyzer analyzer = new WhitespaceAnalyzer(Version.LUCENE_47);
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, analyzer);
        config.setCodec(Codec.forName("oakCodec"));
        config.setUseCompoundFile(true);
        config.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
        FieldType noNorms = new FieldType(TextField.TYPE_NOT_STORED);
        noNorms.setOmitNorms(true);
        noNorms.freeze();
        try (Directory index = FSDirectory.open(directory.toFile());
             IndexWriter writer = new IndexWriter(index, config)) {
            for (int i = 0; i < TEXTS.length; i++) {
                Document document = new Document();
                document.add(new StringField(":path", "/content/d" + i, Field.Store.YES));
                Field text = new TextField(":fulltext", TEXTS[i], Field.Store.NO);
                if (i == 4 || i == 10) {
                    text.setBoost(i == 4 ? 2.5f : 0.3f);
                }
                document.add(text);
                document.add(new Field("full:title", TEXTS[i], noNorms));
                writer.addDocument(document);
                if (i == 6) {
                    writer.commit();
                }
            }
            writer.deleteDocuments(new Term(":path", "/content/d3"));
            writer.commit();
        }
        TreeMap<String, String> files = new TreeMap<>();
        try (Directory index = FSDirectory.open(directory.toFile())) {
            for (String name : index.listAll()) {
                try (IndexInput input = index.openInput(name, IOContext.READONCE)) {
                    byte[] bytes = new byte[(int) input.length()];
                    input.readBytes(bytes, 0, bytes.length);
                    StringBuilder hex = new StringBuilder();
                    for (byte b : bytes) {
                        hex.append(String.format("%02x", b));
                    }
                    files.put(name, hex.toString());
                }
            }
        }
        try (PrintWriter out = new PrintWriter(Files.newBufferedWriter(output, StandardCharsets.UTF_8))) {
            out.println("# The small index ScoringVectors scores its `search` rows over, as");
            out.println("# Lucene 4.7.2 wrote it under the oakCodec: two segments (documents");
            out.println("# 0-6 and 7-13), document 3 deleted. One file per line:");
            out.println("# <file name>\\t<bytes in hex>. Documents, by global id:");
            for (int i = 0; i < TEXTS.length; i++) {
                out.println("#   " + i + ": " + TEXTS[i]);
            }
            out.println("# :fulltext has norms (document 4 boosted 2.5, document 10 0.3);");
            out.println("# full:title is the same text without norms; :path is stored.");
            for (var entry : files.entrySet()) {
                out.println(entry.getKey() + "\t" + entry.getValue());
            }
        }
    }

    private static void search() throws IOException {
        List<Query> queries = new ArrayList<>();
        queries.add(new TermQuery(new Term(":fulltext", "quick")));
        queries.add(boosted(new TermQuery(new Term(":fulltext", "fox")), 2.5f));
        queries.add(new TermQuery(new Term("full:title", "dog")));
        queries.add(new TermQuery(new Term(":fulltext", "absent")));
        queries.add(phrase(0, "quick", "fox"));
        queries.add(phrase(0, "brown", "dog"));
        queries.add(phrase(2, "quick", "fox"));
        queries.add(phrase(3, "fox", "quick"));
        queries.add(phrase(0, "the", "quick", "brown"));
        queries.add(new MatchAllDocsQuery());
        queries.add(boosted(new ConstantScoreQuery(new TermQuery(new Term(":fulltext", "dog"))), 3f));
        queries.add(bool(false, Occur.MUST, "quick", Occur.MUST, "fox"));
        queries.add(bool(false, Occur.SHOULD, "quick", Occur.SHOULD, "fox", Occur.SHOULD, "dog"));
        queries.add(bool(true, Occur.SHOULD, "quick", Occur.SHOULD, "fox", Occur.SHOULD, "dog"));
        queries.add(bool(false, Occur.MUST, "quick", Occur.SHOULD, "brown", Occur.SHOULD, "lazy"));
        queries.add(bool(false, Occur.MUST, "fox", Occur.MUST_NOT, "quick"));
        queries.add(bool(false, Occur.SHOULD, "fox", Occur.MUST_NOT, "quick"));
        BooleanQuery nested = bool(false, Occur.MUST, "the", Occur.SHOULD, "dog");
        nested.add(boosted(bool(false, Occur.SHOULD, "quick", Occur.SHOULD, "brown"), 0.7f), Occur.MUST);
        nested.setBoost(1.9f);
        queries.add(nested);
        BooleanQuery not = new BooleanQuery();
        not.add(new MatchAllDocsQuery(), Occur.SHOULD);
        not.add(new TermQuery(new Term(":fulltext", "fox")), Occur.MUST_NOT);
        queries.add(not);
        BooleanQuery mixed = new BooleanQuery();
        mixed.add(phrase(0, "quick", "fox"), Occur.SHOULD);
        mixed.add(new TermQuery(new Term("full:title", "brown")), Occur.SHOULD);
        mixed.add(new TermQuery(new Term(":fulltext", "lazy")), Occur.SHOULD);
        mixed.setMinimumNumberShouldMatch(2);
        queries.add(mixed);
        for (Query query : queries) {
            ScoreDoc[] hits = searcher.search(query, 100).scoreDocs;
            StringBuilder ranked = new StringBuilder();
            for (ScoreDoc hit : hits) {
                ranked.append(ranked.length() == 0 ? "" : ",").append(hit.doc).append('=').append(bits(hit.score));
            }
            boolean coordDisabled = query instanceof BooleanQuery && ((BooleanQuery) query).isCoordDisabled();
            emit("search", (coordDisabled ? "coord-disabled " : "") + query.toString(), ranked.toString());
        }
    }

    private static Query boosted(Query query, float boost) {
        query.setBoost(boost);
        return query;
    }

    private static PhraseQuery phrase(int slop, String... terms) {
        PhraseQuery query = new PhraseQuery();
        query.setSlop(slop);
        for (String term : terms) {
            query.add(new Term(":fulltext", term));
        }
        return query;
    }

    private static BooleanQuery bool(boolean disableCoord, Object... clauses) {
        BooleanQuery query = new BooleanQuery(disableCoord);
        for (int i = 0; i < clauses.length; i += 2) {
            query.add(new TermQuery(new Term(":fulltext", (String) clauses[i + 1])), (Occur) clauses[i]);
        }
        return query;
    }
}
