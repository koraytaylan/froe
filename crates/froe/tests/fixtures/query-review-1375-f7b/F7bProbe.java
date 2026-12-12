import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import javax.jcr.*;
import javax.jcr.query.*;
import org.apache.jackrabbit.commons.cnd.CndImporter;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProvider;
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

/*
 * Plan 0013, task 1375 review finding F7b: what the JCR caller of the
 * image's Oak 1.90.0 sees when a type node's jcr:nodeTypeName is not a
 * NAME (NodeStateNodeTypeInfo.getNodeTypeName() is then null).
 *   types ... qe:Plain (no index names it), qe:Odd (in the nodetype
 *             index, a property index's declaringNodeTypes and a Lucene
 *             indexRule) and the mixin qe:Tag, each with its
 *             jcr:nodeTypeName rewritten as a STRING past the hooks
 *   base  ... nt:base's jcr:nodeTypeName rewritten the same way
 * Lines: case \t phase \t statement => rows | exception chain, then the
 * innermost exception's top frames.
 */
public class F7bProbe {
    static final StringBuilder out = new StringBuilder();
    static Session session;
    static SegmentNodeStore ns;

    static final String CND = "<qe = 'http://example.com/qe'>\n"
            + "[qe:Plain] > nt:unstructured\n"
            + "[qe:PlainChild] > qe:Plain\n"
            + "[qe:Odd] > nt:unstructured\n"
            + "[qe:OddChild] > qe:Odd\n"
            + "[qe:Tag] mixin\n";

    public static void main(String[] a) throws Exception {
        String mode = a[0];
        File dir = Files.createTempDirectory("f7b").toFile();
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
        setup(mode.equals("indexed"));
        switch (mode) {
            case "types": types(); break;
            case "base": base(); break;
            case "indexed": indexed(); break;
            default: throw new IllegalArgumentException(mode);
        }
        Files.write(Paths.get(a[1]), out.toString().getBytes(StandardCharsets.UTF_8));
        System.out.print(out);
        session.logout();
        System.exit(0);
    }

