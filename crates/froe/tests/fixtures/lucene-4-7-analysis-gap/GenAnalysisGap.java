/*
 * Writes, with the Lucene 4.7.2 IndexWriter oak-lucene 1.90.0 embeds and
 * Oak's codec, the segments lucene_writer_gap_tests.rs rebuilds with froe's
 * writer: token payloads, and documents whose inversion throws an
 * IllegalArgumentException (or another exception) half way, which Lucene
 * keeps as deleted documents and Oak's FulltextIndexEditor.addOrUpdate
 * catches and logs.
 *
 * usage: GenAnalysisGap <out-directory>
 */

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;

import org.apache.jackrabbit.oak.plugins.index.lucene.OakCodec;
import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.core.KeywordAnalyzer;
import org.apache.lucene.analysis.tokenattributes.CharTermAttribute;
import org.apache.lucene.analysis.tokenattributes.OffsetAttribute;
import org.apache.lucene.analysis.tokenattributes.PayloadAttribute;
import org.apache.lucene.analysis.tokenattributes.PositionIncrementAttribute;
import org.apache.lucene.document.Document;
import org.apache.lucene.document.Field;
import org.apache.lucene.document.FieldType;
import org.apache.lucene.document.NumericDocValuesField;
import org.apache.lucene.document.StoredField;
import org.apache.lucene.document.StringField;
import org.apache.lucene.index.FieldInfo;
import org.apache.lucene.index.IndexWriter;
import org.apache.lucene.index.IndexWriterConfig;
import org.apache.lucene.index.SerialMergeScheduler;
import org.apache.lucene.index.Term;
import org.apache.lucene.store.Directory;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.util.BytesRef;
import org.apache.lucene.util.Version;

public final class GenAnalysisGap {

    /** One canned token. */
    static final class T {
        final String term;
        final int increment;
        final int start;
        final int end;
        final byte[] payload;

        T(String term, int increment, int start, int end, byte[] payload) {
            this.term = term;
            this.increment = increment;
            this.start = start;
            this.end = end;
            this.payload = payload;
        }
    }

    static T t(String term, int increment, int start, int end) {
        return new T(term, increment, start, end, null);
    }

    static T p(String term, int increment, int start, int end, int... payload) {
        byte[] bytes = new byte[payload.length];
        for (int i = 0; i < payload.length; i++) {
            bytes[i] = (byte) payload[i];
        }
        return new T(term, increment, start, end, bytes);
    }

    /** Where the stream throws: after `after` tokens, or in end(). */
    static final class Throw {
        final int after;
        final boolean inEnd;
        final RuntimeException exception;

        Throw(int after, boolean inEnd, RuntimeException exception) {
            this.after = after;
            this.inEnd = inEnd;
            this.exception = exception;
        }
    }

    static final class Canned extends TokenStream {
        private final List<T> tokens;
        private final int finalIncrement;
        private final int finalOffset;
        private final Throw failure;
        private final CharTermAttribute term = addAttribute(CharTermAttribute.class);
        private final PositionIncrementAttribute increment = addAttribute(PositionIncrementAttribute.class);
        private final OffsetAttribute offset = addAttribute(OffsetAttribute.class);
        private final PayloadAttribute payload;
        private int at;

        Canned(List<T> tokens, int finalIncrement, int finalOffset, Throw failure, boolean payloads) {
            this.tokens = tokens;
            this.finalIncrement = finalIncrement;
            this.finalOffset = finalOffset;
            this.failure = failure;
            this.payload = payloads ? addAttribute(PayloadAttribute.class) : null;
        }

        @Override
        public void reset() throws IOException {
            super.reset();
            at = 0;
        }

        @Override
        public boolean incrementToken() {
            if (failure != null && !failure.inEnd && at == failure.after) {
                throw failure.exception;
            }
            if (at == tokens.size()) {
                return false;
            }
            clearAttributes();
            T token = tokens.get(at++);
            term.setEmpty().append(token.term);
            increment.setPositionIncrement(token.increment);
            offset.setOffset(token.start, token.end);
            if (payload != null && token.payload != null) {
                payload.setPayload(new BytesRef(token.payload));
            }
            return true;
        }

        @Override
        public void end() throws IOException {
            super.end();
            if (failure != null && failure.inEnd) {
                throw failure.exception;
            }
            increment.setPositionIncrement(finalIncrement);
            offset.setOffset(finalOffset, finalOffset);
        }
    }

