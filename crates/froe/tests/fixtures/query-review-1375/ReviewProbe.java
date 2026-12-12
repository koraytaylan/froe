import java.io.*;
import java.util.*;
import javax.jcr.*;
import javax.jcr.query.*;

import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.api.PropertyValue;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.memory.PropertyStates;
import org.apache.jackrabbit.oak.plugins.memory.PropertyValues;
import org.apache.jackrabbit.oak.plugins.value.OakValue;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.commit.EmptyHook;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeStore;

/*
 * Plan 0013, task 1375's review findings: what the JCR caller of the
 * image's Oak 1.90.0 sees (a JCR repository over a segment store, as
 * P2.java of probe follow-up 2 builds it).
 *   bin  ... F2: a BINARY bind value made by ValueFactory.createValue(text,
 *            BINARY): its blob, and its text as QueryManagerImpl.convertMap
 *            hands it to the engine
 *   q    ... F2/F3/F5 and E1/E2: queries; columns, each row's values,
 *            or the exception and the stage it was thrown in
 * (E1/E2 run before F5's index, whose valuePattern fails every later
 * save.)
 * Lines: tag \t case \t outcome. Exceptions print class: message, then
 * each cause as " || cause class: message".
 */
public class ReviewProbe {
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

    /** Creates the query, binds in order, executes and iterates. */
    static void query(Session s, String id, String sql, Map<String, Value> binds) {
        String stage = "create";
        try {
            Query q = s.getWorkspace().getQueryManager().createQuery(sql, Query.JCR_SQL2);
            stage = "bind";
            for (Map.Entry<String, Value> e : binds.entrySet()) q.bindValue(e.getKey(), e.getValue());
            stage = "execute";
            QueryResult r = q.execute();
            stage = "getRows";
            line("q", id, "columns " + String.join(",", r.getColumnNames()));
            RowIterator rows = r.getRows();
            stage = "iterate";
            int n = 0;
            while (rows.hasNext()) {
                Row row = rows.nextRow();
                n++;
                StringBuilder b = new StringBuilder("row");
                for (Value v : row.getValues()) {
                    b.append(" | ").append(v == null ? "null" : esc(v.getString()));
                }
                line("q", id, b.toString());
            }
            line("q", id, "done " + n);
        } catch (Throwable t) {
            line("q", id, "exception " + stage + " " + ex(t));
        }
    }

    public static void main(String[] args) throws Exception {
        File base = new File(args[0]);
        out = new PrintStream(new FileOutputStream(new File(base, "out.tsv")), true, "UTF-8");
        FileStore fs = FileStoreBuilder.fileStoreBuilder(new File(base, "segmentstore")).build();
        NodeStore ns = SegmentNodeStoreBuilders.builder(fs).build();
        Repository repo = new Jcr(new Oak(ns)).createRepository();
        Session s = repo.login(new SimpleCredentials("admin", "admin".toCharArray()));
        ValueFactory vf = s.getValueFactory();

        Node t = s.getRootNode().addNode("t", "nt:unstructured");
        t.addNode("a", "nt:unstructured").setProperty("p", "title:hello");
        s.save();

        // F2: the blob of a bound BINARY value, and its text.
        Value bin = vf.createValue("title:hello", PropertyType.BINARY);
        line("bin", "blob-class", ((OakValue) bin).getBlob().getClass().getName());
        line("bin", "blob-toString", esc(((OakValue) bin).getBlob().toString()));
        PropertyValue converted = PropertyValues.create(PropertyStates.createProperty("", bin));
        line("bin", "converted-text", esc(String.valueOf(converted.getValue(converted.getType()))));
        Map<String, Value> bindBin = new LinkedHashMap<>();
        bindBin.put("v", bin);
        query(s, "binary-bind-explain", "EXPLAIN SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE x.[p] = $v", bindBin);
        query(s, "binary-bind-rows", "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE x.[p] = $v", bindBin);

        // F3: some of the variables bound, or none.
        String two = "SELECT [jcr:path] FROM [nt:base] WHERE [a] = $x AND [b] = $y";
        Map<String, Value> onlyX = new LinkedHashMap<>();
        onlyX.put("x", vf.createValue("1"));
        query(s, "partial-x", two, onlyX);
        Map<String, Value> onlyY = new LinkedHashMap<>();
        onlyY.put("y", vf.createValue("1"));
        query(s, "partial-y", two, onlyY);
        query(s, "partial-none", two, new LinkedHashMap<>());
        Map<String, Value> both = new LinkedHashMap<>();
        both.put("x", vf.createValue("1"));
        both.put("y", vf.createValue("1"));
        query(s, "partial-both", two, both);
        query(s, "partial-x-explain", "EXPLAIN " + two, onlyX);

        // E1: ISSAMENODE under an OR that converts to a union, first with
        // no index on x or y, then with property indexes on both.
        s.getRootNode().addNode("n", "nt:unstructured").setProperty("x", 1L);
        s.save();
        String same = "SELECT [a].[jcr:path] FROM [nt:base] AS a INNER JOIN [nt:base] AS b "
                + "ON ISSAMENODE(a, b) WHERE a.[x] = 1 OR a.[y] = 2";
        query(s, "same-node-or", same, new LinkedHashMap<>());
        query(s, "same-node-or-explain", "EXPLAIN " + same, new LinkedHashMap<>());
        Node indexes = s.getNode("/oak:index");
        for (String name : List.of("x", "y")) {
            Node def = indexes.addNode("r" + name, "oak:QueryIndexDefinition");
            def.setProperty("type", "property");
            def.setProperty("propertyNames", new String[] {name}, PropertyType.NAME);
            def.setProperty("reindex", true);
        }
        s.save();
        query(s, "same-node-or-indexed", same, new LinkedHashMap<>());
        query(s, "same-node-or-indexed-explain", "EXPLAIN " + same, new LinkedHashMap<>());

        // E2: a typed property in a union copy; /a's x is a STRING "1".
        s.getRootNode().addNode("a", "nt:unstructured").setProperty("x", "1");
        s.save();
        String typed = "SELECT [jcr:path] FROM [nt:base] AS s "
                + "WHERE PROPERTY(s.[x], 'LONG') = 1 OR s.[y] = 'q'";
        query(s, "typed-union", typed, new LinkedHashMap<>());
        query(s, "typed-union-explain", "EXPLAIN " + typed, new LinkedHashMap<>());

        // F5: a property index whose valuePattern does not compile, written
        // past the commit hooks (the index editor would reject it), with the
        // `:index` node PropertyIndex.createPlan requires.
        NodeBuilder root = ns.getRoot().builder();
        NodeBuilder index = root.child("oak:index").child("vp");
        index.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        index.setProperty("type", "property");
        index.setProperty("propertyNames", List.of("vp"), Type.NAMES);
        index.setProperty("valuePattern", "[");
        index.setProperty("reindex", false);
        index.child(":index");
        ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
        s.refresh(false);
        query(s, "value-pattern", "SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'a'", new LinkedHashMap<>());
        query(s, "value-pattern-explain", "EXPLAIN SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'a'", new LinkedHashMap<>());
        query(s, "value-pattern-not-null", "SELECT [jcr:path] FROM [nt:base] WHERE [vp] IS NOT NULL", new LinkedHashMap<>());

        s.logout();
        out.println("# end");
        out.close();
        fs.close();
        System.exit(0);
    }
}