    static void setup(boolean indexed) throws Exception {
        CndImporter.registerNodeTypes(new StringReader(CND), session);
        Node root = session.getRootNode();
        Node c = root.addNode("c", "nt:unstructured");
        for (String[] n : new String[][] {
                {"p1", "qe:Plain"}, {"p2", "qe:PlainChild"},
                {"o1", "qe:Odd"}, {"o2", "qe:OddChild"}, {"u", "nt:unstructured"}}) {
            Node node = c.addNode(n[0], n[1]);
            node.setProperty("p", "x");
            node.setProperty("q", "x");
            node.setProperty("r", "x");
        }
        c.getNode("u").addMixin("qe:Tag");
        c.getNode("p1").addMixin("qe:Tag");
        Node idx = root.getNode("oak:index");
        Node p = idx.addNode("pidx", "oak:QueryIndexDefinition");
        p.setProperty("type", "property");
        p.setProperty("propertyNames", new String[] {"p"}, PropertyType.NAME);
        p.setProperty("reindex", true);
        Node q = idx.addNode("pdecl", "oak:QueryIndexDefinition");
        q.setProperty("type", "property");
        q.setProperty("propertyNames", new String[] {"q"}, PropertyType.NAME);
        q.setProperty("declaringNodeTypes", new String[] {"qe:Odd", "qe:Tag", "nt:base"}, PropertyType.NAME);
        q.setProperty("reindex", true);
        Node l = idx.addNode("lodd", "oak:QueryIndexDefinition");
        l.setProperty("type", "lucene");
        l.setProperty("compatVersion", 2L);
        l.setProperty("reindex", true);
        Node rules = l.addNode("indexRules", "nt:unstructured");
        for (String t : new String[] {"qe:Odd", "qe:Tag", "nt:base"}) {
            Node prop = rules.addNode(t, "nt:unstructured")
                    .addNode("properties", "nt:unstructured").addNode("r", "nt:unstructured");
            prop.setProperty("name", "r");
            prop.setProperty("propertyIndex", true);
        }
        Node nodetype = idx.getNode("nodetype");
        List<Value> declared = new ArrayList<>();
        if (nodetype.hasProperty("declaringNodeTypes")) {
            declared.addAll(Arrays.asList(nodetype.getProperty("declaringNodeTypes").getValues()));
        }
        line("setup", "nodetype", "declaringNodeTypes " + declared.size());
        declared.add(session.getValueFactory().createValue("qe:Odd", PropertyType.NAME));
        declared.add(session.getValueFactory().createValue("qe:Tag", PropertyType.NAME));
        if (indexed) {
            // A supertype of qe:Odd and qe:Plain: the nodetype index then
            // serves them, and reads the selector's type sets.
            declared.add(session.getValueFactory().createValue("nt:unstructured", PropertyType.NAME));
            // A Lucene rule that indexes jcr:primaryType and jcr:mixinTypes,
            // so the request adds the selector's types as terms.
            Node lt = idx.addNode("ltype", "oak:QueryIndexDefinition");
            lt.setProperty("type", "lucene");
            lt.setProperty("compatVersion", 2L);
            lt.setProperty("reindex", true);
            Node props = lt.addNode("indexRules", "nt:unstructured").addNode("nt:base", "nt:unstructured")
                    .addNode("properties", "nt:unstructured");
            for (String[] pr : new String[][] {{"s", "s"}, {"pt", "jcr:primaryType"}, {"mt", "jcr:mixinTypes"}}) {
                Node prop = props.addNode(pr[0], "nt:unstructured");
                prop.setProperty("name", pr[1]);
                prop.setProperty("propertyIndex", true);
            }
            for (Node n : new Node[] {c.getNode("o1"), c.getNode("o2"), c.getNode("p1"), c.getNode("u")}) {
                n.setProperty("s", "x");
            }
        }
        nodetype.setProperty("declaringNodeTypes", declared.toArray(new Value[0]));
        nodetype.setProperty("reindex", true);
        session.save();
    }

    /** Rewrites each type's jcr:nodeTypeName as a STRING, past the hooks. */
    static void breakTypes(String... names) throws Exception {
        NodeBuilder root = ns.getRoot().builder();
        NodeBuilder types = root.child("jcr:system").child("jcr:nodeTypes");
        for (String name : names) {
            NodeBuilder type = types.getChildNode(name);
            line("setup", "break", name + " exists=" + type.exists() + " was "
                    + type.getProperty("jcr:nodeTypeName"));
            type.setProperty("jcr:nodeTypeName", name, Type.STRING);
        }
        ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
        session.refresh(false);
    }

    static void each(String id, String language, String statement) {
        query(id, language, statement);
        query(id + "-explain", language, "explain " + statement);
    }

