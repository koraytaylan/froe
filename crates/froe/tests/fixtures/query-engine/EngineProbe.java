import java.io.File;
import java.io.IOException;
import java.lang.reflect.Constructor;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.function.Consumer;
import javax.jcr.*;
import javax.jcr.query.*;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.api.PropertyValue;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.index.cursor.Cursors;
import org.apache.jackrabbit.oak.plugins.index.search.spi.query.FulltextIndex;
import org.apache.jackrabbit.oak.plugins.memory.MemoryNodeStore;
import org.apache.jackrabbit.oak.query.QueryValidator;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.blob.MemoryBlobStore;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EmptyHook;
import org.apache.jackrabbit.oak.spi.query.Cursor;
import org.apache.jackrabbit.oak.spi.query.Filter;
import org.apache.jackrabbit.oak.spi.query.IndexRow;
import org.apache.jackrabbit.oak.spi.query.QueryIndex;
import org.apache.jackrabbit.oak.spi.query.QueryIndexProvider;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.jackrabbit.oak.spi.state.NodeStore;

/**
 * The oracle of the plan 0013 engine follow-up (to task 1338): what Oak
 * 1.90.0 of the pinned image throws, and where, for
 *
 *   validator-*  QueryValidator.init over a segment store's pattern node
 *                missing `comment` or `failQuery` or holding odd types,
 *                called directly and as the repository start calls it
 *                (Oak.java:791);
 *   tie-*        QueryImpl.getBestSelectorExecutionPlan's tie-break between
 *                two advanced plans of exactly equal cost when a plan name
 *                is null (a compatVersion 1 LuceneIndex plan), through JCR;
 *   row-*        FulltextIndex's IndexResultRow.getValue for the columns it
 *                computes only when read (score explanation, suggestion,
 *                excerpt, facets).
 *
 * Usage: EngineProbe cases OUT. A line is `id <TAB> phase <TAB> outcome`:
 * the phase is `execute`, `iterate` or `read` for a throw (the exception
 * chain, `class: message` joined by ` <- `), or `ok` with what was
 * answered. Every char outside printable ASCII, and `\`, is `\\uXXXX`.
 */
public class EngineProbe {
    static final StringBuilder out = new StringBuilder();

    public static void main(String[] a) throws Exception {
        validator();
        tie();
        rows();
        Files.write(Paths.get(a[1]), out.toString().getBytes(StandardCharsets.UTF_8));
    }

    static void line(String id, String phase, String outcome) {
        out.append(id).append('\t').append(phase).append('\t').append(escape(outcome).stripTrailing()).append('\n');
    }

    static String escape(String s) {
        StringBuilder b = new StringBuilder();
        for (char c : s.toCharArray()) {
            if (c < 0x20 || c > 0x7e || c == '\\') {
                b.append(String.format("\\u%04x", (int) c));
            } else {
                b.append(c);
            }
        }
        return b.toString();
    }

    static String chain(Throwable t) {
        StringBuilder b = new StringBuilder();
        for (Throwable e = t; e != null; e = e.getCause()) {
            if (b.length() > 0) {
                b.append(" <- ");
            }
            b.append(e.getClass().getName()).append(": ").append(e.getMessage());
            if (e.getCause() == e) {
                break;
            }
        }
        return b.toString();
    }

    // --- validator ---------------------------------------------------------

    /**
     * A segment store (the image's own kind: its property states read as
     * `SegmentPropertyState`s) holding the pattern node `k`.
     */
    static NodeStore validatorStore(Consumer<NodeBuilder> pattern) throws Exception {
        File dir = Files.createTempDirectory("validator").toFile();
        FileStore fs = FileStoreBuilder.fileStoreBuilder(dir)
                .withBlobStore(new MemoryBlobStore()).build();
        NodeStore store = SegmentNodeStoreBuilders.builder(fs).build();
        NodeBuilder root = store.getRoot().builder();
        NodeBuilder definitions = root.child("oak:index");
        definitions.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        NodeBuilder validator = definitions.child("queryValidator");
        validator.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        NodeBuilder k = validator.child("k");
        k.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        pattern.accept(k);
        store.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
        return store;
    }

    static void validatorCase(String id, Consumer<NodeBuilder> pattern, String statement)
            throws Exception {
        QueryValidator validator = new QueryValidator();
        try {
            validator.init(validatorStore(pattern));
        } catch (Throwable t) {
            line(id, "init", chain(t));
            return;
        }
        try {
            validator.checkStatement(statement);
            line(id, "ok", "passes " + validator.getJson());
        } catch (Throwable t) {
            line(id, "check", chain(t));
        }
    }

