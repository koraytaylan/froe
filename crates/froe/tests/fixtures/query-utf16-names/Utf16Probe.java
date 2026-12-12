import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import javax.jcr.*;
import javax.jcr.query.*;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexAugmentorFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexTracker;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProvider;
import org.apache.jackrabbit.oak.segment.SegmentNodeStore;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.commit.Observer;
import org.apache.jackrabbit.oak.spi.query.QueryIndexProvider;

/**
 * Plan 0013, UTF-16 follow-up 2: what the JCR caller of the image's Oak
 * 1.90.0 sees for statements whose names, paths and literals hold an
 * unpaired surrogate. An XPath name escape such as _xD800_ decodes to one
 * (ISO9075.decode), and the converted SQL-2 text carries it to the
 * parser; a bound value made by ValueFactory.createValue carries one into
 * CONTAINS, native, SPELLCHECK and SUGGEST; and FullTextParser's boost
 * eats the high half of a pair. The repository is oak-jcr's Jcr over a
 * segment store (blobs inline), with the synchronous Lucene providers
 * and, as Sling wires them, an IndexAugmentorFactory with no providers.
 *
 * Content: /t/a (p, q, text), /t/a� (q�, text), /t/b (text with
 * a U+FFFD word), /t/a/c; a compatVersion 2 Lucene definition
 * /oak:index/luc over nt:unstructured: text (analyzed, node scope,
 * spellcheck, suggest), p and q� (property index).
 *
 * Lines: id TAB phase TAB outcome. For each statement: "explain" with the
 * plan and statement (or the exception), then "rows" with the column
 * names and each row (path, then every value), or the exception chain and
 * the stage that threw. Every char outside printable ASCII, and \, is
 * \\uXXXX, so a lone half shows as itself.
 */
public class Utf16Probe {
    static Session session;
    static PrintStream out;

    public static void main(String[] a) throws Exception {
        File base = new File(a[0]);
        out = new PrintStream(new FileOutputStream(new File(base, "out.tsv")), true, "UTF-8");
        FileStore fs = FileStoreBuilder.fileStoreBuilder(new File(base, "segmentstore")).build();
        SegmentNodeStore ns = SegmentNodeStoreBuilders.builder(fs).build();
        // As the image's OSGi wiring: an augmentor factory with no
        // providers, so a full-text query gets no empty augmenting clause.
        LuceneIndexProvider lucene = new LuceneIndexProvider(new IndexTracker(), new IndexAugmentorFactory());
        Jcr jcr = new Jcr(new Oak(ns))
                .with((QueryIndexProvider) lucene)
                .with((Observer) lucene)
                .with(new LuceneIndexEditorProvider());
        Repository repository = jcr.createRepository();
        session = repository.login(new SimpleCredentials("admin", "admin".toCharArray()));
        setup();
        cases();
        session.logout();
        out.close();
        fs.close();
        System.exit(0);
    }

    static void setup() throws Exception {
        Node index = session.getRootNode().getNode("oak:index");
        Node def = index.addNode("luc", "oak:QueryIndexDefinition");
        def.setProperty("type", "lucene");
        def.setProperty("compatVersion", 2L);
        def.setProperty("reindex", true);
        Node props = def.addNode("indexRules", "nt:unstructured")
                .addNode("nt:unstructured", "nt:unstructured")
                .addNode("properties", "nt:unstructured");
        Node text = props.addNode("text", "nt:unstructured");
        text.setProperty("name", "text");
        text.setProperty("analyzed", true);
        text.setProperty("nodeScopeIndex", true);
        text.setProperty("useInSpellcheck", true);
        text.setProperty("useInSuggest", true);
        text.setProperty("propertyIndex", true);
        Node p = props.addNode("p", "nt:unstructured");
        p.setProperty("name", "p");
        p.setProperty("propertyIndex", true);
        Node q = props.addNode("qf", "nt:unstructured");
        q.setProperty("name", "q�");
        q.setProperty("propertyIndex", true);

        Node t = session.getRootNode().addNode("t", "nt:unstructured");
        Node na = t.addNode("a", "nt:unstructured");
        na.setProperty("p", "x");
        na.setProperty("q", "x");
        na.setProperty("text", "hello world");
        na.addNode("c", "nt:unstructured").setProperty("q", "x");
        Node nf = t.addNode("a�", "nt:unstructured");
        nf.setProperty("q�", "x");
        nf.setProperty("text", "hello there");
        Node nb = t.addNode("b", "nt:unstructured");
        nb.setProperty("text", "help a�b");
        nb.setProperty("p", "y");
        session.save();
    }

