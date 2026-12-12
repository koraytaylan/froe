import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import javax.jcr.*;
import javax.jcr.query.*;
import org.apache.jackrabbit.oak.Oak;
import org.apache.jackrabbit.oak.jcr.Jcr;
import org.apache.jackrabbit.oak.plugins.index.aggregate.SimpleNodeAggregator;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexEditorProvider;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexProvider;
import org.apache.jackrabbit.oak.segment.SegmentNodeStore;
import org.apache.jackrabbit.oak.segment.SegmentNodeStoreBuilders;
import org.apache.jackrabbit.oak.segment.file.FileStore;
import org.apache.jackrabbit.oak.segment.file.FileStoreBuilder;
import org.apache.jackrabbit.oak.spi.blob.MemoryBlobStore;
import org.apache.jackrabbit.oak.spi.commit.Observer;
import org.apache.jackrabbit.oak.spi.query.QueryIndexProvider;

/**
 * The oracle of plan 0013's fixes for task 1375's second frozen review
 * (the Lucene and compatVersion 1 findings): a real Oak 1.90.0 repository
 * of the pinned image (oak-jcr's `Jcr` over a segment store, the
 * synchronous Lucene providers, Sling's `nt:file` -> `jcr:content`
 * aggregator), queried through JCR's QueryManager.
 *
 * Usage: ReviewProbe MODE OUT, one repository per mode:
 *   v1old  only an old-format compatVersion 1 definition `/oak:index/old`
 *          (no indexRules: every property), over the content of froe's
 *          `version_one_only` test store: `rep:excerpt`,
 *          `rep:spellcheck()` and `rep:suggest()` on LuceneIndex's hit
 *          rows (C1, C2), and a skip-tokenization property with only an
 *          upper bound (C3);
 *   v1types  the same definition with `includePropertyTypes` [String]:
 *          a skip-tokenization property with only an upper bound (C3);
 *   v1     only a compatVersion 1 definition with rules `/oak:index/v1`
 *          (`text` and `jcr:data` node-scope), over a file whose binary is
 *          the one stored `:fulltext`: which `rep:excerpt` restriction
 *          shapes compute an excerpt (C1);
 *   v2     only a compatVersion 2 definition `/oak:index/luc`: the
 *          standard parser's cause chains (P1) and a regexp `{n,m}` with
 *          n > m over an unknown named automaton (R1).
 *
 * A case line is `id <TAB> phase <TAB> statement => outcome`: the phase is
 * `execute` or `iterate` for a throw (the exception chain, `class:
 * message` joined by ` <- `) and `rows` for an answer (per row its path
 * and each column's `getString()`, `null` for a null). Every char outside
 * printable ASCII, and `\`, is `\\uXXXX`; trailing spaces are dropped.
 */
public class ReviewProbe {
    static Session session;
    static final StringBuilder out = new StringBuilder();

    static final String STORY = "Once upon a time the quick brown fox crept past the sleeping dog "
            + "and took a hen. In the morning the farmer found feathers everywhere.";

    public static void main(String[] a) throws Exception {
        String mode = a[0];
        File dir = Files.createTempDirectory("review").toFile();
        FileStore fs = FileStoreBuilder.fileStoreBuilder(dir)
                .withBlobStore(new MemoryBlobStore()).build();
        SegmentNodeStore ns = SegmentNodeStoreBuilders.builder(fs).build();
        LuceneIndexProvider lucene = new LuceneIndexProvider();
        lucene.setAggregator(new SimpleNodeAggregator()
                .newRuleWithName("nt:file", Arrays.asList("jcr:content")));
        // As CompatProbe: Tika cannot detect a text binary's encoding on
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
        Jcr jcr = new Jcr(new Oak(ns))
                .with((QueryIndexProvider) lucene)
                .with((Observer) lucene)
                .with(new LuceneIndexEditorProvider(null, cache));
        Repository repository = jcr.createRepository();
        session = repository.login(new SimpleCredentials("admin", "admin".toCharArray()));
        switch (mode) {
            case "v1old": v1old(); break;
            case "v1types": v1types(); break;
            case "v1": v1(); break;
            case "v2": v2(); break;
            default: throw new IllegalArgumentException(mode);
        }
        Files.write(Paths.get(a[1]), out.toString().getBytes(StandardCharsets.UTF_8));
        System.out.print(out);
        session.logout();
        System.exit(0);
    }

    // ------------------------------------------------------------ setup --

    static Node index(String name, long compatVersion) throws Exception {
        Node index = session.getRootNode().getNode("oak:index");
        Node definition = index.addNode(name, "oak:QueryIndexDefinition");
        definition.setProperty("type", "lucene");
        definition.setProperty("compatVersion", compatVersion);
        definition.setProperty("reindex", true);
        return definition;
    }

