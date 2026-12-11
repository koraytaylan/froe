import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.lucene.FieldFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.DefaultDirectoryFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.SuggestHelper;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.DefaultIndexWriterFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriterConfig;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.mount.Mounts;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.lucene.document.*;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexReader;
import org.apache.lucene.queryparser.classic.QueryParser;
import org.apache.lucene.queryparser.classic.QueryParserBase;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.TopDocs;
import org.apache.lucene.search.suggest.Lookup;
import org.apache.lucene.search.suggest.analyzing.AnalyzingInfixSuggester;
import org.apache.lucene.store.*;
import org.apache.lucene.util.Version;

/**
 * The oracle of task 1362 (plan 0013): oak-lucene 1.90.0's own
 * DefaultIndexWriter writes :data and :suggest-data for a definition with
 * useInSuggest (as SugProbe in lucene-incremental/suggest does), then every
 * `lookup` line replays LucenePropertyIndex's suggest branch over them:
 * the native string through `replace("suggest?", "")` and
 * SuggestHelper.getSuggestQuery, SuggestHelper.getSuggestions over
 * SuggestHelper.getLookup(:suggest-data, definition.getAnalyzer()), then
 * the ACL re-check with QueryParser(LUCENE_47, ":suggest", …) over :data,
 * top 100, for an admin whose every path is accessible.
 *
 * Script lines:
 *   set NAME VALUE                    a definition property (true/false: boolean)
 *   open reindex|update               a new writer over the definition
 *   upd PATH words_with_underscores   updateDocument(:path, :suggest)
 *   del PATH                          deleteDocuments(PATH) (subtree)
 *   close MILLIS                      close(MILLIS)
 *   dump                              :data and :suggest-data to OUT
 *   lookup NATIVE                     the suggest branch; NATIVE's '_' are spaces
 *   lookupunder PATH NATIVE           the same under isdescendantnode(PATH)
 *
 * expected.tsv: NATIVE, the lookup's results (key=weight, '|'-joined), the
 * rows emitted, and the class of the exception loadDocs would catch (or -).
 */