    static void cases() throws Exception {
        ValueFactory vf = session.getValueFactory();
        // XPath: ISO 9075 escapes that decode to an unpaired surrogate.
        String[][] xpath = {
            {"x01", "/jcr:root/t//*[@q_xD800_ = 'x']"},
            {"x02", "/jcr:root/t//*[@q_xFFFD_ = 'x']"},
            {"x03", "/jcr:root/t//*[@q_xD800_]"},
            {"x04", "/jcr:root/t/a_xD800_"},
            {"x05", "/jcr:root/t/a_xD800_/*"},
            {"x06", "/jcr:root/t_xD800_//*"},
            {"x07", "/jcr:root/t//*[fn:name() = 'a_xD800_']"},
            {"x08", "/jcr:root/t//*[fn:local-name() = 'a_xD800_']"},
            {"x09", "/jcr:root/t//*/(@q_xD800_ | @p)"},
            {"x10", "/jcr:root/t//* order by @q_xD800_"},
            {"x11", "/jcr:root/t//*[jcr:contains(@q_xD800_, 'x')]"},
            {"x12", "/jcr:root/t//*[jcr:contains(c_xD800_/@q, 'x')]"},
            {"x13", "/jcr:root/t//*[c_xD800_/@q = 'x']"},
            {"x14", "/jcr:root/t//*[@x_xD800_:y = 'x']"},
            {"x15", "/jcr:root/t//*[jcr:contains(., 'hello')]/rep:excerpt(@q_xD800_)"},
            {"x16", "/jcr:root/t//*[jcr:like(@q_xD800_, 'x%')]"},
            {"x17", "/jcr:root/t//*[@q_xD800_ = 'x' or @p = 'y']"},
            {"x18", "/jcr:root/t//element(a_xD800_, nt:base)"},
            {"x19", "/jcr:root/t//*[fn:lower-case(@q_xD800_) = 'x']"},
            {"x20", "/jcr:root/t//*[@q_xD83D__xDE00_ = 'x']"},
            {"x21", "/jcr:root/t//*[@q_xDC00_ = 'x']"},
            {"x22", "/jcr:root/t//*[@_xD800_:y = 'x']"},
            {"x23", "/jcr:root/t//*[fn:name() = 'x_xD800_:y']"},
            {"x24", "/jcr:root/t//*[@q_xD800_ = 'x'] order by @q_xD800_ descending"},
            {"x25", "/jcr:root/t/*/c_xD800_"},
            {"x26", "/jcr:root/t//*[@q_xD800_ > 'a']"},
            {"x27", "/jcr:root/t//*[not(@q_xD800_)]"},
            {"x28", "/jcr:root/t//*[@q_xD800_ = 'x']/.."},
            {"x29", "/jcr:root/t//*[fn:coalesce(@q_xD800_, @p) = 'x']"},
            {"x30", "/jcr:root/t//*[fn:string-length(@q_xD800_) = 1]"},
            {"x31", "/jcr:root/t//*[fn:name() = 'a_xD800_' or fn:name() = 'b']"},
            {"x32", "/jcr:root/t//*[jcr:contains(., 'a_xD800_')]"},
            {"x33", "/jcr:root/t//*[@q_xD800_ = 'x'] option(index tag a_xD800_)"},
            {"x34", "/jcr:root/t//*/@q_xD800_"},
            {"x35", "/jcr:root/t//*[c_xD800_/@q]"},
            {"x36", "/jcr:root/t//*[rep:similar(c_xD800_, '/t/a')]"},
            {"x37", "/jcr:root/t//*[@p = 'x']/c_xD800_"},
            {"x38", "/jcr:root/t//*[@q_xD800_ = 'x']/(@q_xD800_)"},
            {"x39", "/jcr:root/t//*[@q_xD800_ = 'x']/(rep:excerpt(.))"},
            {"x40", "/jcr:root/t/a_xD800_/c//*"},
            {"x41", "/jcr:root/t//*[@q_xD800_ = 'x'] option(traversal fail)"},
            {"x42", "/jcr:root/t//*[jcr:contains(., 'hello')] order by @q_xD800_, jcr:score()"},
            {"x43", "/jcr:root/t//*[(@q_xD800_ = 'x' or @q_xD800_ = 'y')]"},
            {"x44", "/jcr:root/t//*[@q_xD800_ = 'x' and @q_xD800_ = 'y']"},
            {"x45", "/jcr:root/t//*[fn:upper-case(fn:name()) = 'A']"},
            {"x46", "/jcr:root/t//*[@q_xD800_ = 'x'] | /jcr:root/t//*[@p = 'y']"},
            {"x47", "/jcr:root/t//*[@q_xD800_ = 'x']/b_xD800_/@q"},
            {"x48", "/jcr:root/t//*[jcr:contains(@q_xD800_, 'x') or @p = 'y']"},
            {"x49", "/jcr:root/t//*[fn:name() = @q_xD800_]"},
            {"x50", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@q_xD800_, 'x')]"},
            {"x51", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/rep:excerpt(@q_xD800_)"},
            {"x52", "/jcr:root/t//element(*, nt:unstructured)[@q_xD800_ = 'x']"},
            {"x53", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')] order by @q_xD800_"},
            {"x54", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(c_xD800_/@q, 'x')]"},
            {"x55", "/jcr:root/t//element(*, nt:unstructured)[@q_xD800_]"},
            {"x56", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@q_xFFFD_, 'x')]"},
            {"x57", "/jcr:root/t_xD800_//element(*, nt:unstructured)[jcr:contains(., 'hello')]"},
            {"x58", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/(rep:excerpt(@q_xD800_) | @q_xD800_)"},
            {"x59", "/jcr:root/t//element(*, nt:unstructured)[@q_xFFFD_ = 'x']"},
            {"x60", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@text_xD800_, 'hello')]"},
            {"x61", "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/rep:excerpt(.)"},
        };
        for (String[] c : xpath) {
            both(c[0], "xpath", c[1], Collections.emptyMap());
        }

        // SQL-2: text that holds a lone half reaches the parser only bound.
        String sel = "SELECT [jcr:path] FROM [nt:unstructured] WHERE ";
        bound("s01", sel + "CONTAINS(*, $x)", "hello a\uD800");
        bound("s02", sel + "CONTAINS(*, $x)", "hello a�");
        bound("s03", sel + "CONTAINS(*, $x)", "\uD800");
        bound("s04", sel + "CONTAINS([text], $x)", "help a\uD800b");
        both("s05", "JCR-SQL2", sel + "CONTAINS(*, 'hello^1😀b')", Collections.emptyMap());
        both("s06", "JCR-SQL2", sel + "CONTAINS(*, 'hello^😀b')", Collections.emptyMap());
        both("s07", "JCR-SQL2", sel + "CONTAINS([text], 'a^2.😀 hello')", Collections.emptyMap());
        bound("s08", sel + "NATIVE('lucene', $x)",
                "mlt?stream.body=hello a\uD800 world a�&mlt.fl=text&mlt.mindf=0&mlt.mintf=0");
        bound("s09", sel + "NATIVE('lucene', $x)",
                "mlt?stream.body=hello world&mlt.fl=q\uD800&mlt.mindf=0&mlt.mintf=0");
        bound("s10", "SELECT [rep:spellcheck()] FROM [nt:unstructured] WHERE SPELLCHECK($x)", "helo\uD800");
        bound("s11", "SELECT [rep:spellcheck()] FROM [nt:unstructured] WHERE SPELLCHECK($x)", "helo�");
        bound("s12", "SELECT [rep:spellcheck()] FROM [nt:unstructured] WHERE SPELLCHECK($x)", "a\uD800b");
        bound("s13", "SELECT [rep:suggest()] FROM [nt:unstructured] WHERE SUGGEST($x)", "hel\uD800");
        bound("s14", "SELECT [rep:suggest()] FROM [nt:unstructured] WHERE SUGGEST($x)", "he");
        bound("s15", "SELECT [rep:suggest()] FROM [nt:unstructured] WHERE SUGGEST($x)", "a\uD800");
        bound("s16", "SELECT [rep:suggest()] FROM [nt:unstructured] WHERE SUGGEST($x)", "a�");
        bound("s17", sel + "NATIVE('lucene', $x)", "q\uD800:x");
        bound("s18", sel + "NATIVE('lucene', $x)", "text:a\uD800*");
        bound("s19", sel + "NATIVE('lucene', $x)", "text:[a\uD800 TO b]");
        bound("s20", sel + "NATIVE('lucene', $x)", "text:a\uD800b~");
        bound("s21", sel + "[p] = $x", "x\uD800");
        bound("s22", sel + "CONTAINS(*, $x)", "hello -a\uD800");
        bound("s23", sel + "CONTAINS(*, $x)", "\"hello a\uD800\"");
        bound("s24", sel + "CONTAINS(*, $x)", "hel\uD800*");
        bound("s25", sel + "NATIVE('lucene', $x)",
                "mlt?stream.body=a\uD800b a�b&mlt.fl=text&mlt.mindf=0&mlt.mintf=0");
        bound("s26", "SELECT [rep:spellcheck()] FROM [nt:unstructured] WHERE SPELLCHECK($x)", "hello a\uD800b");
        bound("s27", "SELECT [rep:suggest()] FROM [nt:unstructured] WHERE SUGGEST($x)", "help a\uD800");
    }

