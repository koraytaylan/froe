/*
 * Lucene 4.7.2's phrase frequencies, as known-answer vectors for froe's
 * phrase scorers (plan 0013, task 1346): for each phrase or multi-phrase
 * query over a small single-segment index, every matching document with
 * the scorer's freq() (ExactPhraseScorer's count, SloppyPhraseScorer's
 * number of matches) and the phraseFreq its explanation reports
 * (SloppyPhraseScorer.sloppyFreq() as float bits for a sloppy phrase).
 *
 * The cases the `search` rows of ScoringVectors leave out: repeated terms
 * (repetition groups, advanceRpts), multi-term positions
 * (UnionDocsAndPositionsEnum, multi-term repeats), position gaps and a
 * middle term. Run by hand inside the pinned image:
 *
 *   podman run --rm --pull=never --network none --platform linux/amd64 \
 *     --user 0 --entrypoint /bin/sh \
 *     -v crates/froe-cli/tests/interop/judge:/judge:ro \
 *     docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
 *     -c 'CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":"); \
 *         mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /judge/PhraseFreqVectors.java \
 *         && java -cp "/tmp/classes:$CP" PhraseFreqVectors'
 *
 * Output: one line per query, `<query>\t<doc>:<freq>:<phraseFreq bits>,...`
 * (`-` when nothing matches), which froe's
 * `scoring::basic::tests::phrase_frequencies_match_lucene` replays.
 */

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;

import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.document.Document;
import org.apache.lucene.document.Field;
import org.apache.lucene.document.TextField;
import org.apache.lucene.index.AtomicReaderContext;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexWriter;
import org.apache.lucene.index.IndexWriterConfig;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.Collector;
import org.apache.lucene.search.Explanation;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.MultiPhraseQuery;
import org.apache.lucene.search.PhraseQuery;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.Scorer;
import org.apache.lucene.store.RAMDirectory;
import org.apache.lucene.util.Version;

public final class PhraseFreqVectors {
    static final String[] TEXTS = {
        "a b a b a",
        "x a b a y",
        "a b c b a",
        "a b c b a f g",
        "my ho my ho my",
        "a a a b b",
        "b a c a b c",
        "c b a",
        "a x x x x b",
        "a c b d a c b",
        "b b a a b b a a",
        "c a b c a b c",
    };

    public static void main(String[] args) throws IOException {
        RAMDirectory directory = new RAMDirectory();
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47,
            new WhitespaceAnalyzer(Version.LUCENE_47));
        try (IndexWriter writer = new IndexWriter(directory, config)) {
            for (String text : TEXTS) {
                Document document = new Document();
                document.add(new TextField("f", text, Field.Store.NO));
                writer.addDocument(document);
            }
        }
        IndexSearcher searcher = new IndexSearcher(DirectoryReader.open(directory));
        List<Query> queries = new ArrayList<>();
        queries.add(phrase(2, "a", "b"));
        queries.add(phrase(2, "b", "a"));
        queries.add(phrase(4, "a", "b", "c"));
        queries.add(phrase(4, "c", "b", "a"));
        queries.add(phrase(2, "c", "b"));
        queries.add(phrase(2, "g", "f"));
        queries.add(phrase(2, "ho", "my", "my"));
        queries.add(phrase(2, "my", "ho", "my"));
        queries.add(phrase(1, "a", "a"));
        queries.add(phrase(3, "a", "a"));
        queries.add(phrase(2, "a", "b", "a"));
        queries.add(phrase(5, "b", "a", "b", "a"));
        queries.add(phrase(0, "a", "a"));
        queries.add(phrase(0, "b", "a", "b"));
        queries.add(phrase(0, "a", "b", "c"));
        PhraseQuery gap = new PhraseQuery();
        gap.add(new Term("f", "a"), 0);
        gap.add(new Term("f", "b"), 2);
        queries.add(gap);
        PhraseQuery gapSloppy = new PhraseQuery();
        gapSloppy.add(new Term("f", "a"), 0);
        gapSloppy.add(new Term("f", "b"), 2);
        gapSloppy.setSlop(1);
        queries.add(gapSloppy);
        queries.add(multi(0, new String[] {"a", "b"}, new String[] {"b"}));
        queries.add(multi(0, new String[] {"c"}, new String[] {"a", "b"}, new String[] {"c", "a"}));
        queries.add(multi(2, new String[] {"a", "b"}, new String[] {"a", "c"}));
        queries.add(multi(1, new String[] {"a"}, new String[] {"a", "b"}));
        queries.add(multi(3, new String[] {"a", "c"}, new String[] {"b"}, new String[] {"a", "c"}));
        queries.add(multi(2, new String[] {"b", "c"}, new String[] {"a", "b"}));
        queries.add(multi(4, new String[] {"a", "b"}, new String[] {"b", "c"}, new String[] {"a"}));
        for (Query query : queries) {
            StringBuilder out = new StringBuilder();
            searcher.search(query, new Collector() {
                private Scorer scorer;
                private int base;

                @Override
                public void setScorer(Scorer scorer) {
                    this.scorer = scorer;
                }

                @Override
                public void collect(int doc) throws IOException {
                    float phraseFreq = phraseFreq(searcher.explain(query, base + doc));
                    out.append(out.length() == 0 ? "" : ",").append(base + doc).append(':')
                        .append(scorer.freq()).append(':')
                        .append(String.format("%08x", Float.floatToRawIntBits(phraseFreq)));
                }

                @Override
                public void setNextReader(AtomicReaderContext context) {
                    base = context.docBase;
                }

                @Override
                public boolean acceptsDocsOutOfOrder() {
                    return false;
                }
            });
            System.out.println(query + "\t" + (out.length() == 0 ? "-" : out));
        }
    }

    static float phraseFreq(Explanation explanation) {
        if (explanation.getDescription().startsWith("phraseFreq=")) {
            return explanation.getValue();
        }
        Explanation[] details = explanation.getDetails();
        if (details != null) {
            for (Explanation detail : details) {
                float found = phraseFreq(detail);
                if (!Float.isNaN(found)) {
                    return found;
                }
            }
        }
        return Float.NaN;
    }

    static PhraseQuery phrase(int slop, String... words) {
        PhraseQuery query = new PhraseQuery();
        query.setSlop(slop);
        for (String word : words) {
            query.add(new Term("f", word));
        }
        return query;
    }

    static MultiPhraseQuery multi(int slop, String[]... arrays) {
        MultiPhraseQuery query = new MultiPhraseQuery();
        query.setSlop(slop);
        for (String[] array : arrays) {
            Term[] terms = new Term[array.length];
            for (int i = 0; i < array.length; i++) {
                terms[i] = new Term("f", array[i]);
            }
            query.add(terms);
        }
        return query;
    }
}
