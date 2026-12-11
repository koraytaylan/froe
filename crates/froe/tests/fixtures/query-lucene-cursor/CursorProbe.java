import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.InitialContent;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.IndexUpdateProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexTracker;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LucenePropertyIndex;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.hybrid.IndexingQueue;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.plugins.memory.PropertyValues;
import org.apache.jackrabbit.oak.query.ast.Operator;
import org.apache.jackrabbit.oak.query.index.FilterImpl;
import org.apache.jackrabbit.oak.spi.commit.CommitContext;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EditorHook;
import org.apache.jackrabbit.oak.spi.commit.SimpleCommitContext;
import org.apache.jackrabbit.oak.spi.query.Cursor;
import org.apache.jackrabbit.oak.spi.query.Filter;
import org.apache.jackrabbit.oak.spi.query.IndexRow;
import org.apache.jackrabbit.oak.spi.query.QueryIndex;
import org.apache.jackrabbit.oak.spi.query.QueryLimits;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.lucene.store.*;

/**
 * The oracle of plan 0013's Lucene-exactness follow-up: Oak 1.90.0 indexes
 * content with its own editors and answers with LucenePropertyIndex itself
 * (getPlans, then query's cursor), over an InitialContent repository whose
 * /oak:index holds only the probe's definition `/oak:index/lucene`
 * (indexRules/nt:base/properties/status {propertyIndex}).
 *
 * Cases:
 *   hybrid     async = [async, sync], status sync = true. The async lane
 *              (IndexUpdateProvider "async") indexes /content/q/n0..n9 into
 *              :data; then one synchronous commit, with the NRT editor
 *              (an indexing queue that drops its documents, as nothing reads
 *              them here) and its PropertyIndexUpdateCallback, adds
 *              n10..n19, changes n1 from b to a and n2 from a to b, and
 *              re-sets n0's a, writing :property-index.
 *   readlimit  async = async; the lane indexes 110000 nodes, all status a.
 *              The filter's read limit is Oak's default, 100000.
 *
 * The final state is copied into a segment store (MemoryStore) and read
 * back from it, so child nodes iterate in segment order.
 *
 * Out: data/ (the :data files), definition.tsv (the definition's
 * properties and every hidden node but :data, written as
 * `N<TAB>relpath` and `P<TAB>relpath<TAB>name<TAB>jcr-type<TAB>array<TAB>
 * values…`), and expected.tsv: per query `query<TAB>value<TAB>under`, its
 * rows `row<TAB>path<TAB>jcr:score`, then `end<TAB>count` or
 * `error<TAB>count<TAB>class<TAB>message`.
 */
public class CursorProbe {
    static final String PATH = "/oak:index/lucene";

    public static void main(String[] a) throws Exception {
        String name = a[0];
        File out = new File(a[1]);
        NodeBuilder initial = EmptyNodeState.EMPTY_NODE.builder();
        new InitialContent().initialize(initial);
        // The registry as a repository holds it: compiled (rep:supertypes,
        // rep:primarySubtypes, …) by the type editor's commit hook.
        NodeBuilder builder = new EditorHook(
                new org.apache.jackrabbit.oak.plugins.nodetype.TypeEditorProvider())
                .processCommit(EmptyNodeState.EMPTY_NODE, initial.getNodeState(), CommitInfo.EMPTY)
                .builder();
        NodeBuilder index = builder.child("oak:index");
        for (String child : index.getChildNodeNames()) {
            index.getChildNode(child).remove();
        }
        NodeBuilder defn = index.child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        boolean hybrid = name.equals("hybrid");
        defn.setProperty("async", hybrid ? Arrays.asList("async", "sync") : Arrays.asList("async"),
                Type.STRINGS);
        NodeBuilder status = defn.child("indexRules").child("nt:base").child("properties").child("status");
        status.setProperty("name", "status");
        status.setProperty("propertyIndex", true);
        if (hybrid) status.setProperty("sync", true);
        NodeBuilder q = builder.child("content").child("q");
        q.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        builder.getChildNode("content").setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        int count = hybrid ? 10 : 110000;
        for (int i = 0; i < count; i++) {
            NodeBuilder n = q.child("n" + i);
            n.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
            n.setProperty("status", hybrid && i % 2 == 1 ? "b" : "a");
        }
        NodeState content = builder.getNodeState();

        // The async lane, from nothing indexed: a reindex into :data.
        LuceneIndexEditorProvider lane = new LuceneIndexEditorProvider();
        NodeState indexed = new EditorHook(new IndexUpdateProvider(lane, "async", false))
                .processCommit(EmptyNodeState.EMPTY_NODE, content, CommitInfo.EMPTY);
        NodeState root = indexed;
        if (hybrid) {
            NodeBuilder next = indexed.builder();
            NodeBuilder nq = next.child("content").child("q");
            for (int i = 10; i < 20; i++) {
                NodeBuilder n = nq.child("n" + i);
                n.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
                n.setProperty("status", i % 2 == 1 ? "b" : "a");
            }
            nq.child("n1").setProperty("status", "a");
            nq.child("n2").setProperty("status", "b");
            nq.child("n0").setProperty("status", "a");
            nq.child("n0").setProperty("touched", true);
            LuceneIndexEditorProvider sync = new LuceneIndexEditorProvider();
            // LuceneDoc is package-private: a proxy stands for the queue.
            sync.setIndexingQueue((IndexingQueue) java.lang.reflect.Proxy.newProxyInstance(
                    IndexingQueue.class.getClassLoader(), new Class<?>[] {IndexingQueue.class},
                    (proxy, method, args) -> method.getReturnType() == boolean.class ? true : null));
            Map<String, Object> info = new HashMap<>();
            info.put(CommitContext.NAME, new SimpleCommitContext());
            root = new EditorHook(new IndexUpdateProvider(sync))
                    .processCommit(indexed, next.getNodeState(), new CommitInfo("probe", null, info));
        }
        // Read back from a segment store, so that every child list
        // iterates in the order a deployment's SegmentNodeStore gives.
        org.apache.jackrabbit.oak.spi.state.NodeStore store =
                org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders.builder(
                        new org.apache.jackrabbit.oak.segment.memory.MemoryStore()).build();
        NodeBuilder copy = store.getRoot().builder();
        for (PropertyState p : root.getProperties()) copy.setProperty(p);
        for (String child : root.getChildNodeNames()) copy.setChildNode(child, root.getChildNode(child));
        store.merge(copy, org.apache.jackrabbit.oak.spi.commit.EmptyHook.INSTANCE, CommitInfo.EMPTY);
        root = store.getRoot();
        NodeState definition = root.getChildNode("oak:index").getChildNode("lucene");
        dump(definition, out);

        IndexTracker tracker = new IndexTracker();
        tracker.update(root);
        LucenePropertyIndex lucene = new LucenePropertyIndex(tracker);
        StringBuilder expected = new StringBuilder();
        if (hybrid) {
            expected.append(query(lucene, root, "a", null));
            expected.append(query(lucene, root, "b", null));
            expected.append(query(lucene, root, "a", "/content/q"));
        } else {
            expected.append(query(lucene, root, "a", null));
        }
        Files.write(new File(out, "expected.tsv").toPath(), expected.toString().getBytes("UTF-8"));
        System.out.print(expected);
    }