    static void bound(String id, String statement, String text) throws Exception {
        Map<String, Value> binds = new LinkedHashMap<>();
        binds.put("x", session.getValueFactory().createValue(text));
        both(id, "JCR-SQL2", statement, binds);
    }

    static void both(String id, String language, String statement, Map<String, Value> binds) {
        query(id, "explain", language, "explain " + statement, binds);
        query(id, "rows", language, statement, binds);
    }

    static void query(String id, String phase, String language, String statement, Map<String, Value> binds) {
        String stage = "create";
        try {
            session.refresh(false);
            Query q = session.getWorkspace().getQueryManager().createQuery(statement, language);
            stage = "bind";
            for (Map.Entry<String, Value> e : binds.entrySet()) q.bindValue(e.getKey(), e.getValue());
            stage = "execute";
            QueryResult r = q.execute();
            stage = "columns";
            String[] columns = r.getColumnNames();
            if (phase.equals("rows")) line(id, phase, "columns " + String.join(",", columns));
            stage = "rows";
            RowIterator rows = r.getRows();
            stage = "iterate";
            int n = 0;
            while (rows.hasNext()) {
                Row row = rows.nextRow();
                n++;
                if (phase.equals("explain")) {
                    line(id, phase, "plan " + row.getValue("plan").getString());
                    line(id, phase, "statement " + row.getValue("statement").getString());
                    continue;
                }
                StringBuilder b = new StringBuilder("row ");
                String path;
                try {
                    path = row.getPath();
                } catch (RepositoryException e) {
                    path = "(" + e.getClass().getName() + ")";
                }
                b.append(path);
                for (Value v : row.getValues()) {
                    b.append(" | ").append(v == null ? "null" : v.getString());
                }
                line(id, phase, b.toString());
            }
            line(id, phase, "done " + n);
        } catch (Throwable t) {
            line(id, phase, "exception " + stage + " " + chain(t));
        }
    }

    static String chain(Throwable t) {
        StringBuilder s = new StringBuilder();
        Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<>());
        while (t != null && seen.add(t)) {
            if (s.length() > 0) s.append(" <- ");
            s.append(t.getClass().getName()).append(": ").append(t.getMessage());
            t = t.getCause();
        }
        return s.toString();
    }

    static void line(String id, String phase, String text) {
        out.println(id + "\t" + phase + "\t" + escape(text));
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
