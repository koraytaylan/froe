import java.io.*;
import java.lang.reflect.Method;
import java.util.*;

import org.apache.jackrabbit.core.data.FileDataStore;
import org.apache.jackrabbit.oak.api.Blob;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.PropertyValue;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.blob.datastore.DataStoreBlobStore;
import org.apache.jackrabbit.oak.plugins.index.cursor.Cursors;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.SpellcheckHelper;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.SuggestHelper;
import org.apache.jackrabbit.oak.plugins.index.property.strategy.ContentMirrorStoreStrategy;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.plugins.memory.MemoryChildNodeEntry;
import org.apache.jackrabbit.oak.plugins.memory.PropertyStates;
import org.apache.jackrabbit.oak.plugins.memory.PropertyValues;
import org.apache.jackrabbit.oak.query.QueryEngineSettings;
import org.apache.jackrabbit.oak.query.index.FilterImpl;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EmptyHook;
import org.apache.jackrabbit.oak.spi.query.Cursor;
import org.apache.jackrabbit.oak.spi.query.Filter;
import org.apache.jackrabbit.oak.spi.state.AbstractNodeState;
import org.apache.jackrabbit.oak.spi.state.ChildNodeEntry;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.jackrabbit.oak.spi.state.NodeStore;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.Tokenizer;
import org.apache.lucene.analysis.standard.StandardAnalyzer;
import org.apache.lucene.index.MultiReader;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.BooleanClause;
import org.apache.lucene.search.BooleanQuery;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.search.suggest.analyzing.AnalyzingInfixSuggester;
import org.apache.lucene.util.Version;

/*
 * Plan 0013, task 1375 review follow-up 3: what the image's Oak 1.90.0,
 * Lucene 4.7.2 and JVM do.
 *   values  item 3: String.valueOf(pr.first.getValue(pr.first.getType()))
 *           (LucenePropertyIndex.getLuceneRequest) for multi-valued and
 *           binary values read back from a segment store with a
 *           FileDataStore, and for in-memory values
 *   npe     item 4: the NullPointerException texts of the spellcheck and
 *           suggest helpers' null cases (and V1's tokenizeAndPoll)
 *   cycle   item 2: ContentMirrorStoreStrategy.query over a cyclic :index
 *           node state, drained through Cursors.newPathCursor as
 *           PropertyIndexPlan does
 * Lines: tag \t case \t outcome. Exceptions print class: message, then
 * each cause as " || cause class: message".
 */
public class FollowUpProbe {
    static PrintStream out;

    static String esc(String s) {
        if (s == null) return "\\N";
        StringBuilder b = new StringBuilder();
        for (char c : s.toCharArray()) {
            if (c == '\\') b.append("\\\\");
            else if (c == '\t') b.append("\\t");
            else if (c == '\n') b.append("\\n");
            else if (c < 0x20 || c > 0x7e) b.append(String.format("\\u%04x", (int) c));
            else b.append(c);
        }
        return b.toString();
    }

