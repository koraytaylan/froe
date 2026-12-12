import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.InitialContent;
import org.apache.jackrabbit.oak.api.Blob;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.PropertyValue;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.IndexUpdateProvider;
import org.apache.jackrabbit.oak.plugins.index.aggregate.AggregateIndex;
import org.apache.jackrabbit.oak.plugins.index.aggregate.SimpleNodeAggregator;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexTracker;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndex;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.memory.ArrayBasedBlob;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.plugins.memory.PropertyValues;
import org.apache.jackrabbit.oak.plugins.memory.StringBasedBlob;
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
 * The oracle of plan 0013's compatVersion 1 follow-up 2 (QI §3.9): Oak
 * 1.90.0 indexes the case's content with its own editors (the async lane
 * writing :data and :suggest-data from nothing) under the compatVersion 1
 * definition `/oak:index/v1`, then answers each query with oak-core's
 * AggregateIndex over oak-lucene's LuceneIndex, with Sling's aggregator
 * (`nt:file` -> `jcr:content`), or with the LuceneIndex alone, whose
 * spellcheck and suggest rows the aggregation drops.
 *
 * Rules (nt:base): `text` {nodeScopeIndex, useInSpellcheck, useInSuggest}
 * and `jcr:data` {nodeScopeIndex}, whose extracted text is the only stored
 * `:fulltext` a V1 definition writes.
 *
 * Cases:
 *   words    the default analyzer: a non-empty excerpt from a file's
 *            binary, spellcheck and suggest words (a spellcheck word must
 *            be a whole `:suggest` value, `hello`, as its re-check is a
 *            phrase on `:suggest`, whose terms are the whole values; `help`
 *            is suggested but dropped), native values given as
 *            strings, as CAST binaries (StringBasedBlob, whose toString()
 *            is the string) and as a bound binary (the segment store's
 *            blob, whose toString() is a record id).
 *   short    a custom analyzer (Standard, LowerCase, Length 4-100). The
 *            `:spellcheck` field is not analyzed with it, so `cat` is a
 *            term there and the suggestion for `catz`; the re-check
 *            analyzes `cat` with the definition's analyzer, which drops
 *            it: no token, `searcher.search(null, 100)`'s exception.
 *
 * The final state is copied into a segment store (MemoryStore) and read
 * back from it, so child nodes iterate in segment order.
 *
 * Out: data/ and suggest/ (the :data and :suggest-data files),
 * definition.tsv (the definition but those two, as CursorProbe writes it),
 * content.tsv (the /content subtree, binaries left out), and expected.tsv:
 * per query `query<TAB>kind<TAB>text<TAB>native<TAB>excerpt`, kind
 * `aggregate` (AggregateIndex) or `lucene` (LuceneIndex), native `-` or
 * `S:`/`C:`/`B:` (string, CAST binary, bound binary) and its text,
 * excerpt `1` when `rep:excerpt IS NOT NULL` is restricted; then
 * `plan<TAB>description` (`-` for a bound binary, whose record id is
 * fresh), per row `row<TAB>path<TAB>jcr:score<TAB>virtual`, then
 * `col<TAB>name<TAB>value` for rep:excerpt (when asked) and, on a virtual
 * row, rep:spellcheck() and rep:suggest(); then `end<TAB>count` or
 * `error<TAB>count<TAB>class<TAB>message`. Values are escaped: every
 * UTF-16 unit outside printable ASCII, and `\`, as `\\uXXXX`.
 */
public class CompatProbe {
    static final String PATH = "/oak:index/v1";

    static final String STORY = "Once upon a time there was a small village near the forest. "
            + "The villagers kept chickens, geese and a few goats behind wooden fences. "
            + "One night the quick brown fox crept past the sleeping dog, slipped under the gate "
            + "and took a hen. In the morning the farmer found feathers everywhere & swore he would "
            + "catch the <thief> before winter came. Another fox was seen much later, near the end.";

    static final String MLT = "mlt?stream.body=hello world&mlt.fl=:fulltext&mlt.mindf=1&mlt.mintf=1";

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
        NodeBuilder defn = index.child("v1");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 1L);
        defn.setProperty("async", Arrays.asList("async"), Type.STRINGS);
        NodeBuilder props = defn.child("indexRules").child("nt:base").child("properties");
        NodeBuilder text = props.child("text");
        text.setProperty("name", "text");
        text.setProperty("nodeScopeIndex", true);
        text.setProperty("useInSpellcheck", true);
        text.setProperty("useInSuggest", true);
        NodeBuilder data = props.child("data");
        data.setProperty("name", "jcr:data");
        data.setProperty("nodeScopeIndex", true);
        boolean shortWords = name.equals("short");
        if (shortWords) {
            NodeBuilder analyzer = defn.child("analyzers").child("default");
            analyzer.child("tokenizer").setProperty("name", "Standard");
            NodeBuilder filters = analyzer.child("filters");
            filters.child("LowerCase");
            NodeBuilder length = filters.child("Length");
            length.setProperty("min", "4");
            length.setProperty("max", "100");
            filters.setProperty(":childOrder", Arrays.asList("LowerCase", "Length"), Type.NAMES);
        }
        builder.child("content").setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        NodeBuilder f = node(builder.getChildNode("content").child("f"));
        List<String[]> queries = new ArrayList<>();
        if (shortWords) {
            node(f.child("n1")).setProperty("text", "cat");
            node(f.child("n2")).setProperty("text", "hello");
            queries.add(new String[] {"lucene", "hello", "S:spellcheck?term=catz", "0"});
            queries.add(new String[] {"aggregate", "hello", "S:spellcheck?term=catz", "0"});
            queries.add(new String[] {"lucene", "hello", "S:spellcheck?term=helo", "0"});
        } else {
            NodeBuilder file = f.child("file1");
            file.setProperty("jcr:primaryType", "nt:file", Type.NAME);
            NodeBuilder content = node(file.child("jcr:content"));
            content.setProperty("jcr:mimeType", "text/plain");
            content.setProperty("jcr:encoding", "UTF-8");
            content.setProperty("jcr:data",
                    new ArrayBasedBlob(STORY.getBytes(StandardCharsets.UTF_8)), Type.BINARY);
            node(f.child("n1")).setProperty("text", "hello");
            node(f.child("n2")).setProperty("text", "the quick brown fox");
            node(f.child("n3")).setProperty("text", "help with the helmet");
            queries.add(new String[] {"aggregate", "fox", "-", "1"});
            queries.add(new String[] {"aggregate", "hello OR fox", "-", "1"});
            queries.add(new String[] {"lucene", "fox", "-", "1"});
            queries.add(new String[] {"lucene", "hello", "S:spellcheck?term=helo", "0"});
            queries.add(new String[] {"lucene", "hello", "C:spellcheck?term=helo", "0"});
            queries.add(new String[] {"lucene", "hello", "S:suggest?term=hel", "0"});
            queries.add(new String[] {"lucene", "hello", "C:suggest?term=hel", "0"});
            queries.add(new String[] {"lucene", "hello", "S:" + MLT, "0"});
            queries.add(new String[] {"lucene", "hello", "C:" + MLT, "0"});
            queries.add(new String[] {"lucene", "hello", "C:text:fox", "0"});
            queries.add(new String[] {"lucene", "hello", "B:" + MLT, "0"});
        }
        NodeState content = builder.getNodeState();

        // As ExcerptProbe: Tika cannot detect a text binary's encoding on
        // this flat class path, so each blob's UTF-8 content is handed
        // over as pre-extracted text.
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
        NodeState definition = root.getChildNode("oak:index").getChildNode("v1");
        dump(definition, out);
        StringBuilder tree = new StringBuilder();
        tree(root.getChildNode("content"), "", tree, true);
        Files.write(new File(out, "content.tsv").toPath(), tree.toString().getBytes("UTF-8"));
        // A bound binary: the segment store's own blob.
        Blob bound = store.createBlob(new ByteArrayInputStream(MLT.getBytes(StandardCharsets.UTF_8)));

        IndexTracker tracker = new IndexTracker();
        tracker.update(root);
        LuceneIndex lucene = new LuceneIndex(tracker,
                new SimpleNodeAggregator().newRuleWithName("nt:file", Arrays.asList("jcr:content")));
        AggregateIndex aggregate = new AggregateIndex(lucene);
        StringBuilder expected = new StringBuilder();
        for (String[] q : queries) {
            expected.append(query(q[0].equals("lucene") ? lucene : aggregate, root, q, bound));
        }
        Files.write(new File(out, "expected.tsv").toPath(), expected.toString().getBytes("UTF-8"));
        System.out.print(expected);
    }

    static NodeBuilder node(NodeBuilder n) {
        n.setProperty("jcr:primaryType", "nt:unstructured", Type.NAME);
        return n;
    }

    static String query(QueryIndex.AdvancedQueryIndex index, NodeState root, String[] q, Blob bound)
            throws Exception {
        QueryLimits limits = new QueryLimits() {
            public long getLimitInMemory() { return 500000; }
            public long getLimitReads() { return 100000; }
            public boolean getFullTextComparisonWithoutIndex() { return false; }
            public boolean getFailTraversal() { return false; }
        };
        // The admin session reads every path.
        FilterImpl filter = new FilterImpl(null, "probe", limits) {
            @Override
            public boolean isAccessible(String path) {
                return true;
            }
        };
        filter.setMatchesAllTypes(true);
        filter.setFullTextConstraint(new FullTextContains(null, q[1], FullTextParser.parse(null, q[1])));
        String nativeValue = q[2];
        if (!nativeValue.equals("-")) {
            String body = nativeValue.substring(2);
            PropertyValue value;
            switch (nativeValue.charAt(0)) {
                case 'S': value = PropertyValues.newString(body); break;
                case 'C': value = PropertyValues.newBinary(new StringBasedBlob(body)); break;
                default: value = PropertyValues.newBinary(bound); break;
            }
            filter.restrictProperty("native*lucene", Operator.EQUAL, value);
        }
        boolean excerpt = q[3].equals("1");
        if (excerpt) {
            filter.restrictProperty("rep:excerpt", Operator.NOT_EQUAL, null);
        }
        StringBuilder sb = new StringBuilder();
        sb.append("query\t").append(q[0]).append('\t').append(escape(q[1])).append('\t')
                .append(escape(nativeValue)).append('\t').append(q[3]).append('\n');
        List<QueryIndex.IndexPlan> plans = index.getPlans(filter, null, root);
        if (plans.size() != 1) throw new IllegalStateException("plans: " + plans);
        QueryIndex.IndexPlan plan = plans.get(0);
        String description;
        try {
            description = nativeValue.startsWith("B:") ? "-"
                    : escape(index.getPlanDescription(plan, root));
        } catch (RuntimeException e) {
            description = "!" + e.getClass().getName() + ": " + escape(String.valueOf(e.getMessage()));
        }
        sb.append("plan\t").append(description).append('\n');
        int rows = 0;
        try {
            Cursor cursor = index.query(plan, root);
            while (cursor.hasNext()) {
                IndexRow row = cursor.next();
                rows++;
                sb.append("row\t").append(row.getPath()).append('\t')
                        .append(row.getValue("jcr:score").getValue(Type.DOUBLE)).append('\t')
                        .append(row.isVirtualRow() ? 1 : 0).append('\n');
                List<String> columns = new ArrayList<>();
                if (excerpt) columns.add("rep:excerpt");
                if (row.isVirtualRow()) {
                    columns.add("rep:spellcheck()");
                    columns.add("rep:suggest()");
                }
                for (String column : columns) {
                    PropertyValue value = row.getValue(column);
                    sb.append("col\t").append(column).append('\t')
                            .append(value == null ? "N" : "V" + escape(value.getValue(Type.STRING)))
                            .append('\n');
                }
            }
            sb.append("end\t").append(rows).append('\n');
        } catch (RuntimeException e) {
            sb.append("error\t").append(rows).append('\t').append(e.getClass().getName())
                    .append('\t').append(escape(String.valueOf(e.getMessage()))).append('\n');
        }
        return sb.toString();
    }

    static String escape(String text) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            char ch = text.charAt(i);
            if (ch < 0x20 || ch > 0x7e || ch == '\\') {
                sb.append(String.format("\\u%04x", (int) ch));
            } else {
                sb.append(ch);
            }
        }
        return sb.toString();
    }

    static void dump(NodeState definition, File out) throws IOException {
        LuceneIndexDefinition def = new LuceneIndexDefinition(
                EmptyNodeState.EMPTY_NODE, definition, PATH);
        for (String[] dir : new String[][] {{":data", "data"}, {":suggest-data", "suggest"}}) {
            if (!definition.hasChildNode(dir[0])) continue;
            File target = new File(out, dir[1]);
            target.mkdirs();
            Directory d = new OakDirectory(definition.builder(), dir[0], def, true);
            for (String f : d.listAll()) {
                IndexInput in = d.openInput(f, IOContext.READONCE);
                byte[] bytes = new byte[(int) in.length()];
                in.readBytes(bytes, 0, bytes.length);
                in.close();
                Files.write(new File(target, f).toPath(), bytes);
            }
            d.close();
        }
        StringBuilder sb = new StringBuilder();
        tree(definition, "", sb, false);
        Files.write(new File(out, "definition.tsv").toPath(), sb.toString().getBytes("UTF-8"));
    }

    static void tree(NodeState node, String path, StringBuilder sb, boolean content) {
        sb.append("N\t").append(path).append('\n');
        for (PropertyState p : node.getProperties()) {
            if (p.getType().tag() == Type.BINARY.tag()) continue;
            sb.append("P\t").append(path).append('\t').append(p.getName()).append('\t')
                    .append(p.getType().tag()).append('\t').append(p.isArray() ? 1 : 0);
            for (String v : p.getValue(Type.STRINGS)) sb.append('\t').append(v);
            sb.append('\n');
        }
        for (String child : node.getChildNodeNames()) {
            if (!content && path.isEmpty() && (child.equals(":data") || child.equals(":suggest-data"))) {
                // The directory's own properties (lastUpdated) are kept.
                PropertyState updated = node.getChildNode(child).getProperty("lastUpdated");
                sb.append("D\t").append(child).append('\t')
                        .append(updated == null ? "-" : updated.getValue(Type.STRING)).append('\n');
                continue;
            }
            tree(node.getChildNode(child), path.isEmpty() ? child : path + "/" + child, sb, content);
        }
    }
}