    static String query(LucenePropertyIndex lucene, NodeState root, String value, String under) {
        QueryLimits limits = new QueryLimits() {
            public long getLimitInMemory() { return 500000; }
            public long getLimitReads() { return 100000; }
            public boolean getFullTextComparisonWithoutIndex() { return false; }
            public boolean getFailTraversal() { return false; }
        };
        FilterImpl filter = new FilterImpl(null, "probe", limits);
        filter.setMatchesAllTypes(true);
        filter.restrictProperty("status", Operator.EQUAL, PropertyValues.newString(value));
        if (under != null) filter.restrictPath(under, Filter.PathRestriction.ALL_CHILDREN);
        StringBuilder sb = new StringBuilder();
        sb.append("query\t").append(value).append('\t').append(under == null ? "-" : under).append('\n');
        List<QueryIndex.IndexPlan> plans = lucene.getPlans(filter, null, root);
        if (plans.size() != 1) throw new IllegalStateException("plans: " + plans);
        Cursor cursor = lucene.query(plans.get(0), root);
        int rows = 0;
        try {
            while (cursor.hasNext()) {
                IndexRow row = cursor.next();
                rows++;
                // Only the first and last thousand rows of a long answer.
                if (rows <= 1000 || rows > 109000) {
                    sb.append("row\t").append(row.getPath()).append('\t')
                            .append(row.getValue("jcr:score").getValue(Type.DOUBLE)).append('\n');
                }
            }
            sb.append("end\t").append(rows).append('\n');
        } catch (RuntimeException e) {
            sb.append("error\t").append(rows).append('\t').append(e.getClass().getName())
                    .append('\t').append(e.getMessage()).append('\n');
        }
        return sb.toString();
    }

    static void dump(NodeState definition, File out) throws IOException {
        File data = new File(out, "data");
        data.mkdirs();
        LuceneIndexDefinition def = new LuceneIndexDefinition(
                EmptyNodeState.EMPTY_NODE, definition, PATH);
        Directory d = new OakDirectory(definition.builder(), ":data", def, true);
        for (String f : d.listAll()) {
            IndexInput in = d.openInput(f, IOContext.READONCE);
            byte[] bytes = new byte[(int) in.length()];
            in.readBytes(bytes, 0, bytes.length);
            in.close();
            Files.write(new File(data, f).toPath(), bytes);
        }
        d.close();
        StringBuilder sb = new StringBuilder();
        tree(definition, "", sb);
        Files.write(new File(out, "definition.tsv").toPath(), sb.toString().getBytes("UTF-8"));
    }

    static void tree(NodeState node, String path, StringBuilder sb) {
        sb.append("N\t").append(path).append('\n');
        for (PropertyState p : node.getProperties()) {
            sb.append("P\t").append(path).append('\t').append(p.getName()).append('\t')
                    .append(p.getType().tag()).append('\t').append(p.isArray() ? 1 : 0);
            for (String v : p.getValue(Type.STRINGS)) sb.append('\t').append(v);
            sb.append('\n');
        }
        for (String child : node.getChildNodeNames()) {
            if (path.isEmpty() && child.equals(":data")) continue;
            tree(node.getChildNode(child), path.isEmpty() ? child : path + "/" + child, sb);
        }
    }
}
