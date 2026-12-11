import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.function.Consumer;
import javax.jcr.*;
import javax.jcr.query.*;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.api.Blob;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProvider;
import org.apache.jackrabbit.oak.plugins.memory.PropertyStates;
import org.apache.jackrabbit.oak.segment.SegmentBlob;
import org.apache.jackrabbit.oak.segment.SegmentNodeStore;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.blob.MemoryBlobStore;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EmptyHook;
import org.apache.jackrabbit.oak.spi.commit.Observer;
import org.apache.jackrabbit.oak.spi.query.QueryIndexProvider;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;

/**
 * The oracle of the plan 0013 probe-and-exact follow-up (tasks 1329, 1336,
 * 1337): a real Oak 1.90.0 repository of the pinned image (oak-jcr's `Jcr`
 * over a segment store whose large binaries go to a blob store, plus the
 * synchronous Lucene providers), queried through JCR's QueryManager.
 *
 * Usage:
 *   ExactProbe cases OUT             every case below, one TSV line each
 *   ExactProbe depth FROM STEP TO OUT
 *                                    NodeTypeIndexLookup.isIndexed's
 *                                    recursion: ISDESCENDANTNODE paths of
 *                                    FROM, FROM+STEP, ... elements, in this
 *                                    JVM, until the first StackOverflowError
 *
 * The committed outputs: `run.sh -- cases out/cases.tsv`;
 * `-- depth 1000 1000 8000 out/depth-coarse.tsv` (a fresh JVM);
 * `-- depth 100 100 8000 out/depth-default.tsv` (JIT-warmed by its steps);
 * `-Xint -- depth 250 250 8000 out/depth-xint.tsv` (cut off by the run's
 * timeout); `-- depth D 1 D out/depth-cold-D.tsv` (one query per JVM).
 *
 * A case line is `id <TAB> phase <TAB> outcome`: the phase is `execute` or
 * `iterate` for a throw (the exception chain, `class: message` joined by
 * ` <- `) and `rows` for an answer (EXPLAIN's plan, or each row's selector
 * paths). Every char outside printable ASCII, and `\`, is `\\uXXXX`.
 *
 * Hidden properties and definition properties JCR cannot store with the
 * wanted type are written through the NodeStore with an empty commit hook,
 * so no editor rewrites them.
 */
public class ExactProbe {
    static SegmentNodeStore ns;
    static Session session;
    static final StringBuilder out = new StringBuilder();

    public static void main(String[] a) throws Exception {
        File dir = Files.createTempDirectory("exact").toFile();
        FileStore fs = FileStoreBuilder.fileStoreBuilder(dir)
                .withBlobStore(new MemoryBlobStore()).build();
        ns = SegmentNodeStoreBuilders.builder(fs).build();
        LuceneIndexProvider lucene = new LuceneIndexProvider();
        Jcr jcr = new Jcr(new Oak(ns))
                .with((QueryIndexProvider) lucene)
                .with((Observer) lucene)
                .with(new LuceneIndexEditorProvider());
        Repository repository = jcr.createRepository();
        session = repository.login(new SimpleCredentials("admin", "admin".toCharArray()));
        content();
        if (a[0].equals("depth")) {
            depth(Integer.parseInt(a[1]), Integer.parseInt(a[2]), Integer.parseInt(a[3]), a[4]);
        } else {
            cases();
            Files.write(Paths.get(a[1]), out.toString().getBytes(StandardCharsets.UTF_8));
        }
        System.out.print(out);
        session.logout();
        System.exit(0);
    }

    // ------------------------------------------------------------ setup --

