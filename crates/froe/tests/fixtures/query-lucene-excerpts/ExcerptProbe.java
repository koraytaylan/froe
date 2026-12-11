import java.io.*;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.InitialContent;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.PropertyValue;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.IndexUpdateProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexTracker;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LucenePropertyIndex;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.memory.ArrayBasedBlob;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.plugins.memory.PropertyValues;
import org.apache.jackrabbit.oak.query.ast.Operator;
import org.apache.jackrabbit.oak.query.index.FilterImpl;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EditorHook;
import org.apache.jackrabbit.oak.spi.query.Cursor;
import org.apache.jackrabbit.oak.spi.query.IndexRow;
import org.apache.jackrabbit.oak.spi.query.QueryIndex;
import org.apache.jackrabbit.oak.spi.query.QueryLimits;
import org.apache.jackrabbit.oak.spi.query.fulltext.FullTextContains;
import org.apache.jackrabbit.oak.spi.query.fulltext.FullTextParser;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.lucene.store.*;

/**
 * The oracle of task 1359 of plan 0013 (QI §6.2, §8.5 #1-#5): Oak 1.90.0
 * indexes the case's content with its own editors (the async lane writing
 * :data from nothing) under `/oak:index/lucene`, then answers each query
 * with LucenePropertyIndex.getPlans and query themselves, the filter
 * carrying the full-text constraint and one `rep:excerpt` restriction per
 * column, as SelectorImpl.createFilter adds them. Each row's columns are
 * read through IndexRow.getValue, and a non-null `rep:excerpt` value is
 * also passed through SimpleExcerptProvider.getExcerpt(PropertyValue), the
 * OAK-318 path of ResultRowImpl (#5).
 *
 * Cases:
 *   fallback  jcr:title {propertyIndex, analyzed, nodeScopeIndex} and
 *             jcr:data {nodeScopeIndex}: nothing is useInExcerpt, so only
 *             a binary's extracted :fulltext is stored (QI §8.5 #1).
 *   stored    jcr:title, description and tags {analyzed, nodeScopeIndex,
 *             useInExcerpt} (title also propertyIndex): the postings
 *             highlighter, the property path and the mixed quirk (#2-#4).
 *
 * The final state is copied into a segment store (MemoryStore) and read
 * back from it, so child nodes iterate in segment order.
 *
 * Out: data/ (the :data files), definition.tsv (as CursorProbe writes it,
 * the root as `/`),
 * and expected.tsv: per query `query<TAB>property or -<TAB>text<TAB>
 * columns joined by |`, then per row `row<TAB>path`, each column
 * `col<TAB>name<TAB>V<escaped value>` or `col<TAB>name<TAB>N` (null), the
 * OAK-318 value `oak318<TAB><escaped>`, then `end<TAB>count` or
 * `error<TAB>count<TAB>class<TAB>message`. Escaping: every UTF-16 unit
 * outside printable ASCII, and `\`, as `\\uXXXX`.
 */
public class ExcerptProbe {
    static final String PATH = "/oak:index/lucene";

    static final String STORY = "Once upon a time there was a small village near the forest. "
            + "The villagers kept chickens, geese and a few goats behind wooden fences. "
            + "One night the quick brown fox crept past the sleeping dog, slipped under the gate "
            + "and took a hen. In the morning the farmer found feathers everywhere & swore he would "
            + "catch the thief </before> winter came.";

    static final String LONG = "Rivers carry water from the mountains to the sea, and along the way "
            + "they shape valleys, feed forests and give towns their reason to exist. "
            + "Near the delta a red fox hunts at dusk while foxes elsewhere sleep in dens dug into "
            + "the soft banks. Fishermen say the fox is clever; farmers say the fox is a thief. "
            + "Both agree that the river decides everything in the end.";