    static String ex(Throwable t) {
        StringBuilder b = new StringBuilder(t.getClass().getName() + ": " + esc(t.getMessage()));
        Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<>());
        seen.add(t);
        for (Throwable c = t.getCause(); c != null && seen.add(c); c = c.getCause()) {
            b.append(" || cause ").append(c.getClass().getName()).append(": ").append(esc(c.getMessage()));
        }
        return b.toString();
    }

    static void line(String tag, String id, String text) {
        out.println(tag + "\t" + id + "\t" + text);
    }

    public static void main(String[] args) throws Exception {
        out = new PrintStream(new FileOutputStream(args[1]), true, "UTF-8");
        File work = new File(args[2]);
        line("jvm", "version", System.getProperty("java.version"));
        line("jvm", "maxMemory", Long.toString(Runtime.getRuntime().maxMemory()));
        switch (args[0]) {
            case "values": values(work); break;
            case "npe": npe(work); break;
            case "cycle": cycle(args[3]); break;
            default: throw new IllegalArgumentException(args[0]);
        }
        out.println("# end");
        out.close();
        System.exit(0);
    }

    // ---------------------------------------------------------------- item 3

    static String recordId(Object record) {
        try {
            Method m = null;
            for (Class<?> c = record.getClass(); c != null && m == null; c = c.getSuperclass()) {
                for (Method k : c.getDeclaredMethods()) {
                    if (k.getName().equals("getRecordId") && k.getParameterCount() == 0) m = k;
                }
            }
            if (m == null) return "no getRecordId";
            m.setAccessible(true);
            return String.valueOf(m.invoke(record));
        } catch (Throwable t) {
            return "failed " + ex(t);
        }
    }

    static void describe(String id, PropertyValue pv) {
        try {
            Object v = pv.getValue(pv.getType());
            line("values", id, pv.getType() + "\t" + v.getClass().getName() + "\t" + esc(String.valueOf(v)));
        } catch (Throwable t) {
            line("values", id, "exception " + ex(t));
        }
    }

    static void values(File work) throws Exception {
        FileDataStore fds = new FileDataStore();
        fds.setMinRecordLength(4096);
        fds.init(new File(work, "datastore").getAbsolutePath());
        DataStoreBlobStore blobs = new DataStoreBlobStore(fds);
        FileStore fs = FileStoreBuilder.fileStoreBuilder(new File(work, "segmentstore"))
                .withBlobStore(blobs).build();
        NodeStore ns = SegmentNodeStoreBuilders.builder(fs).build();
        NodeBuilder root = ns.getRoot().builder();
        NodeBuilder n = root.child("n");
        n.setProperty("tags", List.of("a", "b"), Type.STRINGS);
        n.setProperty("one", List.of("x"), Type.STRINGS);
        n.setProperty("none", List.<String>of(), Type.STRINGS);
        n.setProperty("nums", List.of(1L, -2L), Type.LONGS);
        n.setProperty("dbls", List.of(1.0d, 0.5d), Type.DOUBLES);
        n.setProperty("bools", List.of(true, false), Type.BOOLEANS);
        n.setProperty("names", List.of("jcr:a", "b"), Type.NAMES);
        Blob small = ns.createBlob(new ByteArrayInputStream("hello".getBytes("UTF-8")));
        byte[] large = new byte[20000];
        Arrays.fill(large, (byte) 'x');
        Blob big = ns.createBlob(new ByteArrayInputStream(large));
        n.setProperty("inl", small);
        n.setProperty("ext", big);
        n.setProperty(PropertyStates.createProperty("bins", List.of(small, big), Type.BINARIES));
        n.setProperty(PropertyStates.createProperty("exts", List.of(big), Type.BINARIES));
        ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);

        NodeState read = ns.getRoot().getChildNode("n");
        for (String name : List.of("tags", "one", "none", "nums", "dbls", "bools", "names", "inl", "ext", "bins", "exts")) {
            PropertyState ps = read.getProperty(name);
            line("values", name + "/state", ps.getClass().getName() + "\t" + recordId(ps));
            describe(name, PropertyValues.create(ps));
            if (ps.getType().tag() == javax.jcr.PropertyType.BINARY) {
                for (int i = 0; i < ps.count(); i++) {
                    Blob b = ps.getValue(Type.BINARY, i);
                    line("values", name + "/blob" + i, b.getClass().getName() + "\t" + esc(b.toString())
                            + "\trecordId=" + recordId(b) + "\tcontentIdentity=" + esc(b.getContentIdentity())
                            + "\treference=" + esc(b.getReference()) + "\tlength=" + b.length());
                }
            }
        }
        // In-memory values, as a bind value or a literal makes them.
        describe("memory/strings", PropertyValues.newString(List.of("a", "b")));
        describe("memory/string", PropertyValues.newString("a"));
        describe("memory/binary", PropertyValues.newBinary("title:hello".getBytes("UTF-8")));
        fs.close();
    }

    // ---------------------------------------------------------------- item 4

    static void npe(File work) throws Exception {
        // SuggestHelper.getSuggestions(suggester, null): getSuggestQuery
        // answers null without a term; a suggester with a count.
        try {
            AnalyzingInfixSuggester suggester = new AnalyzingInfixSuggester(Version.LUCENE_47,
                    new File(work, "suggest"), new StandardAnalyzer(Version.LUCENE_47)) {
                @Override
                public long getCount() {
                    return 1;
                }
            };
            line("npe", "suggest-query-no-term", String.valueOf(SuggestHelper.getSuggestQuery("x=y")));
            SuggestHelper.getSuggestions(suggester, SuggestHelper.getSuggestQuery("x=y"));
            line("npe", "suggest-null", "no exception");
        } catch (Throwable t) {
            line("npe", "suggest-null", ex(t));
        }
        // SpellcheckHelper.getSpellcheckQuery without a term.
        try {
            SpellcheckHelper.getSpellcheckQuery("x=y", new MultiReader());
            line("npe", "spellcheck-no-term", "no exception");
        } catch (Throwable t) {
            line("npe", "spellcheck-no-term", ex(t));
        }
        // The spellcheck re-check searches createPhraseQuery's null.
        try {
            new IndexSearcher(new MultiReader()).search((Query) null, 100);
            line("npe", "search-null", "no exception");
        } catch (Throwable t) {
            line("npe", "search-null", ex(t));
        }
        // ... and with addDescendantClauseIfRequired's clause around it.
        try {
            BooleanQuery composite = new BooleanQuery();
            composite.add((Query) null, BooleanClause.Occur.MUST);
            composite.add(new TermQuery(new Term(":ancestors", "/content")), BooleanClause.Occur.MUST);
            new IndexSearcher(new MultiReader()).search(composite, 100);
            line("npe", "search-null-descendant", "no exception");
        } catch (Throwable t) {
            line("npe", "search-null-descendant", ex(t));
        }
        // V1 LuceneIndex.tokenizeAndPoll when tokenize answers null (an
        // IOException from the analyzer).
        try {
            Analyzer failing = new Analyzer() {
                @Override
                protected TokenStreamComponents createComponents(String field, Reader reader) {
                    return new TokenStreamComponents(new Tokenizer(reader) {
                        @Override
                        public boolean incrementToken() throws IOException {
                            throw new IOException("probe");
                        }
                    });
                }
            };
            Class<?> index = Class.forName("org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndex");
            Method poll = index.getDeclaredMethod("tokenizeAndPoll", String.class, Analyzer.class);
            poll.setAccessible(true);
            poll.invoke(null, "a", failing);
            line("npe", "v1-tokenize-and-poll", "no exception");
        } catch (java.lang.reflect.InvocationTargetException t) {
            line("npe", "v1-tokenize-and-poll", ex(t.getCause()));
        } catch (Throwable t) {
            line("npe", "v1-tokenize-and-poll", "probe failed " + ex(t));
        }
        // V1 tokenToQuery and the equality branch of addNonFullTextConstraints
        // (`for (String t : tokenize(first, analyzer))`) when tokenize answers
        // null, through the real LuceneIndex code.
        try {
            Class<?> index = Class.forName("org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndex");
            Method toQuery = index.getDeclaredMethod("tokenToQuery", String.class, String.class,
                    Analyzer.class, org.apache.lucene.index.IndexReader.class);
            toQuery.setAccessible(true);
            try {
                toQuery.invoke(null, "a", "f", failingAnalyzer(), null);
                line("npe", "v1-token-to-query", "no exception");
            } catch (java.lang.reflect.InvocationTargetException t) {
                line("npe", "v1-token-to-query", ex(t.getCause()));
            }
            NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
            org.apache.jackrabbit.oak.plugins.index.lucene.util.LuceneIndexHelper.newLuceneIndexDefinition(
                    root.child("oak:index"), "x", Set.of("String"));
            // Without indexRules the nt:base rule is null: a first run
            // shows isExcludedProperty's NPE on it.
            NodeState bare = root.getNodeState();
            Object noRules = new org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition(
                    bare, bare.getChildNode("oak:index").getChildNode("x"), "/oak:index/x");
            FilterImpl ruleless = FilterImpl.newTestInstance();
            ruleless.restrictProperty("p", org.apache.jackrabbit.oak.query.ast.Operator.EQUAL,
                    PropertyValues.newString("a"));
            Method excluded = index.getDeclaredMethod("addNonFullTextConstraints", List.class, Filter.class,
                    org.apache.lucene.index.IndexReader.class, Analyzer.class,
                    org.apache.jackrabbit.oak.plugins.index.search.IndexDefinition.class);
            excluded.setAccessible(true);
            try {
                excluded.invoke(null, new ArrayList<Query>(), ruleless, null, failingAnalyzer(), noRules);
                line("npe", "v1-no-rule", "no exception");
            } catch (java.lang.reflect.InvocationTargetException t) {
                line("npe", "v1-no-rule", ex(t.getCause()));
            }
        } catch (Throwable t) {
            line("npe", "v1-token-to-query", "probe failed " + ex(t));
        }
        // The equality branch's `for (String t : tokenize(first, analyzer))`
        // and the LIKE branch's `first.replace('%', '*')`, as replicas (the
        // equality branch needs a node-type registry to reach): the texts
        // name the replica's class where Oak's names LuceneIndex.
        try {
            for (String t : tokenize("a", failingAnalyzer())) {
                line("npe", "replica-equality-tokenize", t);
            }
            line("npe", "replica-equality-tokenize", "no exception");
        } catch (Throwable t) {
            line("npe", "replica-equality-tokenize", ex(t));
        }
        try {
            String first = null;
            first = first.replace('%', '*');
            line("npe", "replica-like-no-first", first);
        } catch (Throwable t) {
            line("npe", "replica-like-no-first", ex(t));
        }
        // getLuceneRequest's String.valueOf(pr.first.getValue(pr.first.getType()))
        // with no first, as the same expression over a local `pr`.
        try {
            Filter.PropertyRestriction pr = new Filter.PropertyRestriction();
            String query = String.valueOf(pr.first.getValue(pr.first.getType()));
            line("npe", "native-no-first", query);
        } catch (Throwable t) {
            line("npe", "native-no-first", ex(t));
        }
    }

    /** LuceneIndex.tokenize's answer when its stream throws an IOException. */
    static List<String> tokenize(String text, Analyzer analyzer) {
        return null;
    }

    /** An analyzer whose stream throws an IOException: tokenize answers null. */
    static Analyzer failingAnalyzer() {
        return new Analyzer() {
            @Override
            protected TokenStreamComponents createComponents(String field, Reader reader) {
                return new TokenStreamComponents(new Tokenizer(reader) {
                    @Override
                    public boolean incrementToken() throws IOException {
                        throw new IOException("probe");
                    }
                });
            }
        };
    }

    // ---------------------------------------------------------------- item 2

    /** A node state whose children may include itself. */
    static class Cyclic extends AbstractNodeState {
        final boolean match;
        final Map<String, NodeState> children = new LinkedHashMap<>();

        Cyclic(boolean match) {
            this.match = match;
        }

        @Override
        public boolean exists() {
            return true;
        }

        @Override
        public Iterable<? extends PropertyState> getProperties() {
            return match ? List.of(PropertyStates.createProperty("match", true)) : List.of();
        }

        @Override
        public boolean hasChildNode(String name) {
            return children.containsKey(name);
        }

        @Override
        public NodeState getChildNode(String name) {
            NodeState child = children.get(name);
            return child != null ? child : EmptyNodeState.MISSING_NODE;
        }

        @Override
        public Iterable<? extends ChildNodeEntry> getChildNodeEntries() {
            List<ChildNodeEntry> entries = new ArrayList<>();
            for (Map.Entry<String, NodeState> e : children.entrySet()) {
                entries.add(new MemoryChildNodeEntry(e.getKey(), e.getValue()));
            }
            return entries;
        }

        @Override
        public NodeBuilder builder() {
            throw new UnsupportedOperationException();
        }
    }

    static long rows;
    static long chars;
    static int lastLength;

    static void cycle(String shape) throws Exception {
        // meta/:index/k/<cyclic>; the cyclic node's child `a` is itself.
        Cyclic cyclic;
        String filterPath = null;
        switch (shape) {
            case "self":
            case "self-key":
            case "self-pruned":
            case "self-under":
                cyclic = new Cyclic(true);
                cyclic.children.put("a", cyclic);
                if (shape.equals("self-pruned")) filterPath = "/x";
                if (shape.equals("self-under")) filterPath = "/a/a";
                break;
            case "nomatch":
            case "nomatch-pruned":
                cyclic = new Cyclic(false);
                cyclic.children.put("a", cyclic);
                if (shape.equals("nomatch-pruned")) filterPath = "/a/a/b";
                break;
            case "wide":
                cyclic = new Cyclic(false);
                for (int i = 0; i < 1000; i++) {
                    cyclic.children.put("m" + i, new Cyclic(true));
                }
                cyclic.children.put("z", cyclic);
                break;
            default:
                throw new IllegalArgumentException(shape);
        }
        Cyclic index = new Cyclic(false);
        index.children.put("k", cyclic);
        Cyclic meta = new Cyclic(false);
        meta.children.put(":index", index);

        QueryEngineSettings settings = new QueryEngineSettings();
        line("cycle", "limitReads", Long.toString(settings.getLimitReads()));
        FilterImpl filter = new FilterImpl(null, "probe", settings);
        if (filterPath != null) {
            filter.restrictPath(filterPath, Filter.PathRestriction.ALL_CHILDREN);
        }
        Iterable<String> values = shape.equals("self-key") ? List.of("k") : null;
        final Iterable<String> paths = new ContentMirrorStoreStrategy().query(filter, "probe", meta, values);
        final List<String> first = new ArrayList<>();
        final Throwable[] failure = new Throwable[1];
        // Only the worker holds the cursor (and its PathCursor set), so an
        // OutOfMemoryError frees it when the worker ends.
        Thread worker = new Thread(() -> {
            try {
                Cursor cursor = Cursors.newPathCursor(paths, settings);
                while (cursor.hasNext()) {
                    String path = cursor.next().getPath();
                    rows++;
                    chars += path.length();
                    lastLength = path.length();
                    if (first.size() < 4) first.add(path);
                }
            } catch (Throwable t) {
                failure[0] = t;
            }
        });
        long start = System.nanoTime();
        worker.start();
        worker.join(120_000);
        long ms = (System.nanoTime() - start) / 1_000_000;
        boolean alive = worker.isAlive();
        String outcome;
        if (alive) {
            outcome = "running after 120 s";
        } else if (failure[0] == null) {
            outcome = "done";
        } else {
            Throwable t = failure[0];
            failure[0] = null;
            outcome = ex(t);
        }
        line("cycle", shape, outcome + "\trows " + rows + "\tchars " + chars + "\tlast " + lastLength
                + "\tfirst " + esc(String.join(",", first)) + "\tms " + ms);
    }
}