public class SuggestProbe {
    public static void main(String[] a) throws Exception {
        File out = new File(a[1]);
        NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        NodeBuilder defn = root.child("oak:index").child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        NodeBuilder prop = defn.child("indexRules").child("nt:base").child("properties").child("title");
        prop.setProperty("name", "title");
        prop.setProperty("analyzed", true);
        prop.setProperty("useInSuggest", true);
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
                    if (p[2].equals("true") || p[2].equals("false")) {
                        defn.setProperty(p[1], Boolean.parseBoolean(p[2]));
                    } else {
                        defn.setProperty(p[1], p[2]);
                    }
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
                case "upd": {
                    Document doc = new Document();
                    doc.add(FieldFactory.newPathField(p[1]));
                    if (p.length > 2) doc.add(FieldFactory.newSuggestField(p[2].replace('_', ' ')));
                    if (definition(root, defn).evaluatePathRestrictions()) {
                        // LuceneDocumentMaker.makeDocument's ancestors field.
                        doc.add(FieldFactory.newAncestorsField(
                                org.apache.jackrabbit.oak.commons.PathUtils.getParentPath(p[1])));
                    }
                    w.updateDocument(p[1], doc);
                    break;
                }
                case "del":
                    w.deleteDocuments(p[1]);
                    break;
                case "close": {
                    long millis = Long.parseLong(p[1]);
                    if (w.close(millis)) {
                        Calendar c = Calendar.getInstance(TimeZone.getTimeZone("UTC"));
                        c.setTimeInMillis(millis);
                        defn.child(":status").setProperty("lastUpdated",
                                org.apache.jackrabbit.util.ISO8601.format(c), Type.DATE);
                    }
                    break;
                }
                case "dump":
                    dump(root, defn, out);
                    break;
                case "lookup":
                    expected.append(lookup(definition(root, defn), defn, null,
                            line.substring("lookup ".length()).replace('_', ' ')));
                    break;
                case "lookupunder":
                    expected.append(lookup(definition(root, defn), defn, p[1],
                            p[2].replace('_', ' ')));
                    break;
                default:
                    throw new IllegalArgumentException(line);
            }
        }
        Files.write(new File(out, "expected.tsv").toPath(), expected.toString().getBytes("UTF-8"));
        System.out.print(expected);
    }

    static LuceneIndexDefinition definition(NodeBuilder root, NodeBuilder defn) {
        return new LuceneIndexDefinition(root.getNodeState(), defn.getNodeState(), "/oak:index/lucene");
    }

    static void dump(NodeBuilder root, NodeBuilder defn, File out) throws IOException {
        LuceneIndexDefinition def = definition(root, defn);
        for (String name : new String[] {":data", ":suggest-data"}) {
            if (!defn.hasChildNode(name)) continue;
            File sub = new File(out, name.substring(1));
            sub.mkdirs();
            Directory d = new OakDirectory(defn, name, def, true);
            for (String f : d.listAll()) {
                IndexInput in = d.openInput(f, IOContext.READONCE);
                byte[] bytes = new byte[(int) in.length()];
                in.readBytes(bytes, 0, bytes.length);
                in.close();
                Files.write(new File(sub, f).toPath(), bytes);
            }
            d.close();
        }
    }

    /**
     * `under` is the path of an ALL_CHILDREN restriction (isdescendantnode),
     * added as LucenePropertyIndex.addDescendantClauseIfRequired adds it.
     */
    static String lookup(LuceneIndexDefinition def, NodeBuilder defn, String under, String nativeQuery)
            throws IOException {
        StringBuilder raw = new StringBuilder();
        StringBuilder rows = new StringBuilder();
        String error = "-";
        IndexReader reader = DirectoryReader.open(new OakDirectory(defn, ":data", def, true));
        IndexSearcher searcher = new IndexSearcher(reader);
        AnalyzingInfixSuggester lookup = defn.hasChildNode(":suggest-data")
                ? SuggestHelper.getLookup(new OakDirectory(defn, ":suggest-data", def, true), def.getAnalyzer())
                : null;
        try {
            SuggestHelper.SuggestQuery query = SuggestHelper.getSuggestQuery(nativeQuery.replace("suggest?", ""));
            List<Lookup.LookupResult> results = SuggestHelper.getSuggestions(lookup, query);
            for (Lookup.LookupResult r : results) {
                raw.append(raw.length() == 0 ? "" : "|").append(r.key).append('=').append(r.value);
            }
            QueryParser parser = new QueryParser(Version.LUCENE_47, ":suggest",
                    def.isSuggestAnalyzed() ? def.getAnalyzer() : SuggestHelper.getAnalyzer());
            for (Lookup.LookupResult r : results) {
                Query q = parser.parse("\"" + QueryParserBase.escape(r.key.toString()) + "\"");
                if (under != null && !under.equals("/") && def.evaluatePathRestrictions()) {
                    org.apache.lucene.search.BooleanQuery composite = new org.apache.lucene.search.BooleanQuery();
                    composite.add(q, org.apache.lucene.search.BooleanClause.Occur.MUST);
                    composite.add(new org.apache.lucene.search.TermQuery(
                            org.apache.jackrabbit.oak.plugins.index.lucene.TermFactory.newAncestorTerm(under)),
                            org.apache.lucene.search.BooleanClause.Occur.MUST);
                    q = composite;
                }
                TopDocs top = searcher.search(q, 100);
                if (top.totalHits > 0) {
                    searcher.doc(top.scoreDocs[0].doc);
                    rows.append(rows.length() == 0 ? "" : "|").append(r.key).append('=').append(r.value);
                }
            }
        } catch (Exception e) {
            error = e.getClass().getName();
        }
        reader.close();
        return (under == null ? "" : under + " ") + nativeQuery + "\t" + raw + "\t" + rows + "\t" + error + "\n";
    }
}
