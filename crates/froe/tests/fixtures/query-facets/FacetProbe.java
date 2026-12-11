import java.io.*;
import java.lang.reflect.Proxy;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.commons.json.JsopBuilder;
import org.apache.jackrabbit.oak.commons.json.JsopWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.FieldFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.DefaultDirectoryFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.FacetHelper;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.DefaultIndexWriterFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriterConfig;
import org.apache.jackrabbit.oak.plugins.index.search.FieldNames;
import org.apache.jackrabbit.oak.plugins.index.search.spi.query.FulltextIndex;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.mount.Mounts;
import org.apache.jackrabbit.oak.spi.query.Filter;
import org.apache.jackrabbit.oak.spi.query.QueryIndex.IndexPlan;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.lucene.document.*;
import org.apache.lucene.facet.FacetResult;
import org.apache.lucene.facet.Facets;
import org.apache.lucene.facet.FacetsConfig;
import org.apache.lucene.facet.LabelAndValue;
import org.apache.lucene.facet.sortedset.SortedSetDocValuesFacetField;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexReader;
import org.apache.lucene.index.IndexableField;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.MatchAllDocsQuery;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.store.*;

/**
 * The oracle of task 1360 (plan 0013): oak-lucene 1.90.0's own
 * DefaultIndexWriter writes :data from documents built as
 * LuceneDocumentMaker.indexFacetProperty and finalizeDoc build them
 * (SortedSetDocValuesFacetField per value, setIndexFieldName(p, p_facet),
 * setMultiValued for STRINGS, then the definition's NodeStateFacetsConfig
 * .build), then every `query` line replays what a facet column of a row
 * reads: FacetHelper.getFacets over a fresh searcher with the plan's
 * oak.facet.fields, DelayedLuceneFacetProvider's eager cache fill and
 * uncached path, and FulltextIndex.IndexResultRow.getValue's JsopBuilder,
 * for an admin whose every path is accessible.
 *
 * Script lines (values take Java \\uXXXX escapes):
 *   set NAME VALUE        a definition property (true/false boolean, L:n long)
 *   facets NAME VALUE     a facets/ property, the same
 *   open reindex|update   a new writer over the definition
 *   doc PATH ITEM...      updateDocument; ITEM is m:DIM=v|v (STRINGS),
 *                         s:DIM=v (STRING), t:FIELD=v (an unstored term)
 *                         or nopath (no :path field)
 *   del PATH              deleteDocuments(PATH) (subtree)
 *   close MILLIS          close(MILLIS)
 *   dump                  :data to OUT
 *   query PLAN COLUMNS Q  PLAN the comma-joined oak.facet.fields (- for
 *                         none), COLUMNS the comma-joined columns read, Q
 *                         `all` or `term:FIELD=VALUE`
 *
 * expected.tsv: PLAN, COLUMNS, Q, then per column the JSON, `null`, or
 * `!` and the toString of the exception getValue throws.
 */