    public static void main(String[] a) throws Exception {
        String name = a[0];
        File out = new File(a[1]);
        NodeBuilder initial = EmptyNodeState.EMPTY_NODE.builder();
        new InitialContent().initialize(initial);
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
        defn.setProperty("async", Arrays.asList("async"), Type.STRINGS);
        NodeBuilder props = defn.child("indexRules").child("nt:base").child("properties");
        builder.child("content").setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        NodeBuilder c = builder.getChildNode("content").child("e");
        c.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        List<String[]> queries = new ArrayList<>();
        if (name.equals("fallback")) {
            NodeBuilder title = props.child("title");
            title.setProperty("name", "jcr:title");
            title.setProperty("propertyIndex", true);
            title.setProperty("analyzed", true);
            title.setProperty("nodeScopeIndex", true);
            NodeBuilder data = props.child("data");
            data.setProperty("name", "jcr:data");
            data.setProperty("nodeScopeIndex", true);
            binary(c.child("bin"), STORY);
            node(c.child("plain")).setProperty("jcr:title", "Another fox story");
            NodeBuilder both = binary(c.child("both"), "fox and hound / fox & co <x> 'quoted' \"double\"");
            both.setProperty("jcr:title", "Nothing here");
            binary(c.child("long"), LONG);
            queries.add(new String[] {null, "fox", "rep:excerpt"});
            queries.add(new String[] {null, "fox", "rep:excerpt(.)"});
            queries.add(new String[] {null, "fox", "rep:excerpt", "rep:excerpt(jcr:title)"});
            queries.add(new String[] {null, "fox", "rep:excerpt(jcr:title)"});
            queries.add(new String[] {null, "fo*", "rep:excerpt"});
            queries.add(new String[] {null, "\"brown fox\"", "rep:excerpt"});
            queries.add(new String[] {null, "hound OR farmer", "rep:excerpt"});
            queries.add(new String[] {null, "fox", "rep:excerptX"});
        } else {
            for (String[] p : new String[][] {{"title", "jcr:title"}, {"desc", "description"},
                    {"tags", "tags"}}) {
                NodeBuilder d = props.child(p[0]);
                d.setProperty("name", p[1]);
                if (p[0].equals("title")) d.setProperty("propertyIndex", true);
                d.setProperty("analyzed", true);
                d.setProperty("nodeScopeIndex", true);
                d.setProperty("useInExcerpt", true);
            }
            NodeBuilder n1 = node(c.child("n1"));
            n1.setProperty("jcr:title", "The quick brown fox / jumps over the lazy dog");
            n1.setProperty("description", "A fox. Another sentence about nothing at all.");
            node(c.child("n2")).setProperty("jcr:title", "fox fox");
            node(c.child("n3")).setProperty("tags", Arrays.asList("red fox", "blue fox"), Type.STRINGS);
            NodeBuilder n4 = node(c.child("n4"));
            n4.setProperty("jcr:title", "x");
            n4.setProperty("description", LONG);
            node(c.child("n5")).setProperty("jcr:title", "Tom & Jerry's \"fox\" <b>bold</b>");
            queries.add(new String[] {"jcr:title", "fox", "rep:excerpt(jcr:title)"});
            queries.add(new String[] {null, "fox", "rep:excerpt"});
            queries.add(new String[] {null, "fox", "rep:excerpt", "rep:excerpt(jcr:title)"});
            queries.add(new String[] {null, "fox", "rep:excerpt(description)"});
            queries.add(new String[] {null, "fox", "rep:excerpt(tags)"});
            queries.add(new String[] {null, "fox", "rep:excerpt(jcr:title)", "rep:excerpt(description)"});
            queries.add(new String[] {null, "fox*", "rep:excerpt"});
            queries.add(new String[] {null, "fox", "rep:excerpt(full:jcr:title)"});
            queries.add(new String[] {null, "fox", "rep:excerpt(.)", "rep:excerpt"});
            queries.add(new String[] {null, "quick OR dog OR river", "rep:excerpt"});
            queries.add(new String[] {null, "\"red fox\"", "rep:excerpt", "rep:excerpt(tags)"});
        }
        NodeState content = builder.getNodeState();

        // Tika cannot detect a text binary's encoding on this flat class
        // path (the bundle's embedded detectors are missing), so the
        // binaries' text is handed over as pre-extracted text, which the
        // lane consults when it reindexes: each blob's UTF-8 content.
        org.apache.jackrabbit.oak.plugins.index.search.ExtractedTextCache cache =
                new org.apache.jackrabbit.oak.plugins.index.search.ExtractedTextCache(0, 0);
        cache.setExtractedTextProvider((propertyPath, blob) -> {
            try (InputStream in = blob.getNewStream()) {
                return new org.apache.jackrabbit.oak.plugins.index.fulltext.ExtractedText(
                        org.apache.jackrabbit.oak.plugins.index.fulltext.ExtractedText.ExtractionResult.SUCCESS,
                        new String(in.readAllBytes(), StandardCharsets.UTF_8));
            }
        });
        LuceneIndexEditorProvider lane = new LuceneIndexEditorProvider(null, cache);
        NodeState root = new EditorHook(new IndexUpdateProvider(lane, "async", false))
                .processCommit(EmptyNodeState.EMPTY_NODE, content, CommitInfo.EMPTY);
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
        for (String[] q : queries) {
            expected.append(query(lucene, root, q));
        }
        Files.write(new File(out, "expected.tsv").toPath(), expected.toString().getBytes("UTF-8"));
        System.out.print(expected);
    }