    static void validator() throws Exception {
        validatorCase("validator-no-comment", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("failQuery", true);
        }, "x");
        validatorCase("validator-no-fail-query", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", "c");
        }, "x");
        validatorCase("validator-neither", k -> k.setProperty("pattern", "x"), "x");
        validatorCase("validator-comment-array", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", Arrays.asList("a", "b"), Type.STRINGS);
            k.setProperty("failQuery", true);
        }, "x");
        validatorCase("validator-fail-query-array", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", "c");
            k.setProperty("failQuery", Arrays.asList(true, false), Type.BOOLEANS);
        }, "x");
        validatorCase("validator-fail-query-string-yes", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", "c");
            k.setProperty("failQuery", "yes");
        }, "x");
        validatorCase("validator-fail-query-string-true", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", "c");
            k.setProperty("failQuery", "TRUE");
        }, "x");
        validatorCase("validator-fail-query-long", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", "c");
            k.setProperty("failQuery", 1L);
        }, "x");
        validatorCase("validator-comment-long", k -> {
            k.setProperty("pattern", "x");
            k.setProperty("comment", 7L);
            k.setProperty("failQuery", true);
        }, "x");
        // The repository start: Oak.createContentRepository calls init.
        try {
            NodeStore store = validatorStore(k -> {
                k.setProperty("pattern", "x");
                k.setProperty("failQuery", true);
            });
            Repository repository = new Jcr(new Oak(store)).createRepository();
            line("validator-start-no-comment", "ok", "started " + repository.getClass().getName());
        } catch (Throwable t) {
            line("validator-start-no-comment", "start", chain(t));
            StringBuilder trace = new StringBuilder();
            for (StackTraceElement e : t.getStackTrace()) {
                if (trace.length() > 400) {
                    break;
                }
                trace.append(e).append(" / ");
            }
            line("validator-start-no-comment-trace", "start", trace.toString());
        }
    }

    // --- tie-break -----------------------------------------------------------

    /** An advanced index giving one plan of cost 1 + 10 x 1 named `planName`. */
    static class TieIndex implements QueryIndex, QueryIndex.AdvancedQueryIndex {
        final String indexName;
        final String planName;
        final long entries;

        TieIndex(String indexName, String planName, long entries) {
            this.indexName = indexName;
            this.planName = planName;
            this.entries = entries;
        }

        @Override
        public double getMinimumCost() {
            return 1;
        }

        @Override
        public double getCost(Filter filter, NodeState rootState) {
            throw new UnsupportedOperationException();
        }

        @Override
        public Cursor query(Filter filter, NodeState rootState) {
            throw new UnsupportedOperationException();
        }

        @Override
        public String getPlan(Filter filter, NodeState rootState) {
            throw new UnsupportedOperationException();
        }

        @Override
        public String getIndexName() {
            return indexName;
        }

        @Override
        public List<QueryIndex.IndexPlan> getPlans(Filter filter,
                List<QueryIndex.OrderEntry> sortOrder, NodeState rootState) {
            return Collections.singletonList(new QueryIndex.IndexPlan.Builder()
                    .setCostPerExecution(1).setCostPerEntry(1)
                    .setEstimatedEntryCount(entries)
                    .setPlanName(planName).setFilter(filter).build());
        }

        @Override
        public String getPlanDescription(QueryIndex.IndexPlan plan, NodeState root) {
            return indexName + " plan " + plan.getPlanName();
        }

        @Override
        public Cursor query(QueryIndex.IndexPlan plan, NodeState rootState) {
            return Cursors.newPathCursor(new ArrayList<String>(), plan.getFilter().getQueryLimits());
        }
    }

    /** Whether the tie indexes are offered: not while the repository starts. */
    static boolean offered;

    static void tieCase(String id, String statement, TieIndex... indexes) {
        offered = false;
        QueryIndexProvider provider = root ->
                offered ? Arrays.asList(indexes) : Collections.<QueryIndex>emptyList();
        Session session;
        try {
            Repository repository = new Jcr(new Oak(new MemoryNodeStore()))
                    .with(provider).createRepository();
            session = repository.login(new SimpleCredentials("admin", "admin".toCharArray()));
        } catch (Throwable t) {
            line(id, "start", chain(t));
            return;
        }
        offered = true;
        QueryResult result;
        try {
            result = session.getWorkspace().getQueryManager()
                    .createQuery(statement, Query.JCR_SQL2).execute();
        } catch (Throwable t) {
            line(id, "execute", chain(t));
            session.logout();
            return;
        }
        try {
            StringBuilder rows = new StringBuilder();
            RowIterator it = result.getRows();
            while (it.hasNext()) {
                Row row = it.nextRow();
                for (Value v : row.getValues()) {
                    rows.append(v == null ? "null" : v.getString()).append(" | ");
                }
            }
            line(id, "ok", rows.toString());
        } catch (Throwable t) {
            line(id, "iterate", chain(t));
        }
        session.logout();
    }

    static void tie() {
        String select = "SELECT * FROM [nt:base] WHERE [x] = 1";
        tieCase("tie-null-second", select,
                new TieIndex("first", "a", 10), new TieIndex("second", null, 10));
        tieCase("tie-null-first", select,
                new TieIndex("first", null, 10), new TieIndex("second", "b", 10));
        tieCase("tie-both-null", select,
                new TieIndex("first", null, 10), new TieIndex("second", null, 10));
        tieCase("tie-named", "EXPLAIN " + select,
                new TieIndex("first", "b", 10), new TieIndex("second", "a", 10));
        tieCase("tie-null-unequal", "EXPLAIN " + select,
                new TieIndex("first", "a", 10), new TieIndex("second", null, 11));
        tieCase("tie-explain-null-second", "EXPLAIN " + select,
                new TieIndex("first", "a", 10), new TieIndex("second", null, 10));
        tieCase("tie-measure-null-second", "MEASURE " + select,
                new TieIndex("first", "a", 10), new TieIndex("second", null, 10));
    }

    // --- lazily computed index columns --------------------------------------

    static IndexRow resultRow(FulltextIndex.FulltextResultRow row) throws Exception {
        IndexRow pathRow = new IndexRow() {
            @Override
            public boolean isVirtualRow() {
                return false;
            }

            @Override
            public String getPath() {
                return row.path;
            }

            @Override
            public PropertyValue getValue(String columnName) {
                return null;
            }
        };
        Class<?> type = Class.forName(
                "org.apache.jackrabbit.oak.plugins.index.search.spi.query.FulltextIndex$IndexResultRow");
        Constructor<?> constructor = type.getDeclaredConstructor(IndexRow.class,
                FulltextIndex.FulltextResultRow.class, String.class, int.class);
        constructor.setAccessible(true);
        return (IndexRow) constructor.newInstance(pathRow, row, "", 10);
    }

    static void read(String id, FulltextIndex.FulltextResultRow row, String column) {
        try {
            PropertyValue value = resultRow(row).getValue(column);
            line(id, "ok", value == null ? "null" : value.getValue(Type.STRING));
        } catch (Throwable t) {
            line(id, "read", chain(t));
        }
    }

    static void rows() {
        FulltextIndex.FulltextResultRow plain = new FulltextIndex.FulltextResultRow(
                "/a", 1.5, null, null, null);
        read("row-explanation-null", plain, "oak:scoreExplanation");
        read("row-suggest-on-document", plain, "rep:suggest()");
        read("row-spellcheck-on-document", plain, "rep:spellcheck()");
        read("row-excerpt-null-map", plain, "rep:excerpt");
        read("row-excerpt-property-null-map", plain, "rep:excerpt(text)");
        read("row-facet-no-provider", plain, "rep:facet(kind)");
        read("row-score", plain, "jcr:score");
        FulltextIndex.FulltextResultRow excerpted = new FulltextIndex.FulltextResultRow(
                "/a", 1.5, Collections.emptyMap(), null, "explained");
        read("row-excerpt-missing-key", excerpted, "rep:excerpt(text)");
        read("row-explanation", excerpted, "oak:scoreExplanation");
        FulltextIndex.FulltextResultRow suggestion = new FulltextIndex.FulltextResultRow("hello", 3L);
        read("row-virtual-explanation", suggestion, "oak:scoreExplanation");
        read("row-virtual-excerpt", suggestion, "rep:excerpt");
        read("row-virtual-suggest", suggestion, "rep:suggest()");
        FulltextIndex.FulltextResultRow failingIo = new FulltextIndex.FulltextResultRow(
                "/a", 1.5, null, (n, column) -> {
                    throw new IOException("unreadable facets");
                }, null);
        read("row-facet-io-exception", failingIo, "rep:facet(kind)");
        FulltextIndex.FulltextResultRow failingRuntime = new FulltextIndex.FulltextResultRow(
                "/a", 1.5, null, (n, column) -> {
                    throw new IllegalStateException("bad facets");
                }, null);
        read("row-facet-runtime-exception", failingRuntime, "rep:facet(kind)");
    }
}
