import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneDocumentMaker;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.DefaultDirectoryFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.MoreLikeThisHelper;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.fv.SimSearchUtils;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.DefaultIndexWriterFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriterConfig;
import org.apache.jackrabbit.oak.plugins.index.search.IndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.search.PropertyDefinition;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.mount.Mounts;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.lucene.document.Document;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexReader;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.ScoreDoc;
import org.apache.lucene.search.TopDocs;
import org.apache.lucene.store.*;

/**
 * The oracle of task 1363 (plan 0013): oak-lucene 1.90.0's own
 * LuceneDocumentMaker and DefaultIndexWriter write :data for a definition
 * (rule nt:base), then every `mlt` line replays LucenePropertyIndex's `mlt?`
 * branch over it: `replace("mlt?", "")`, then — as getLuceneRequest chooses —
 * SimSearchUtils.getSimilarityQuery when some defined rule has similarity
 * properties, else MoreLikeThisHelper.getMoreLikeThis with the definition's
 * analyzer; the query searched for its top 50 (Oak's first batch); and, when
 * more than one hit came back and some similarity property has
 * similarityRerank, SimSearchUtils.bruteForceFVRerank over them.
 *
 * Script lines:
 *   set NAME VALUE                 a definition property (true/false: boolean)
 *   prop NAME FLAG|!FLAG|KEY=VALUE ...
 *                                  indexRules/nt:base/properties/NAME: a flag is
 *                                  true, a !flag false, a value a string
 *   open reindex|update            a new writer over the definition
 *   node PATH NAME=VALUE ...       makeDocument + updateDocument; '_' is a space,
 *                                  '|' separates the values of a STRINGS property
 *   del PATH                       deleteDocuments(PATH) (subtree)
 *   close MILLIS                   close(MILLIS)
 *   dump                           :data to OUT
 *   mlt NATIVE                     the mlt? branch for the native string ('_' a space)
 *
 * expected.tsv, per `mlt` line: NATIVE; the query's toString (`null` when
 * none was built, `!Class: message` when building threw); the top 50 hits as
 * `path=floatBits` ('|'-joined, `-` without a query); and the reranked hits
 * (`-` when no rerank runs, `!Class` when it threw). Every char outside
 * printable ASCII, and `\`, is written as `\\uXXXX`.
 */
public class SimilarProbe {
    public static void main(String[] a) throws Exception {
        File out = new File(a[1]);
        NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        NodeBuilder defn = root.child("oak:index").child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        NodeBuilder props = defn.child("indexRules").child("nt:base").child("properties");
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
                case "prop": {
                    NodeBuilder prop = props.child(p[1]);
                    prop.setProperty("name", p[1]);
                    for (int i = 2; i < p.length; i++) {
                        int eq = p[i].indexOf('=');
                        if (eq < 0 && p[i].startsWith("!")) {
                            prop.setProperty(p[i].substring(1), false);
                        } else if (eq < 0) {
                            prop.setProperty(p[i], true);
                        } else {
                            prop.setProperty(p[i].substring(0, eq), p[i].substring(eq + 1));
                        }
                    }
                    break;
                }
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
                case "node": {
                    NodeBuilder node = EmptyNodeState.EMPTY_NODE.builder();
                    node.setProperty("jcr:primaryType", "nt:base", Type.NAME);
                    for (int i = 2; i < p.length; i++) {
                        int eq = p[i].indexOf('=');
                        String name = p[i].substring(0, eq);
                        String value = p[i].substring(eq + 1).replace('_', ' ');
                        if (value.indexOf('|') >= 0) {
                            node.setProperty(name, Arrays.asList(value.split("\\|", -1)), Type.STRINGS);
                        } else {
                            node.setProperty(name, value);
                        }
                    }
                    NodeState state = node.getNodeState();
                    LuceneIndexDefinition def = definition(root, defn);
                    // No node-type registry in this root, so the rules are not
                    // registered by type: take the one defined rule.
                    IndexDefinition.IndexingRule rule = def.getDefinedRules().get(0);
                    Document doc = new LuceneDocumentMaker(def, rule, p[1]).makeDocument(state);
                    if (doc != null) w.updateDocument(p[1], doc);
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
                case "mlt":
                    expected.append(mlt(definition(root, defn), defn, p[1].replace('_', ' ')));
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

    static String hits(IndexSearcher searcher, ScoreDoc[] docs) throws IOException {
        StringBuilder b = new StringBuilder();
        for (ScoreDoc d : docs) {
            if (b.length() > 0) b.append('|');
            b.append(searcher.doc(d.doc).get(":path")).append('=')
                    .append(Integer.toHexString(Float.floatToIntBits(d.score)));
        }
        return b.toString();
    }

    static String mlt(LuceneIndexDefinition def, NodeBuilder defn, String nativeQuery) throws IOException {
        IndexReader reader = DirectoryReader.open(new OakDirectory(defn, ":data", def, true));
        IndexSearcher searcher = new IndexSearcher(reader);
        String mltQueryString = nativeQuery.replace("mlt?", "");
        List<PropertyDefinition> sp = new LinkedList<>();
        List<PropertyDefinition> rerank = new LinkedList<>();
        for (IndexDefinition.IndexingRule r : def.getDefinedRules()) {
            sp.addAll(r.getSimilarityProperties());
            for (PropertyDefinition pd : r.getSimilarityProperties()) {
                if (pd.similarityRerank) rerank.add(pd);
            }
        }
        String built;
        String found = "-";
        String reranked = "-";
        Query query = null;
        try {
            query = sp.isEmpty()
                    ? MoreLikeThisHelper.getMoreLikeThis(reader, def.getAnalyzer(), mltQueryString)
                    : SimSearchUtils.getSimilarityQuery(sp, reader, mltQueryString);
            built = query == null ? "null" : escape(query.toString());
        } catch (Exception e) {
            built = "!" + e.getClass().getName() + ": " + escape(String.valueOf(e.getMessage()));
        }
        if (query != null) {
            TopDocs docs = searcher.search(query, 50);
            found = hits(searcher, docs.scoreDocs);
            if (docs.scoreDocs.length > 1 && !rerank.isEmpty()) {
                try {
                    SimSearchUtils.bruteForceFVRerank(rerank, docs, searcher);
                    reranked = hits(searcher, docs.scoreDocs);
                } catch (Exception e) {
                    reranked = "!" + e.getClass().getName();
                }
            }
        }
        reader.close();
        return nativeQuery + "\t" + built + "\t" + found + "\t" + reranked + "\n";
    }
}