    static Field text(String name, FieldInfo.IndexOptions options, boolean omitNorms, List<T> tokens,
            Throw failure) {
        FieldType type = new FieldType();
        type.setIndexed(true);
        type.setTokenized(true);
        type.setStored(false);
        type.setOmitNorms(omitNorms);
        type.setIndexOptions(options);
        type.freeze();
        int finalOffset = tokens.isEmpty() ? 0 : tokens.get(tokens.size() - 1).end;
        return new Field(name, new Canned(tokens, 0, finalOffset, failure, true), type);
    }

    static Field positions(String name, List<T> tokens, Throw failure) {
        return text(name, FieldInfo.IndexOptions.DOCS_AND_FREQS_AND_POSITIONS, false, tokens, failure);
    }

    static Field offsets(String name, List<T> tokens, Throw failure) {
        return text(name, FieldInfo.IndexOptions.DOCS_AND_FREQS_AND_POSITIONS_AND_OFFSETS, true, tokens,
                failure);
    }

    static List<T> list(T... tokens) {
        List<T> out = new ArrayList<T>();
        for (T token : tokens) {
            out.add(token);
        }
        return out;
    }

    static Document doc(String path, Field... fields) {
        Document document = new Document();
        document.add(new StringField(":path", path, Field.Store.YES));
        for (Field field : fields) {
            document.add(field);
        }
        return document;
    }

    static Throw iae(int after) {
        return new Throw(after, false, new IllegalArgumentException("canned after " + after));
    }

