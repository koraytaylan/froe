import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.commons.PathUtils;
import org.apache.jackrabbit.oak.plugins.index.lucene.FieldFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.TermFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.DefaultDirectoryFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.util.SpellcheckHelper;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.DefaultIndexWriterFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriterConfig;
import org.apache.jackrabbit.oak.plugins.index.search.FieldNames;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.mount.Mounts;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.lucene.document.*;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexReader;
import org.apache.lucene.queryparser.classic.QueryParser;
import org.apache.lucene.queryparser.classic.QueryParserBase;
import org.apache.lucene.search.BooleanClause;
import org.apache.lucene.search.BooleanQuery;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.Query;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.search.TopDocs;
import org.apache.lucene.search.spell.SuggestWord;
import org.apache.lucene.store.*;
import org.apache.lucene.util.Version;

/**
 * The oracle of task 1361 (plan 0013): oak-lucene 1.90.0's own
 * DefaultIndexWriter writes :data for a definition with useInSpellcheck,
 * each document carrying the fields LuceneDocumentMaker gives it (:path,
 * :spellcheck through the writer's shingle analyzer, :fulltext through the
 * definition's analyzer, :ancestors when path restrictions are evaluated),
 * then every `lookup` line replays LucenePropertyIndex's spellcheck branch
 * over it: the native string through `replace("spellcheck?", "")` and
 * SpellcheckHelper.getSpellcheckQuery, SpellcheckHelper.getSpellcheck
 * (DirectSpellChecker.suggestSimilar), then the ACL re-check with
 * QueryParser(LUCENE_47, aclCheckField, definition.getAnalyzer())
 * .createPhraseQuery over :data, top 100, for an admin whose every path is
 * accessible.
 *
 * Script lines:
 *   set NAME VALUE              a definition property (true/false: boolean)
 *   prop NAME VALUE             a property of the `title` property definition
 *   analyzer CLASS              analyzers/default with that class
 *   open reindex|update         a new writer over the definition
 *   upd PATH SPELL [FULL]       updateDocument; '_' are spaces, '-' is none;
 *                               FULL defaults to SPELL when the definition is
 *                               full-text enabled
 *   del PATH                    deleteDocuments(PATH) (subtree)
 *   close MILLIS                close(MILLIS)
 *   dump                        :data to OUT
 *   lookup NATIVE               the spellcheck branch; NATIVE's '_' are spaces
 *   lookupunder PATH NATIVE     the same under isdescendantnode(PATH)
 *
 * expected.tsv: NATIVE; the suggestions (string=score bits in hex=freq,
 * '|'-joined); the re-check queries' toString, '|'-joined, up to the one
 * that failed; the rows emitted; and the class of the exception loadDocs
 * would catch (or -).
 */
public class SpellcheckProbe {
    public static void main(String[] a) throws Exception {
        File out = new File(a[1]);
        NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        NodeBuilder defn = root.child("oak:index").child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        NodeBuilder prop = defn.child("indexRules").child("nt:base").child("properties").child("title");
        prop.setProperty("name", "title");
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
                    set(defn, p[1], p[2]);
                    break;
                case "prop":
                    set(prop, p[1], p[2]);
                    break;
                case "analyzer":
                    defn.child("analyzers").child("default").setProperty("class", p[1]);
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
                    LuceneIndexDefinition def = definition(root, defn);
                    Document doc = new Document();
                    doc.add(FieldFactory.newPathField(p[1]));
                    String spell = text(p[2]);
                    String full = p.length > 3 ? text(p[3]) : (def.isFullTextEnabled() ? spell : null);
                    if (spell != null) {
                        // LuceneDocumentMaker.addSpellcheckField.
                        doc.add(FieldFactory.newPropertyField(FieldNames.SPELLCHECK, spell, true, false));
                    }
                    if (full != null) {
                        doc.add(FieldFactory.newFulltextField(full));
                    }
                    if (def.evaluatePathRestrictions()) {
                        // LuceneDocumentMaker.makeDocument's ancestors field.
                        doc.add(FieldFactory.newAncestorsField(PathUtils.getParentPath(p[1])));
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

    static void set(NodeBuilder node, String name, String value) {
        if (value.equals("true") || value.equals("false")) {
            node.setProperty(name, Boolean.parseBoolean(value));
        } else {
            node.setProperty(name, value);
        }
    }

    static String text(String argument) {
        return argument.equals("-") ? null : argument.replace('_', ' ');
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

    /**
     * `under` is the path of an ALL_CHILDREN restriction (isdescendantnode),
     * added as LucenePropertyIndex.addDescendantClauseIfRequired adds it.
     */
    static String lookup(LuceneIndexDefinition def, NodeBuilder defn, String under, String nativeQuery)
            throws IOException {
        StringBuilder raw = new StringBuilder();
        StringBuilder queries = new StringBuilder();
        StringBuilder rows = new StringBuilder();
        String error = "-";
        IndexReader reader = DirectoryReader.open(new OakDirectory(defn, ":data", def, true));
        IndexSearcher searcher = new IndexSearcher(reader);
        try {
            SpellcheckHelper.SpellcheckQuery query = SpellcheckHelper.getSpellcheckQuery(
                    nativeQuery.replace("spellcheck?", ""), reader);
            SuggestWord[] words = SpellcheckHelper.getSpellcheck(query);
            for (SuggestWord word : words) {
                raw.append(raw.length() == 0 ? "" : "|").append(word.string).append('=')
                        .append(Integer.toHexString(Float.floatToIntBits(word.score))).append('=')
                        .append(word.freq);
            }
            String aclCheckField = def.isFullTextEnabled() ? FieldNames.FULLTEXT : FieldNames.SPELLCHECK;
            QueryParser qp = new QueryParser(Version.LUCENE_47, aclCheckField, def.getAnalyzer());
            boolean first = true;
            for (SuggestWord word : words) {
                Query q = qp.createPhraseQuery(aclCheckField, QueryParserBase.escape(word.string));
                if (under != null && !PathUtils.denotesRoot(under) && def.evaluatePathRestrictions()) {
                    BooleanQuery composite = new BooleanQuery();
                    composite.add(q, BooleanClause.Occur.MUST);
                    composite.add(new TermQuery(TermFactory.newAncestorTerm(under)), BooleanClause.Occur.MUST);
                    q = composite;
                }
                queries.append(first ? "" : "|").append(String.valueOf(q));
                first = false;
                TopDocs top = searcher.search(q, 100);
                if (top.totalHits > 0) {
                    searcher.doc(top.scoreDocs[0].doc);
                    rows.append(rows.length() == 0 ? "" : "|").append(word.string);
                }
            }
        } catch (Exception e) {
            error = e.getClass().getName();
        }
        reader.close();
        return (under == null ? "" : under + " ") + nativeQuery + "\t" + raw + "\t" + queries + "\t"
                + rows + "\t" + error + "\n";
    }
}