    static NodeBuilder node(NodeBuilder n) {
        n.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        return n;
    }

    static NodeBuilder binary(NodeBuilder n, String text) {
        node(n);
        n.setProperty("jcr:mimeType", "text/plain");
        n.setProperty("jcr:encoding", "UTF-8");
        n.setProperty("jcr:data", new ArrayBasedBlob(text.getBytes(StandardCharsets.UTF_8)), Type.BINARY);
        return n;
    }

    static String query(LucenePropertyIndex lucene, NodeState root, String[] q) throws Exception {
        QueryLimits limits = new QueryLimits() {
            public long getLimitInMemory() { return 500000; }
            public long getLimitReads() { return 100000; }
            public boolean getFullTextComparisonWithoutIndex() { return false; }
            public boolean getFailTraversal() { return false; }
        };
        FilterImpl filter = new FilterImpl(null, "probe", limits);
        filter.setMatchesAllTypes(true);
        filter.setFullTextConstraint(new FullTextContains(q[0], q[1], FullTextParser.parse(q[0], q[1])));
        List<String> columns = Arrays.asList(q).subList(2, q.length);
        for (String column : columns) {
            filter.restrictProperty("rep:excerpt", Operator.EQUAL, PropertyValues.newString(column));
        }
        StringBuilder sb = new StringBuilder();
        sb.append("query\t").append(q[0] == null ? "-" : q[0]).append('\t').append(escape(q[1]))
                .append('\t').append(String.join("|", columns)).append('\n');
        List<QueryIndex.IndexPlan> plans = lucene.getPlans(filter, null, root);
        if (plans.size() != 1) throw new IllegalStateException("plans: " + plans);
        Method oak318 = Class.forName("org.apache.jackrabbit.oak.query.SimpleExcerptProvider")
                .getDeclaredMethod("getExcerpt", PropertyValue.class);
        oak318.setAccessible(true);
        Cursor cursor = lucene.query(plans.get(0), root);
        int rows = 0;
        try {
            while (cursor.hasNext()) {
                IndexRow row = cursor.next();
                rows++;
                sb.append("row\t").append(row.getPath()).append('\n');
                for (String column : columns) {
                    PropertyValue value = row.getValue(column);
                    sb.append("col\t").append(column).append('\t')
                            .append(value == null ? "N" : "V" + escape(value.getValue(Type.STRING)))
                            .append('\n');
                }
                PropertyValue excerpt = row.getValue("rep:excerpt");
                if (columns.contains("rep:excerpt") && excerpt != null) {
                    PropertyValue wrapped = (PropertyValue) oak318.invoke(null, excerpt);
                    sb.append("oak318\t").append(escape(wrapped.getValue(Type.STRING))).append('\n');
                }
            }
            sb.append("end\t").append(rows).append('\n');
        } catch (RuntimeException e) {
            sb.append("error\t").append(rows).append('\t').append(e.getClass().getName())
                    .append('\t').append(e.getMessage()).append('\n');
        }
        return sb.toString();
    }

    static String escape(String text) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            char ch = text.charAt(i);
            if (ch >= ' ' && ch <= '~' && ch != '\\') {
                sb.append(ch);
            } else {
                sb.append(String.format("\\u%04x", (int) ch));
            }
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
        // The stored fields, for the record (stderr).
        org.apache.lucene.index.IndexReader reader = org.apache.lucene.index.DirectoryReader.open(d);
        for (int doc = 0; doc < reader.maxDoc(); doc++) {
            for (org.apache.lucene.index.IndexableField field : reader.document(doc).getFields()) {
                System.err.println("stored\t" + doc + "\t" + field.name() + "\t"
                        + escape(String.valueOf(field.stringValue())));
            }
        }
        reader.close();
        d.close();
        StringBuilder sb = new StringBuilder();
        tree(definition, "", sb);
        Files.write(new File(out, "definition.tsv").toPath(), sb.toString().getBytes("UTF-8"));
    }

    static void tree(NodeState node, String path, StringBuilder sb) {
        sb.append("N\t").append(path.isEmpty() ? "/" : path).append('\n');
        for (PropertyState p : node.getProperties()) {
            sb.append("P\t").append(path.isEmpty() ? "/" : path).append('\t').append(p.getName()).append('\t')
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