    static void content() throws Exception {
        Node root = session.getRootNode();
        Node content = root.addNode("content", "nt:unstructured");
        Node na = content.addNode("a", "nt:unstructured");
        na.setProperty("p", "x");
        na.setProperty("foo", "ab");
        na.setProperty("text", "hello world");
        Node nb = content.addNode("b", "nt:unstructured");
        nb.setProperty("foo", "cd");
        Node file = content.addNode("f", "nt:file");
        Node res = file.addNode("jcr:content", "nt:resource");
        res.setProperty("jcr:data", session.getValueFactory().createBinary(
                new ByteArrayInputStream("data".getBytes(StandardCharsets.UTF_8))));
        Node index = root.getNode("oak:index");
        Node foo = index.addNode("foo", "oak:QueryIndexDefinition");
        foo.setProperty("type", "property");
        foo.setProperty("propertyNames", new String[] {"foo"}, PropertyType.NAME);
        foo.setProperty("reindex", true);
        Node luc = index.addNode("luc", "oak:QueryIndexDefinition");
        luc.setProperty("type", "lucene");
        luc.setProperty("compatVersion", 2L);
        luc.setProperty("reindex", true);
        Node text = luc.addNode("indexRules", "nt:unstructured")
                .addNode("nt:base", "nt:unstructured")
                .addNode("properties", "nt:unstructured")
                .addNode("text", "nt:unstructured");
        text.setProperty("name", "text");
        text.setProperty("propertyIndex", true);
        text.setProperty("analyzed", true);
        text.setProperty("useInSpellcheck", true);
        text.setProperty("nodeScopeIndex", true);
        session.save();
        // The counter's data, as an async run would have left it.
        raw(b -> {
            NodeBuilder counter = b.child("oak:index").child("counter");
            counter.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
            counter.setProperty("type", "counter");
            NodeBuilder data = counter.child(":index");
            data.setProperty(":cnt", 5000L);
            data.child("content").setProperty(":cnt", 1000L);
        });
        // The node-type index answers nt:file only, so a [nt:unstructured]
        // selector makes isIndexed recurse.
        raw(b -> b.child("oak:index").child("nodetype").setProperty(
                "declaringNodeTypes", Arrays.asList("nt:file"), Type.NAMES));
        out.append("#\tnodetype\t").append(escape(
                properties("/oak:index/nodetype"))).append('\n');
        out.append("#\tcounter\t").append(escape(
                properties("/oak:index/counter"))).append('\n');
    }

    static String properties(String path) {
        NodeBuilder b = ns.getRoot().builder();
        for (String e : path.substring(1).split("/")) b = b.getChildNode(e);
        StringBuilder s = new StringBuilder();
        for (PropertyState p : b.getProperties()) {
            s.append(p.getName()).append('=').append(p.getType()).append(':')
                    .append(p.isArray() ? p.getValue(Type.STRINGS).toString()
                            : p.getType() == Type.BINARY ? "<binary>" : p.getValue(Type.STRING))
                    .append(' ');
        }
        return s.toString();
    }

    /** A change through the NodeStore, with no editor. */
    static void raw(Consumer<NodeBuilder> change) throws Exception {
        NodeBuilder b = ns.getRoot().builder();
        change.accept(b);
        ns.merge(b, EmptyHook.INSTANCE, CommitInfo.EMPTY);
        session.refresh(false);
    }

    static NodeBuilder at(NodeBuilder b, String path) {
        for (String e : path.substring(1).split("/")) b = b.child(e);
        return b;
    }

    static Blob blob(String text, int repeat) throws IOException {
        byte[] one = text.getBytes(StandardCharsets.UTF_8);
        byte[] bytes = new byte[one.length * repeat];
        for (int i = 0; i < repeat; i++) System.arraycopy(one, 0, bytes, i * one.length, one.length);
        Blob blob = ns.createBlob(new ByteArrayInputStream(bytes));
        return blob;
    }

    static String describe(Blob blob) {
        SegmentBlob s = (SegmentBlob) blob;
        return "external=" + s.isExternal() + " id=" + s.getBlobId() + " length=" + s.length();
    }

    /** One property set raw, the query run, the property restored. */
    static void withProperty(String id, String path, PropertyState p, String... statements)
            throws Exception {
        PropertyState[] old = new PropertyState[1];
        raw(b -> {
            NodeBuilder n = at(b, path);
            old[0] = n.getProperty(p.getName());
            n.setProperty(p);
        });
        for (int i = 0; i < statements.length; i++) {
            query(statements.length == 1 ? id : id + "/" + i, statements[i]);
        }
        raw(b -> {
            NodeBuilder n = at(b, path);
            if (old[0] == null) {
                n.removeProperty(p.getName());
            } else {
                n.setProperty(old[0]);
            }
        });
    }

    // ------------------------------------------------------------ query --