    static void types() throws Exception {
        // Before: the same queries over intact types.
        for (String t : new String[] {"qe:Plain", "qe:Odd", "qe:Tag"}) {
            each("intact " + t, Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "]");
        }
        breakTypes("qe:Plain", "qe:Odd", "qe:Tag");
        for (String t : new String[] {"qe:Plain", "qe:Odd", "qe:Tag"}) {
            each(t + " select", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "]");
            each(t + " p", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [p] = 'x'");
            each(t + " q", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [q] = 'x'");
            each(t + " r", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [r] = 'x'");
            each(t + " star", Query.JCR_SQL2, "SELECT * FROM [" + t + "] AS s WHERE s.[p] = 'x'");
            each(t + " xpath", Query.XPATH, "//element(*, " + t + ")");
            each(t + " xpath p", Query.XPATH, "//element(*, " + t + ")[@p = 'x']");
            each(t + " join", Query.JCR_SQL2, "SELECT [a].[jcr:path] FROM [" + t
                    + "] AS a INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(a, b)");
            each(t + " sql", "sql", "select * from " + t + " where p = 'x'");
            each(t + " name", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE NAME() = 'o1'");
        }
        // The subtype, whose own name is intact.
        each("qe:OddChild select", Query.JCR_SQL2, "SELECT [jcr:path] FROM [qe:OddChild]");
        each("nt:unstructured", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:unstructured] WHERE [q] = 'x'");
        line("# end", "", "");
    }

    static void indexed() throws Exception {
        for (String t : new String[] {"qe:Plain", "qe:Odd", "qe:Tag"}) {
            each("intact " + t, Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "]");
            each("intact " + t + " s", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [s] = 'x'");
        }
        breakTypes("qe:Plain", "qe:Odd", "qe:Tag");
        for (String t : new String[] {"qe:Plain", "qe:Odd", "qe:Tag"}) {
            each(t + " select", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "]");
            each(t + " s", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [s] = 'x'");
            each(t + " p", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [p] = 'x'");
            each(t + " or", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t + "] WHERE [p] = 'x' OR [q] = 'y'");
            each(t + " union", Query.JCR_SQL2, "SELECT [jcr:path] FROM [" + t
                    + "] WHERE [p] = 'x' UNION SELECT [jcr:path] FROM [nt:unstructured] WHERE [q] = 'x'");
            each(t + " xpath", Query.XPATH, "//element(*, " + t + ")");
            query(t + " measure", Query.JCR_SQL2, "measure SELECT [jcr:path] FROM [" + t + "]");
        }
        line("# end", "", "");
    }

    static void base() throws Exception {
        breakTypes("nt:base");
        each("base select", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:base] WHERE ISDESCENDANTNODE('/c')");
        each("base p", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:base] WHERE [p] = 'x'");
        each("base q", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:base] WHERE [q] = 'x'");
        each("base r", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:base] WHERE [r] = 'x'");
        each("base star", Query.JCR_SQL2, "SELECT * FROM [nt:base] AS s WHERE s.[p] = 'x'");
        each("base xpath", Query.XPATH, "/jcr:root/c//*[@p = 'x']");
        each("base unstructured", Query.JCR_SQL2, "SELECT [jcr:path] FROM [nt:unstructured] WHERE [p] = 'x'");
        line("# end", "", "");
    }

    static void query(String id, String language, String statement) {
        String phase = "create";
        try {
            QueryManager qm = session.getWorkspace().getQueryManager();
            javax.jcr.query.Query q = qm.createQuery(statement, language);
            phase = "execute";
            QueryResult result = q.execute();
            phase = "columns";
            String[] columns = result.getColumnNames();
            phase = "iterate";
            StringBuilder rows = new StringBuilder(String.join(",", columns)).append(" ::");
            RowIterator it = result.getRows();
            while (it.hasNext()) {
                Row row = it.nextRow();
                rows.append(" |");
                for (Value v : row.getValues()) {
                    rows.append(' ').append(v == null ? "null" : v.getString());
                }
            }
            line(id, "rows", statement + " => " + rows);
        } catch (Throwable t) {
            line(id, phase, statement + " => " + chain(t));
        }
    }

    static String chain(Throwable t) {
        StringBuilder s = new StringBuilder();
        Throwable last = t;
        while (t != null) {
            if (s.length() > 0) s.append(" <- ");
            s.append(t.getClass().getName()).append(": ").append(t.getMessage());
            last = t;
            t = t.getCause();
        }
        StackTraceElement[] frames = last.getStackTrace();
        for (int i = 0; i < Math.min(6, frames.length); i++) {
            s.append("\n    at ").append(frames[i]);
        }
        return s.toString();
    }

    static void line(String id, String phase, String text) {
        out.append(id).append('\t').append(phase).append('\t').append(escape(text).stripTrailing()).append('\n');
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
}
