import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.*;
import javax.jcr.*;
import javax.jcr.query.*;

import org.apache.jackrabbit.api.JackrabbitRepository;
import org.apache.jackrabbit.core.data.FileDataStore;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.blob.datastore.DataStoreBlobStore;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeStore;

/*
 * Probe follow-up 2 of plan 0013 (task 1365's hand-on): a JCR repository of
 * the image's Oak 1.90.0 over a segment store whose binaries go to a
 * FileDataStore. Prints, for each case, what the JCR caller sees:
 *   ext  ... external binary reads (getString, stream, queries over it)
 *   id   ... identifier paths [uuid] in NAME and PATH conversions
 *   vf   ... ValueFactory.createValue(text, type) for invalid input
 * Lines: tag \t case \t outcome. Exceptions print class: message, then each
 * cause as "  cause class: message".
 */
public class P2 {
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

    static String sha(byte[] data) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(data);
        StringBuilder b = new StringBuilder();
        for (byte x : d) b.append(String.format("%02x", x));
        return b.toString();
    }

    /** Runs a query; prints columns, each row's values (getString, and for
     *  binaries the stream's length and sha), or the exception and stage. */
    static void query(Session s, String id, String sql, Map<String, Value> binds) {
        String stage = "prepare";
        try {
            Query q = s.getWorkspace().getQueryManager().createQuery(sql, Query.JCR_SQL2);
            for (Map.Entry<String, Value> e : binds.entrySet()) q.bindValue(e.getKey(), e.getValue());
            stage = "execute";
            QueryResult r = q.execute();
            line("q", id, "columns " + String.join(",", r.getColumnNames()));
            RowIterator rows = r.getRows();
            stage = "iterate";
            int n = 0;
            while (rows.hasNext()) {
                Row row = rows.nextRow();
                n++;
                StringBuilder b = new StringBuilder("row " + row.getPath());
                for (Value v : row.getValues()) {
                    if (v == null) { b.append(" | null"); continue; }
                    b.append(" | ").append(PropertyType.nameFromValue(v.getType())).append(':');
                    try { b.append(esc(v.getString())); } catch (Throwable t) { b.append("getString threw ").append(ex(t)); }
                    if (v.getType() == PropertyType.BINARY) {
                        try (InputStream in = v.getBinary().getStream()) {
                            byte[] data = in.readAllBytes();
                            b.append(" stream ").append(data.length).append(' ').append(sha(data));
                        } catch (Throwable t) { b.append(" stream threw ").append(ex(t)); }
                    }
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
        FileDataStore fds = new FileDataStore();
        fds.setMinRecordLength(4096);
        fds.init(new File(base, "datastore").getAbsolutePath());
        DataStoreBlobStore blobs = new DataStoreBlobStore(fds);
        FileStore fs = FileStoreBuilder.fileStoreBuilder(new File(base, "segmentstore")).withBlobStore(blobs).build();
        NodeStore ns = SegmentNodeStoreBuilders.builder(fs).build();
        Repository repo = new Jcr(new Oak(ns)).createRepository();
        Session s = repo.login(new SimpleCredentials("admin", "admin".toCharArray()));
        ValueFactory vf = s.getValueFactory();

        Node t = s.getRootNode().addNode("t", "nt:unstructured");
        Node a = t.addNode("a", "nt:unstructured");
        a.addMixin("mix:referenceable");
        Node b = t.addNode("b", "nt:unstructured");
        b.addMixin("mix:referenceable");
        byte[] big = new byte[20000];
        for (int i = 0; i < big.length; i++) big[i] = (byte) ('a' + i % 26);
        big[0] = (byte) 0xff; // invalid UTF-8 at the start
        a.setProperty("big", vf.createBinary(new ByteArrayInputStream(big)));
        a.setProperty("small", vf.createBinary(new ByteArrayInputStream("abc".getBytes(StandardCharsets.UTF_8))));
        a.setProperty("bigs", new Value[] { vf.createValue(vf.createBinary(new ByteArrayInputStream("xyz".getBytes(StandardCharsets.UTF_8)))), vf.createValue(vf.createBinary(new ByteArrayInputStream(big))) });
        a.setProperty("pathp", vf.createValue("/t/b", PropertyType.PATH));
        a.setProperty("namep", vf.createValue("jcr:title", PropertyType.NAME));
        s.save();
        String ua = a.getIdentifier();
        String ub = b.getIdentifier();
        a.setProperty("s", "[" + ub + "]");
        b.setProperty("s", "/t/b");
        s.save();
        line("info", "uuid-a", ua);
        line("info", "uuid-b", ub);
        line("info", "big-sha", sha(big));
        Property bigp = a.getProperty("big");
        try { line("ext", "property-getString", esc(bigp.getString())); } catch (Throwable e) { line("ext", "property-getString", ex(e)); }
        try { line("ext", "property-getLength", String.valueOf(bigp.getLength())); } catch (Throwable e) { line("ext", "property-getLength", ex(e)); }
        try { line("ext", "small-getString", esc(a.getProperty("small").getString())); } catch (Throwable e) { line("ext", "small-getString", ex(e)); }

        String from = "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND ";
        Map<String, Value> none = Collections.emptyMap();
        query(s, "ext-column", "SELECT x.[big], x.[small] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND x.[big] IS NOT NULL", none);
        query(s, "ext-eq-string", from + "x.[big] = 'hello'", none);
        query(s, "ext-like", from + "x.[big] LIKE 'h%'", none);
        query(s, "ext-length", "SELECT x.[jcr:path], LENGTH(x.[big]) FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND LENGTH(x.[big]) = 20000", none);
        query(s, "ext-eq-binary", from + "x.[big] = CAST('hello' AS BINARY)", none);
        query(s, "ext-gt-binary", from + "x.[big] > CAST('a' AS BINARY)", none);
        query(s, "ext-lower", from + "LOWER(x.[big]) = 'x'", none);
        query(s, "ext-order", "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') ORDER BY x.[big]", none);
        query(s, "ext-in", from + "x.[big] IN ('a', 'b')", none);
        query(s, "ext-eq-long", from + "x.[big] = 5", none);
        query(s, "ext-multi-column", "SELECT x.[bigs] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND x.[bigs] IS NOT NULL", none);
        query(s, "ext-gt-string", from + "x.[big] > 'a'", none);
        query(s, "ext-multi-eq", from + "x.[bigs] = 'xyz'", none);
        query(s, "ext-multi-like", from + "x.[bigs] LIKE 'x%'", none);
        query(s, "ext-upper-small", from + "UPPER(x.[small]) = 'ABC'", none);
        query(s, "ext-length-where", from + "LENGTH(x.[big]) = 20000", none);
        query(s, "ext-length-where-multi", from + "LENGTH(x.[bigs]) = 20000", none);
        Map<String, Value> bindStr = new LinkedHashMap<>();
        bindStr.put("v", vf.createValue("hello"));
        query(s, "ext-eq-bind-string", from + "x.[big] = $v", bindStr);
        Map<String, Value> bindBin = new LinkedHashMap<>();
        bindBin.put("v", vf.createValue("hello", PropertyType.BINARY));
        query(s, "ext-eq-bind-binary", from + "x.[big] = $v", bindBin);

        String all = "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISDESCENDANTNODE(x, '/t') AND ";
        query(s, "id-cast-path", all + "x.[pathp] = CAST('[" + ub + "]' AS PATH)", none);
        query(s, "id-cast-name", all + "x.[namep] = CAST('[" + ub + "]' AS NAME)", none);
        query(s, "id-literal-path", all + "x.[pathp] = '[" + ub + "]'", none);
        query(s, "id-literal-name", all + "x.[namep] = '[" + ub + "]'", none);
        query(s, "id-literal-path-ne", all + "x.[pathp] <> '[" + ub + "]'", none);
        query(s, "id-literal-path-unknown", all + "x.[pathp] = '[00000000-0000-0000-0000-000000000000]'", none);
        query(s, "id-like-path", all + "x.[pathp] LIKE '[" + ub + "]'", none);
        query(s, "id-in-path", all + "x.[pathp] IN ('[" + ub + "]', '/t/b')", none);
        query(s, "id-node-name", all + "NAME(x) = '[" + ub + "]'", none);
        query(s, "id-same-node", "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISSAMENODE(x, '[" + ub + "]')", none);
        query(s, "id-child-node", "SELECT [jcr:path] FROM [nt:unstructured] AS x WHERE ISCHILDNODE(x, '[" + ub + "]')", none);
        Map<String, Value> bp = new LinkedHashMap<>();
        bp.put("v", vf.createValue("[" + ub + "]", PropertyType.PATH));
        query(s, "id-bind-path-on-path", all + "x.[pathp] = $v", bp);
        query(s, "id-bind-path-on-string", all + "x.[s] = $v", bp);
        query(s, "id-bind-path-on-name", all + "x.[namep] = $v", bp);
        Map<String, Value> bs = new LinkedHashMap<>();
        bs.put("v", vf.createValue("[" + ub + "]"));
        query(s, "id-bind-string-on-path", all + "x.[pathp] = $v", bs);
        query(s, "id-bind-string-on-name", all + "x.[namep] = $v", bs);
        Map<String, Value> bn = new LinkedHashMap<>();
        bn.put("v", vf.createValue("/t/b", PropertyType.PATH));
        query(s, "id-bind-path-on-idstring", all + "x.[s] = $v", bn);

        String[][] cases = {
            {"Name", ""}, {"Name", "a:"}, {"Name", ":a"}, {"Name", "{http://www.jcp.org/jcr/1.0}title"},
            {"Name", "{http://unknown.example/x}a"}, {"Name", "a/b"}, {"Name", "[x]"}, {"Name", "a b"}, {"Name", " a"},
            {"Name", "{}x"}, {"Name", "{internal}x"}, {"Name", "jcr:title"}, {"Name", "foo:bar"}, {"Name", "a[1]"}, {"Name", "{x}y"},
            {"Name", "."}, {"Name", ".."}, {"Name", "{http://www.jcp.org/jcr/1.0}"}, {"Name", "{http:x"},
            {"Path", ""}, {"Path", "/"}, {"Path", "//"}, {"Path", "a/../.."}, {"Path", "/a[0]"}, {"Path", "[x]"}, {"Path", "["},
            {"Path", "a["}, {"Path", "/a/./b"}, {"Path", "{http://www.jcp.org/jcr/1.0}x/y"}, {"Path", ".."}, {"Path", "/.."},
            {"Path", "a:b:c"}, {"Path", "[]"}, {"Path", "a/[x]"}, {"Path", "/a/"}, {"Path", "{http://unknown.example/x}a"},
            {"Reference", ""}, {"Reference", "x"}, {"Reference", "1-2-3-4-5"}, {"Reference", "00000000-0000-0000-0000-000000000000"},
            {"Reference", "123456789-0-0-0-0"}, {"Reference", "0-0-0-0-0-0"}, {"Reference", "-1-0-0-0-0"}, {"Reference", "+1-0-0-0-0"},
            {"Reference", "1-2-3-4-1234567890123"}, {"Reference", "00000000-0000-0000-0000-0000000000000"},
            {"WeakReference", ""}, {"WeakReference", "x"}, {"WeakReference", "1-2-3-4-5"},
            {"URI", "a b"}, {"URI", "http://"}, {"URI", ":x"}, {"URI", "%zz"}, {"URI", "http://[::1"}, {"URI", "mailto:"},
            {"URI", ""}, {"URI", "http://a/b c"}, {"URI", "urn:isbn:1"}, {"URI", "a#b#c"},
        };
        for (String[] c : cases) {
            String id = c[0] + ":" + esc(c[1]);
            try {
                Value v = vf.createValue(c[1], PropertyType.valueFromName(c[0]));
                line("vf", id, "ok " + PropertyType.nameFromValue(v.getType()) + " " + esc(v.getString()));
            } catch (Throwable e) {
                line("vf", id, ex(e));
            }
        }
        // What a bound NAME/PATH value is to the query: compare with stored.
        Map<String, Value> bx = new LinkedHashMap<>();
        bx.put("v", vf.createValue("{http://www.jcp.org/jcr/1.0}title", PropertyType.NAME));
        query(s, "vf-bind-expanded-name", all + "x.[namep] = $v", bx);
        Map<String, Value> by = new LinkedHashMap<>();
        by.put("v", vf.createValue("/t/./b/../b", PropertyType.PATH));
        query(s, "vf-bind-normalised-path", all + "x.[pathp] = $v", by);

        s.logout();
        ((JackrabbitRepository) repo).shutdown();
        fs.close();
        out.println("end");
    }
}