    static void query(String id, String statement) {
        String phase = "execute";
        try {
            session.refresh(false);
            QueryManager qm = session.getWorkspace().getQueryManager();
            javax.jcr.query.Query q = qm.createQuery(statement, javax.jcr.query.Query.JCR_SQL2);
            QueryResult result = q.execute();
            phase = "iterate";
            String[] selectors = result.getSelectorNames();
            StringBuilder rows = new StringBuilder();
            RowIterator it = result.getRows();
            while (it.hasNext()) {
                Row row = it.nextRow();
                if (rows.length() > 0) rows.append(" | ");
                if (statement.startsWith("EXPLAIN")) {
                    rows.append(row.getValue("plan").getString());
                } else {
                    String[] columns = result.getColumnNames();
                    for (int i = 0; i < selectors.length; i++) {
                        if (i > 0) rows.append(',');
                        rows.append(row.getPath(selectors[i]));
                    }
                    for (String c : columns) {
                        if (c.startsWith("rep:spellcheck") || c.contains("/")) {
                            Value v = row.getValue(c);
                            rows.append(' ').append(c).append('=')
                                    .append(v == null ? "null" : v.getString());
                        }
                    }
                }
            }
            line(id, "rows", statement + " => " + rows);
        } catch (Throwable t) {
            line(id, phase, statement + " => " + chain(t));
        }
    }

    static String chain(Throwable t) {
        StringBuilder s = new StringBuilder();
        while (t != null) {
            if (s.length() > 0) s.append(" <- ");
            s.append(t.getClass().getName()).append(": ").append(t.getMessage());
            if (t instanceof StackOverflowError) break;
            t = t.getCause();
        }
        return s.toString();
    }

    static void line(String id, String phase, String text) {
        out.append(id).append('\t').append(phase).append('\t').append(escape(text)).append('\n');
    }