    static Node unstructured(Node parent, String name, String text) throws Exception {
        Node node = parent.addNode(name, "nt:unstructured");
        if (text != null) node.setProperty("text", text);
        return node;
    }

    static Node property(Node definition, String key, String name) throws Exception {
        Node properties = definition.hasNode("indexRules")
                ? definition.getNode("indexRules/nt:base/properties")
                : definition.addNode("indexRules", "nt:unstructured")
                        .addNode("nt:base", "nt:unstructured")
                        .addNode("properties", "nt:unstructured");
        Node property = properties.addNode(key, "nt:unstructured");
        property.setProperty("name", name);
        property.setProperty("nodeScopeIndex", true);
        return property;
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
            String[] columns = result.getColumnNames();
            StringBuilder rows = new StringBuilder();
            RowIterator it = result.getRows();
            while (it.hasNext()) {
                Row row = it.nextRow();
                if (rows.length() > 0) rows.append(" | ");
                if (statement.startsWith("EXPLAIN")) {
                    rows.append(row.getValue("plan").getString());
                    continue;
                }
                rows.append(row.getPath());
                for (String c : columns) {
                    if (c.equals("jcr:path")) continue;
                    Value v = row.getValue(c);
                    rows.append(' ').append(c).append('=').append(v == null ? "null" : v.getString());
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
            t = t.getCause();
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

    // ------------------------------------------------------------ cases --

    static final String V = "SELECT [jcr:path]";

    /** C1, C2, C3 over the old-format definition. */
    static void v1old() throws Exception {
        index("old", 1);
        Node content = session.getRootNode().addNode("content", "nt:unstructured");
        Node v = unstructured(content, "v", null);
        unstructured(v, "z1", "zebra hello");
        unstructured(v, "z2", "zebra");
        unstructured(v, "z3", "zebra crossing");
        Node file = v.addNode("file", "nt:file");
        unstructured(file, "jcr:content", "zebra");
        session.save();
        String hello = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'hello')";
        String zebra = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')";
        query("v1old/baseline", V + zebra);
        query("v1old/explain", "EXPLAIN " + V + zebra);
        // C1: the column's EQUAL restriction computes no excerpt.
        query("c1/column", "SELECT [jcr:path], [rep:excerpt]" + hello);
        query("c1/column-aggregated", "SELECT [jcr:path], [rep:excerpt]" + zebra);
        query("c1/column-function", "SELECT [jcr:path], [rep:excerpt(text)]" + hello);
        query("c1/condition-not-null", V + hello + " AND s.[rep:excerpt] IS NOT NULL");
        query("c1/condition-not-null-aggregated", V + zebra + " AND s.[rep:excerpt] IS NOT NULL");
        query("c1/column-and-not-null", "SELECT [jcr:path], [rep:excerpt]" + hello
                + " AND s.[rep:excerpt] IS NOT NULL");
        query("c1/condition-like", V + hello + " AND s.[rep:excerpt] LIKE '%'");
        query("c1/condition-not-equal", V + hello + " AND s.[rep:excerpt] <> 'x'");
        // C2: a hit row's suggestWords is the empty set.
        query("c2/columns", "SELECT [jcr:path], [rep:spellcheck()], [rep:suggest()]" + hello);
        query("c2/columns-aggregated", "SELECT [jcr:path], [rep:spellcheck()], [rep:suggest()]" + zebra);
        // R1 through LuceneIndex, whose cursor lets it escape.
        query("r1/v1-native", V + " FROM [nt:base] AS s WHERE NATIVE('lucene', 'text:/<x>{3,2}/')");
        query("r1/v1-native-explain",
                "EXPLAIN " + V + " FROM [nt:base] AS s WHERE NATIVE('lucene', 'text:/<x>{3,2}/')");
        query("r1/v1-native-literal", V + " FROM [nt:base] AS s WHERE NATIVE('lucene', 'text:/a{3,2}/')");
        // C3 without `includePropertyTypes`: `all` is -1, which
        // `includePropertyType` reads as no type, so every restriction is
        // left to the engine.
        query("c3/all-types", V + hello + " AND s.[jcr:uuid] < 'z'");
        query("c3/all-types-explain", "EXPLAIN " + V + hello + " AND s.[jcr:uuid] < 'z'");
    }

    /** C3 over an old-format definition that includes STRING values. */
    static void v1types() throws Exception {
        Node definition = index("old", 1);
        definition.setProperty("includePropertyTypes", new String[] {"String"});
        Node content = session.getRootNode().addNode("content", "nt:unstructured");
        Node v = unstructured(content, "v", null);
        unstructured(v, "z1", "zebra hello");
        session.save();
        String hello = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'hello')";
        query("v1types/baseline", V + hello);
        query("v1types/explain", "EXPLAIN " + V + hello);
        // C3: a skip-tokenization property with only an upper bound.
        query("c3/upper", V + hello + " AND s.[jcr:uuid] < 'z'");
        query("c3/upper-explain", "EXPLAIN " + V + hello + " AND s.[jcr:uuid] < 'z'");
        query("c3/upper-including", V + hello + " AND s.[jcr:uuid] <= 'z'");
        query("c3/lower", V + hello + " AND s.[jcr:uuid] > 'a'");
        query("c3/lower-explain", "EXPLAIN " + V + hello + " AND s.[jcr:uuid] > 'a'");
        query("c3/upper-without-full-text", V + " FROM [nt:base] AS s WHERE s.[jcr:uuid] < 'z'");
        query("c3/upper-path", V + hello + " AND s.[jcr:path] < 'z'");
        query("c3/upper-name", V + hello + " AND s.[jcr:primaryType] < 'z'");
        query("c3/upper-other", V + hello + " AND s.[text] < 'z'");
        query("c3/upper-other-explain", "EXPLAIN " + V + hello + " AND s.[text] < 'z'");
    }

    /** C1 over a definition with rules and a stored binary text. */
    static void v1() throws Exception {
        Node definition = index("v1", 1);
        Node text = property(definition, "text", "text");
        text.setProperty("useInSpellcheck", true);
        text.setProperty("useInSuggest", true);
        property(definition, "data", "jcr:data");
        Node content = session.getRootNode().addNode("content", "nt:unstructured");
        Node f = unstructured(content, "f", null);
        Node file = f.addNode("file1", "nt:file");
        Node resource = file.addNode("jcr:content", "nt:resource");
        resource.setProperty("jcr:mimeType", "text/plain");
        resource.setProperty("jcr:encoding", "UTF-8");
        resource.setProperty("jcr:data", session.getValueFactory().createBinary(
                new ByteArrayInputStream(STORY.getBytes(StandardCharsets.UTF_8))));
        unstructured(f, "n1", "hello");
        unstructured(f, "n2", "the quick brown fox");
        session.save();
        String fox = " FROM [nt:base] AS s WHERE CONTAINS(s.*, 'fox')";
        query("v1/baseline", V + fox);
        query("v1/explain", "EXPLAIN " + V + fox);
        query("v1/column", "SELECT [jcr:path], [rep:excerpt]" + fox);
        query("v1/condition-not-null", V + fox + " AND s.[rep:excerpt] IS NOT NULL");
        query("v1/column-and-not-null", "SELECT [jcr:path], [rep:excerpt]" + fox
                + " AND s.[rep:excerpt] IS NOT NULL");
        query("v1/condition-like", V + fox + " AND s.[rep:excerpt] LIKE '%fox%'");
        query("v1/spellcheck-columns", "SELECT [jcr:path], [rep:spellcheck()], [rep:suggest()]" + fox);
    }

    /** P1 and R1 over a compatVersion 2 definition. */
    static void v2() throws Exception {
        Node definition = index("luc", 2);
        Node text = property(definition, "text", "text");
        text.setProperty("propertyIndex", true);
        text.setProperty("analyzed", true);
        Node content = session.getRootNode().addNode("content", "nt:unstructured");
        unstructured(content, "a", "hello world");
        session.save();
        String from = " FROM [nt:base] AS s WHERE ";
        query("v2/baseline", V + from + "CONTAINS(s.*, 'hello')");
        query("v2/explain", "EXPLAIN " + V + from + "CONTAINS(s.*, 'hello')");
        // P1: the standard parser's lexical error keeps its TokenMgrError.
        query("p1/lexical", V + from + "CONTAINS(s.*, 'a]')");
        query("p1/lexical-explain", "EXPLAIN " + V + from + "CONTAINS(s.*, 'a]')");
        // P1: one term the analyzer splits into 1025 tokens: 1025 clauses.
        StringBuilder many = new StringBuilder("a");
        for (int i = 1; i < 1025; i++) many.append("-a");
        query("p1/too-many", V + from + "CONTAINS(s.*, '" + many + "')");
        query("p1/too-many-explain", "EXPLAIN " + V + from + "CONTAINS(s.*, '" + many + "')");
        // R1: `{3,2}` builds its operand before it answers the empty
        // automaton.
        query("r1/native", V + from + "NATIVE('lucene', 'text:/<x>{3,2}/')");
        query("r1/native-ordered", V + from + "NATIVE('lucene', 'text:/<x>{2,3}/')");
        query("r1/native-literal", V + from + "NATIVE('lucene', 'text:/a{3,2}/')");
        query("r1/standard", V + from + "CONTAINS(s.*, '/<x>{3,2}/')");
        // LucenePropertyIndex's cursor catches every exception: the text
        // shows in the plan only.
        query("r1/native-explain", "EXPLAIN " + V + from + "NATIVE('lucene', 'text:/<x>{3,2}/')");
        query("r1/native-literal-explain", "EXPLAIN " + V + from + "NATIVE('lucene', 'text:/a{3,2}/')");
    }
}