public class FacetProbe {
    public static void main(String[] a) throws Exception {
        File out = new File(a[1]);
        NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        NodeBuilder defn = root.child("oak:index").child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        NodeBuilder props = defn.child("indexRules").child("nt:base").child("properties");
        for (String name : new String[] {"tags", "cat"}) {
            NodeBuilder prop = props.child(name);
            prop.setProperty("name", name);
            prop.setProperty("propertyIndex", true);
            prop.setProperty("facets", true);
        }
        DefaultIndexWriterFactory factory = new DefaultIndexWriterFactory(
                Mounts.defaultMountInfoProvider(), new DefaultDirectoryFactory(null, null),
                new LuceneIndexWriterConfig());
        LuceneIndexWriter w = null;
        StringBuilder expected = new StringBuilder();
        for (String line : Files.readAllLines(Paths.get(a[0]))) {
            line = line.trim();
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] p = line.split(" +");
            switch (p[0]) {
                case "set":
                    setTyped(defn, p[1], p[2]);
                    break;
                case "facets":
                    setTyped(defn.child("facets"), p[1], p[2]);
                    break;
                case "open": {
                    if (p[1].equals("reindex")) {
                        for (String child : defn.getChildNodeNames()) {
                            if (child.startsWith(":")) defn.getChildNode(child).remove();
                        }
                    }
                    w = factory.newInstance(definition(root, defn), defn, CommitInfo.EMPTY,
                            p[1].equals("reindex"));
                    break;
                }
                case "doc": {
                    Document doc = new Document();
                    boolean withPath = true;
                    FacetsConfig config = FacetHelper.getFacetsConfig(defn);
                    for (int i = 2; i < p.length; i++) {
                        String item = unescape(p[i]);
                        if (item.equals("nopath")) {
                            withPath = false;
                            continue;
                        }
                        String kind = item.substring(0, 2);
                        String rest = item.substring(2);
                        String name = rest.substring(0, rest.indexOf('='));
                        String value = rest.substring(rest.indexOf('=') + 1);
                        if (kind.equals("t:")) {
                            doc.add(new StringField(name, value, Field.Store.NO));
                            continue;
                        }
                        config.setIndexFieldName(name, FieldNames.createFacetFieldName(name));
                        if (kind.equals("m:")) {
                            config.setMultiValued(name, true);
                            for (String v : value.split("\\|")) {
                                doc.add(new SortedSetDocValuesFacetField(name, v));
                            }
                        } else {
                            doc.add(new SortedSetDocValuesFacetField(name, value));
                        }
                    }
                    if (withPath) doc.add(FieldFactory.newPathField(p[1]));
                    w.updateDocument(p[1], config.build(doc));
                    break;
                }
                case "del":
                    w.deleteDocuments(p[1]);
                    break;
                case "close":
                    w.close(Long.parseLong(p[1]));
                    break;
                case "dump":
                    dump(root, defn, out);
                    break;
                case "query":
                    expected.append(query(definition(root, defn), defn, p[1], p[2], p[3]));
                    break;
                default:
                    throw new IllegalArgumentException(line);
            }
        }
        Files.write(new File(out, "expected.tsv").toPath(), expected.toString().getBytes("UTF-8"));
        System.out.print(expected);
    }

    static void setTyped(NodeBuilder node, String name, String value) {
        if (value.equals("true") || value.equals("false")) {
            node.setProperty(name, Boolean.parseBoolean(value));
        } else if (value.startsWith("L:")) {
            node.setProperty(name, Long.parseLong(value.substring(2)));
        } else {
            node.setProperty(name, value);
        }
    }

    static String unescape(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\' && i + 5 < s.length() && s.charAt(i + 1) == 'u') {
                b.append((char) Integer.parseInt(s.substring(i + 2, i + 6), 16));
                i += 5;
            } else {
                b.append(c);
            }
        }
        return b.toString();
    }

    static LuceneIndexDefinition definition(NodeBuilder root, NodeBuilder defn) {
        return new LuceneIndexDefinition(root.getNodeState(), defn.getNodeState(), "/oak:index/lucene");
    }

    static void dump(NodeBuilder root, NodeBuilder defn, File out) throws IOException {
        LuceneIndexDefinition def = definition(root, defn);
        File sub = new File(out, "data");
        sub.mkdirs();
        Directory d = new OakDirectory(defn, ":data", def, true);
        for (String f : d.listAll()) {
            IndexInput in = d.openInput(f, IOContext.READONCE);
            byte[] bytes = new byte[(int) in.length()];
            in.readBytes(bytes, 0, bytes.length);
            in.close();
            Files.write(new File(sub, f).toPath(), bytes);
        }
        d.close();
    }

    /** A filter for which every path is accessible, as for an admin. */
    static Filter adminFilter() {
        return (Filter) Proxy.newProxyInstance(Filter.class.getClassLoader(),
                new Class<?>[] {Filter.class}, (proxy, method, args) -> {
                    if (method.getName().equals("isAccessible")) return true;
                    if (method.getName().equals("toString")) return "admin";
                    throw new UnsupportedOperationException(method.getName());
                });
    }

    static String query(LuceneIndexDefinition def, NodeBuilder defn, String planFields, String columns,
                        String q) throws IOException {
        StringBuilder line = new StringBuilder(planFields + "\t" + columns + "\t" + q);
        IndexReader reader = DirectoryReader.open(new OakDirectory(defn, ":data", def, true));
        IndexSearcher searcher = new IndexSearcher(reader);
        Query query;
        if (q.equals("all")) {
            query = new MatchAllDocsQuery();
        } else {
            String t = q.substring("term:".length());
            int eq = t.indexOf('=');
            query = new TermQuery(new Term(t.substring(0, eq), unescape(t.substring(eq + 1))));
        }
        IndexPlan.Builder builder = new IndexPlan.Builder().setFilter(adminFilter());
        if (!planFields.equals("-")) {
            builder.setAttribute(FacetHelper.ATTR_FACET_FIELDS,
                    new LinkedList<>(Arrays.asList(planFields.split(","))));
        }
        IndexPlan plan = builder.build();
        int numberOfFacets = def.getNumberOfTopFacets();
        // DelayedLuceneFacetProvider, CACHE_FACET_RESULTS and
        // EAGER_FACET_CACHE_FILL at their defaults.
        Map<String, List<FulltextIndex.Facet>> cache = new HashMap<>();
        for (String column : columns.split(",")) {
            column = unescape(column);
            line.append('\t');
            try {
                List<FulltextIndex.Facet> facets;
                String key = column + "/" + numberOfFacets;
                try {
                    if (!cache.containsKey(key)) {
                        Facets all = FacetHelper.getFacets(searcher, query, plan, def.getSecureFacetConfiguration());
                        if (all != null) {
                            for (String c : FacetHelper.getFacetColumnNamesFromPlan(plan)) {
                                cache.put(c + "/" + numberOfFacets, uncached(all, numberOfFacets, c));
                            }
                        }
                    }
                    if (cache.containsKey(key)) {
                        facets = cache.get(key);
                    } else {
                        Facets all = FacetHelper.getFacets(searcher, query, plan, def.getSecureFacetConfiguration());
                        facets = null;
                        if (all != null) {
                            facets = uncached(all, numberOfFacets, column);
                        }
                        cache.put(key, facets);
                    }
                } catch (IOException | RuntimeException e) {
                    throw new RuntimeException(e);
                }
                if (facets == null) {
                    line.append("null");
                } else {
                    JsopWriter writer = new JsopBuilder();
                    writer.object();
                    for (FulltextIndex.Facet f : facets) {
                        writer.key(f.getLabel()).value(f.getCount());
                    }
                    writer.endObject();
                    line.append(writer.toString());
                }
            } catch (RuntimeException e) {
                line.append('!').append(e.toString());
            }
        }
        reader.close();
        return line.append('\n').toString();
    }

    static List<FulltextIndex.Facet> uncached(Facets facets, int numberOfFacets, String column)
            throws IOException {
        String field = FulltextIndex.parseFacetField(column);
        try {
            FacetResult top = facets.getTopChildren(numberOfFacets, field);
            if (top == null) return null;
            List<FulltextIndex.Facet> res = new ArrayList<>();
            for (LabelAndValue lav : top.labelValues) {
                res.add(new FulltextIndex.Facet(lav.label, lav.value.intValue()));
            }
            return Collections.unmodifiableList(res);
        } catch (IllegalArgumentException iae) {
            return null;
        }
    }
}