    static String escape(String text) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c >= 0x20 && c < 0x7f && c != '\\') {
                b.append(c);
            } else {
                b.append(String.format("\\u%04x", (int) c));
            }
        }
        return b.toString();
    }

    // ------------------------------------------------------------ cases --

    static final String TRAVERSE = "SELECT * FROM [nt:base] AS s WHERE ISDESCENDANTNODE(s, '/content')";
    static final String MIRROR = "SELECT * FROM [nt:base] AS s WHERE s.[foo] = 'ab' AND ISDESCENDANTNODE(s, '/content')";
    static final String WHOLE = "SELECT * FROM [nt:base] AS s WHERE s.[zzz] = 1";
    static final String FILES = "SELECT * FROM [nt:file] AS s";

    static void cases() throws Exception {
        counters();
        valuePatterns();
        binaryDefinitions();
        helpfulTexts();
    }

    /** Gap 1: NodeCounter.getCombinedCountIfAvailable's getValue(Type.LONG). */
    static void counters() throws Exception {
        query("counter/baseline/traverse", "EXPLAIN " + TRAVERSE);
        query("counter/baseline/mirror", "EXPLAIN " + MIRROR);
        query("counter/baseline/whole", "EXPLAIN " + WHOLE);
        Map<String, PropertyState> values = new LinkedHashMap<>();
        values.put("string-abc", PropertyStates.createProperty(":cnt", "abc"));
        values.put("string-space", PropertyStates.createProperty(":cnt", " 5"));
        values.put("string-12", PropertyStates.createProperty(":cnt", "12"));
        values.put("string-empty", PropertyStates.createProperty(":cnt", ""));
        values.put("longs", PropertyStates.createProperty(":cnt", Arrays.asList(1L, 2L), Type.LONGS));
        values.put("longs-one", PropertyStates.createProperty(":cnt", Arrays.asList(7L), Type.LONGS));
        values.put("longs-none", PropertyStates.createProperty(":cnt", Collections.<Long>emptyList(), Type.LONGS));
        values.put("double", PropertyStates.createProperty(":cnt", 2.7d));
        values.put("decimal", PropertyStates.createProperty(":cnt", new java.math.BigDecimal("3.9"), Type.DECIMAL));
        values.put("date", PropertyStates.createProperty(":cnt", "2020-01-01T00:00:00.000Z", Type.DATE));
        values.put("date-bad", PropertyStates.createProperty(":cnt", "nope", Type.DATE));
        values.put("boolean", PropertyStates.createProperty(":cnt", true));
        values.put("name", PropertyStates.createProperty(":cnt", "n", Type.NAME));
        values.put("binary-7", PropertyStates.createProperty(":cnt", blob("7", 1), Type.BINARY));
        values.put("binary-zz", PropertyStates.createProperty(":cnt", blob("zé", 1), Type.BINARY));
        Blob external = blob("a", 20000);
        line("counter/external-blob", "info", describe(external));
        values.put("binary-external", PropertyStates.createProperty(":cnt", external, Type.BINARY));
        for (Map.Entry<String, PropertyState> e : values.entrySet()) {
            withProperty("counter/content/" + e.getKey(), "/oak:index/counter/:index/content",
                    e.getValue(), "EXPLAIN " + TRAVERSE, "EXPLAIN " + MIRROR, TRAVERSE);
        }
        withProperty("counter/root/string-abc", "/oak:index/counter/:index",
                PropertyStates.createProperty(":cnt", "abc"), "EXPLAIN " + WHOLE, "EXPLAIN " + MIRROR);
        // `:count` is read after `:cnt`; both bad: `:cnt`'s text.
        withProperty("counter/content/old-count", "/oak:index/counter/:index/content",
                PropertyStates.createProperty(":count", "old"), "EXPLAIN " + TRAVERSE);
        // The target node's own count (a content node carrying `:cnt`).
        withProperty("counter/target/string-abc", "/content",
                PropertyStates.createProperty(":cnt", "own"), "EXPLAIN " + TRAVERSE);
    }

    /** Gap 3: value patterns failing while matching. */
    static void valuePatterns() throws Exception {
        query("pattern/baseline", "EXPLAIN " + FILES);
        withProperty("pattern/nodetype/grapheme", "/oak:index/nodetype",
                PropertyStates.createProperty("valuePattern", "nt:fil(?=e)\\b{g}e"),
                "EXPLAIN " + FILES, FILES);
        withProperty("pattern/nodetype/include-long", "/oak:index/nodetype",
                PropertyStates.createProperty("valueIncludedPrefixes", 5L),
                "EXPLAIN " + FILES, FILES);
        withProperty("pattern/nodetype/exclude-long", "/oak:index/nodetype",
                PropertyStates.createProperty("valueExcludedPrefixes", 5L),
                "EXPLAIN " + FILES, FILES);
        withProperty("pattern/property/grapheme", "/oak:index/foo",
                PropertyStates.createProperty("valuePattern", "a(?=b)\\b{g}b"),
                "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[foo] = 'ab'");
        withProperty("pattern/property/include-long", "/oak:index/foo",
                PropertyStates.createProperty("valueIncludedPrefixes", 5L),
                "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[foo] = 'ab'",
                "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[foo] >= 'ab' AND s.[foo] <= 'ac'");
    }

    /** Gap 4: definition properties stored as BINARY. */
    static void binaryDefinitions() throws Exception {
        Blob external = blob("property", 4000);
        line("binary/external-blob", "info", describe(external));
        withProperty("binary/type/inline", "/oak:index/nodetype",
                PropertyStates.createProperty("type", blob("property", 1), Type.BINARY),
                "EXPLAIN " + FILES);
        withProperty("binary/type/external", "/oak:index/nodetype",
                PropertyStates.createProperty("type", external, Type.BINARY),
                "EXPLAIN " + FILES, FILES);
        withProperty("binary/propertyNames/inline", "/oak:index/nodetype",
                PropertyStates.createProperty("propertyNames",
                        Arrays.asList(blob("jcr:primaryType", 1), blob("jcr:mixinTypes", 1)),
                        Type.BINARIES),
                "EXPLAIN " + FILES);
        withProperty("binary/propertyNames/external", "/oak:index/nodetype",
                PropertyStates.createProperty("propertyNames", external, Type.BINARY),
                "EXPLAIN " + FILES);
        withProperty("binary/declaringNodeTypes/inline", "/oak:index/nodetype",
                PropertyStates.createProperty("declaringNodeTypes", blob("nt:file", 1), Type.BINARY),
                "EXPLAIN " + FILES);
        withProperty("binary/declaringNodeTypes/external", "/oak:index/nodetype",
                PropertyStates.createProperty("declaringNodeTypes", external, Type.BINARY),
                "EXPLAIN " + FILES);
        String tagged = "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[foo] = 'ab' OPTION(INDEX TAG x)";
        withProperty("binary/tags/inline", "/oak:index/foo",
                PropertyStates.createProperty("tags", blob("x", 1), Type.BINARY), tagged);
        withProperty("binary/tags/external", "/oak:index/foo",
                PropertyStates.createProperty("tags", external, Type.BINARY), tagged);
        withProperty("binary/type/property-index", "/oak:index/foo",
                PropertyStates.createProperty("type", blob("property", 1), Type.BINARY),
                "EXPLAIN SELECT * FROM [nt:base] AS s WHERE s.[foo] = 'ab'");
    }

    /** Gap 5: the helpful NullPointerException texts. */
    static void helpfulTexts() throws Exception {
        String ref = "EXPLAIN SELECT * FROM [nt:base] AS s WHERE ";
        query("npe/reference/ab", ref + "PROPERTY(s.[a], 'Reference') < 'x' AND PROPERTY(s.[b], 'Reference') = 'y'");
        query("npe/reference/ba", ref + "PROPERTY(s.[b], 'Reference') < 'x' AND PROPERTY(s.[a], 'Reference') = 'y'");
        query("npe/reference/weak-ab", ref + "PROPERTY(s.[a], 'WeakReference') < 'x' AND PROPERTY(s.[b], 'WeakReference') = 'y'");
        query("npe/reference/weak-ba", ref + "PROPERTY(s.[b], 'WeakReference') < 'x' AND PROPERTY(s.[a], 'WeakReference') = 'y'");
        query("npe/reference/not-null", ref + "PROPERTY(s.[a], 'Reference') IS NOT NULL AND PROPERTY(s.[b], 'Reference') = 'y'");
        query("npe/reference/equal", ref + "PROPERTY(s.[b], 'Reference') = 'y'");
        String outer = "SELECT * FROM [nt:unstructured] AS a LEFT OUTER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) ";
        String within = " WHERE ISDESCENDANTNODE(a, '/content')";
        query("npe/same-node", outer + "WHERE ISDESCENDANTNODE(a, '/content') AND (ISSAMENODE(b, '/content/a/x') OR a.[p] = 'nope')");
        query("npe/join/child-of-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISCHILDNODE(b, c)" + within);
        query("npe/join/parent-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISCHILDNODE(c, b)" + within);
        query("npe/join/descendant-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISDESCENDANTNODE(b, c)" + within);
        query("npe/join/ancestor-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISDESCENDANTNODE(c, b)" + within);
        query("npe/join/same-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISSAMENODE(b, c)" + within);
        query("npe/join/same-other-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISSAMENODE(c, b)" + within);
        query("npe/join/same-path-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISSAMENODE(c, b, [x])" + within);
        query("npe/join/same-path-left-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON ISSAMENODE(b, c, [x])" + within);
        query("npe/join/equi-null", outer + "LEFT OUTER JOIN [nt:unstructured] AS c ON b.[p] = c.[p]" + within);
        query("npe/virtual/fulltext", "SELECT * FROM [nt:base] AS s WHERE CONTAINS(s.[text], 'hello')");
        query("npe/virtual/explain", "EXPLAIN SELECT [rep:spellcheck()] FROM [nt:base] AS s WHERE SPELLCHECK('helo')");
        query("npe/virtual/baseline", "SELECT [rep:spellcheck()] FROM [nt:base] AS s WHERE SPELLCHECK('helo')");
        query("npe/virtual/baseline-world", "SELECT [rep:spellcheck()] FROM [nt:base] AS s WHERE SPELLCHECK('wordl')");
        query("npe/virtual/parent", "SELECT [rep:spellcheck()], s.[../x] FROM [nt:base] AS s WHERE SPELLCHECK('helo')");
        query("npe/virtual/grandparent", "SELECT [rep:spellcheck()], s.[../../x] FROM [nt:base] AS s WHERE SPELLCHECK('helo')");
        query("npe/virtual/child", "SELECT [rep:spellcheck()], s.[c/x] FROM [nt:base] AS s WHERE SPELLCHECK('helo')");
    }

    // ------------------------------------------------------------ depth --

    static void depth(int from, int step, int to, String file) throws Exception {
        for (int d = from; d <= to; d += step) {
            StringBuilder path = new StringBuilder();
            for (int i = 0; i < d; i++) path.append("/a");
            String statement = "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, ["
                    + path + "])";
            long start = System.nanoTime();
            String outcome;
            boolean overflow = false;
            try {
                QueryManager qm = session.getWorkspace().getQueryManager();
                QueryResult result = qm.createQuery(statement, javax.jcr.query.Query.JCR_SQL2).execute();
                RowIterator it = result.getRows();
                int n = 0;
                while (it.hasNext()) { it.nextRow(); n++; }
                outcome = "rows=" + n;
            } catch (Throwable t) {
                Throwable c = t;
                while (c != null && !(c instanceof StackOverflowError)) c = c.getCause();
                overflow = c != null;
                outcome = overflow ? "StackOverflowError" : chain(t);
            }
            long ms = (System.nanoTime() - start) / 1_000_000;
            out.append(d).append('\t').append(escape(outcome)).append('\t').append(ms).append(" ms\n");
            Files.write(Paths.get(file), out.toString().getBytes(StandardCharsets.UTF_8));
            System.out.println(d + "\t" + outcome + "\t" + ms + " ms");
            if (overflow) break;
        }
    }
}