    static void write(String out, String name, boolean update, List<Document> documents) throws Exception {
        File directoryFile = new File(out, name);
        directoryFile.mkdirs();
        Directory directory = FSDirectory.open(directoryFile);
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, new KeywordAnalyzer());
        config.setCodec(new OakCodec());
        config.setUseCompoundFile(true);
        config.setMergeScheduler(new SerialMergeScheduler());
        IndexWriter writer = new IndexWriter(directory, config);
        StringBuilder log = new StringBuilder();
        int number = 0;
        for (Document document : documents) {
            String path = document.get(":path");
            try {
                if (update) {
                    writer.updateDocument(new Term(":path", path), document);
                } else {
                    writer.addDocument(document);
                }
                log.append(number).append("\tadded\n");
            } catch (RuntimeException e) {
                log.append(number).append("\t").append(e.toString()).append("\n");
            }
            number++;
        }
        writer.close();
        directory.close();
        System.out.println("== " + name);
        System.out.print(log);
        for (String file : directoryFile.list()) {
            System.out.println("file\t" + file + "\t" + new File(directoryFile, file).length());
        }
    }

    public static void main(String[] arguments) throws Exception {
        String out = arguments[0];

        // Payloads: mixed lengths, an empty payload, an offsets field with
        // payloads, a term with more than 128 positions in one document and
        // one in more than 128 documents (skip data).
        {
            List<Document> documents = new ArrayList<Document>();
            List<T> body = list(p("a", 1, 0, 1, 1), t("b", 1, 2, 3), p("a", 1, 4, 5, 2, 3),
                    p("c", 1, 6, 7), p("c", 1, 8, 9, 9));
            for (int i = 0; i < 300; i++) {
                int[] bytes = new int[i % 4];
                for (int j = 0; j < bytes.length; j++) {
                    bytes[j] = (i + j) & 0xff;
                }
                body.add(p("e", 1, 10 + 2 * i, 11 + 2 * i, bytes));
            }
            documents.add(doc("/0", positions("body", body, null),
                    offsets("title", list(p("x", 1, 0, 1, 255), t("y", 1, 2, 3), p("x", 1, 4, 6, 7, 7)), null)));
            for (int i = 1; i < 200; i++) {
                documents.add(doc("/" + i,
                        positions("body", list(p("a", 1, 0, 1, i & 0xff), t("d", 1, 2, 3)), null)));
            }
            write(out, "payloads", false, documents);
        }

        // A negative position increment in `b`, with fields before and after
        // it in name order, a doc value and a stored value.
        {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0", positions("a", list(t("one", 1, 0, 3)), null)));
            Document failing = doc("/1",
                    positions("z", list(t("z1", 1, 0, 2), t("z2", 1, 3, 5)), null),
                    positions("b", list(t("b1", 1, 0, 2), t("b2", -1, 3, 5), t("b3", 1, 6, 8)), null),
                    positions("a", list(t("a1", 1, 0, 2), t("a2", 1, 3, 5)), null));
            failing.add(new NumericDocValuesField("dv", 7));
            failing.add(new StoredField("s", "stored"));
            documents.add(failing);
            documents.add(doc("/2", positions("a", list(t("two", 1, 0, 3)), null),
                    positions("b", list(t("b9", 1, 0, 2)), null)));
            write(out, "negative-increment", false, documents);
        }

        // An analyzer that throws an IllegalArgumentException after two
        // tokens of `m`, whose second value it is; `n` exists only in that
        // document, after `m`.
        {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0", positions("m", list(t("m0", 1, 0, 2)), null)));
            documents.add(doc("/1",
                    positions("n", list(t("n1", 1, 0, 2)), null),
                    positions("m", list(t("m1", 1, 0, 2), t("m2", 1, 3, 5)), null),
                    positions("m", list(t("m3", 1, 0, 2), t("m4", 1, 3, 5), t("m5", 1, 6, 8)), iae(2))));
            documents.add(doc("/2", positions("m", list(t("m1", 1, 0, 2)), null)));
            write(out, "thrown", false, documents);
        }

        // A payload only in a failed document, with and without a later
        // document finishing the field.
        for (boolean later : new boolean[] {true, false}) {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0", positions("p", list(t("q", 1, 0, 1)), null)));
            documents.add(doc("/1", positions("p", list(p("q", 1, 0, 1, 5), p("r", 1, 2, 3, 6)), iae(2))));
            if (later) {
                documents.add(doc("/2", positions("p", list(t("r", 1, 0, 1)), null)));
            }
            write(out, later ? "failed-payload-finished" : "failed-payload", false, documents);
        }

        // Fields named in the order they appear, so that field-number order is
        // name order. The first token at increment zero; offsets going backwards on an
        // offsets field (refused) and on a positions field (accepted); a
        // position overflow; an exception in end(); a stream throwing a
        // NumberFormatException.
        {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0", positions("a", list(t("f0", 0, 0, 2), t("f1", 1, 3, 5)), null)));
            documents.add(doc("/1", offsets("b", list(t("o1", 1, 5, 6), t("o2", 1, 2, 3)), null)));
            documents.add(doc("/2", positions("b", list(t("o1", 1, 5, 6), t("o2", 1, 2, 3)), null)));
            documents.add(doc("/3", positions("c", list(t("g1", Integer.MAX_VALUE, 0, 2), t("g2", 1, 3, 5)), null)));
            documents.add(doc("/4", positions("d", list(t("h1", 1, 0, 2), t("h2", 1, 3, 5)),
                    new Throw(0, true, new IllegalArgumentException("in end")))));
            documents.add(doc("/5", positions("e", list(t("k1", 1, 0, 2), t("k2", 1, 3, 5)),
                    new Throw(1, false, new NumberFormatException("For input string: \"x\"")))));
            documents.add(doc("/6", offsets("b", list(t("o3", 1, 0, 2)), null)));
            documents.add(doc("/7", offsets("b", list(t("o4", 1, -1, 2)), null)));
            documents.add(doc("/8", offsets("b", list(t("o5", 1, 3, 2)), null)));
            write(out, "checks", false, documents);
        }

        // Fields numbered in an order that is not their name order:
        // `zeta` first, then `beta`, `Alpha` (upper case sorts first),
        // `alpha`, `\u00e9t\u00e9` (non-ASCII) and `mid`; positions,
        // offsets and payloads mixed, a failed document among them.
        {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0",
                    positions("zeta", list(t("z1", 1, 0, 2), p("z2", 1, 3, 5, 7)), null),
                    offsets("beta", list(t("b1", 1, 0, 2), t("b2", 1, 3, 5)), null)));
            documents.add(doc("/1",
                    positions("\u00e9t\u00e9", list(t("e1", 1, 0, 2)), null),
                    positions("Alpha", list(t("A1", 1, 0, 2), t("z1", 1, 3, 5)), null),
                    positions("zeta", list(t("z1", 1, 0, 2)), null)));
            documents.add(doc("/2",
                    positions("mid", list(t("m1", 1, 0, 2), t("m2", -1, 3, 5)), null),
                    positions("alpha", list(t("a1", 1, 0, 2)), null)));
            documents.add(doc("/3",
                    offsets("beta", list(p("b1", 1, 0, 2, 1, 2), t("b3", 1, 3, 5)), null),
                    positions("mid", list(t("m1", 1, 0, 2)), null),
                    positions("alpha", list(t("a1", 1, 0, 2), t("a2", 1, 3, 5)), null)));
            write(out, "name-order", false, documents);
        }

        // The only document fails: through addDocument (a reindex) and
        // updateDocument (an incremental commit).
        for (boolean update : new boolean[] {false, true}) {
            List<Document> documents = new ArrayList<Document>();
            documents.add(doc("/0", positions("m", list(t("m1", 1, 0, 2)), iae(1))));
            write(out, update ? "only-failed-update" : "only-failed", update, documents);
        }
    }
}
