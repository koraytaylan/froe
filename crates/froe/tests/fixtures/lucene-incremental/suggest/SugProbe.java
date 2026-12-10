import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.jackrabbit.oak.api.PropertyState;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.lucene.FieldFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.DefaultDirectoryFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.directory.OakDirectory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.DefaultIndexWriterFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriter;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.LuceneIndexWriterConfig;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.commit.CommitInfo;
import org.apache.jackrabbit.oak.spi.mount.Mounts;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.lucene.document.*;
import org.apache.lucene.store.*;

/**
 * Drives oak-lucene 1.90.0's own DefaultIndexWriter over an in-memory
 * definition with useInSuggest, and dumps :data and :suggest-data after
 * every close.
 *
 * Script lines:
 *   open reindex|update [policy]  a new writer over the definition
 *   upd PATH words_with_underscores   updateDocument(:path, :suggest)
 *   del PATH                          deleteDocuments(PATH) (subtree)
 *   close MILLIS                      close(MILLIS), dump to OUT/<n>
 */
public class SugProbe {
    public static void main(String[] a) throws Exception {
        File out = new File(a[1]);
        NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        NodeBuilder defn = root.child("oak:index").child("lucene");
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        defn.setProperty("compatVersion", 2L);
        if (a.length > 2) defn.setProperty("mergePolicy", a[2]);
        NodeBuilder prop = defn.child("indexRules").child("nt:base").child("properties").child("title");
        prop.setProperty("name", "title");
        prop.setProperty("analyzed", true);
        prop.setProperty("useInSuggest", true);
        DefaultIndexWriterFactory factory = new DefaultIndexWriterFactory(
                Mounts.defaultMountInfoProvider(), new DefaultDirectoryFactory(null, null),
                new LuceneIndexWriterConfig());
        LuceneIndexWriter w = null;
        int closes = 0;
        for (String line : Files.readAllLines(Paths.get(a[0]))) {
            line = line.trim();
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] p = line.split(" +");
            switch (p[0]) {
                case "open": {
                    if (p[1].equals("reindex")) {
                        // IndexUpdate.removeIndexState: every hidden child.
                        for (String child : defn.getChildNodeNames()) {
                            if (child.startsWith(":")) defn.getChildNode(child).remove();
                        }
                    }
                    if (p.length > 2) {
                        defn.setProperty("mergePolicy", p[2]);
                    } else if (a.length <= 2) {
                        defn.removeProperty("mergePolicy");
                    }
                    LuceneIndexDefinition def = new LuceneIndexDefinition(root.getNodeState(),
                            defn.getNodeState(), "/oak:index/lucene");
                    w = factory.newInstance(def, defn, CommitInfo.EMPTY, p[1].equals("reindex"));
                    break;
                }
                case "upd": {
                    Document doc = new Document();
                    doc.add(FieldFactory.newPathField(p[1]));
                    if (p.length > 2) doc.add(FieldFactory.newSuggestField(p[2].replace('_', ' ')));
                    w.updateDocument(p[1], doc);
                    break;
                }
                case "del":
                    w.deleteDocuments(p[1]);
                    break;
                case "close": {
                    long millis = Long.parseLong(p[1]);
                    boolean updated = w.close(millis);
                    if (updated) {
                        // LuceneIndexEditorContext.closeWriter's :status.
                        Calendar c = Calendar.getInstance(TimeZone.getTimeZone("UTC"));
                        c.setTimeInMillis(millis);
                        defn.child(":status").setProperty("lastUpdated",
                                org.apache.jackrabbit.util.ISO8601.format(c), Type.DATE);
                    }
                    closes++;
                    File dir = new File(out, Integer.toString(closes));
                    dir.mkdirs();
                    LuceneIndexDefinition def = new LuceneIndexDefinition(root.getNodeState(),
                            defn.getNodeState(), "/oak:index/lucene");
                    StringBuilder state = new StringBuilder("updated=" + updated + "\n");
                    for (String name : new String[] {":data", ":suggest-data"}) {
                        state.append(name).append(" exists=").append(defn.hasChildNode(name)).append('\n');
                        if (!defn.hasChildNode(name)) continue;
                        for (PropertyState ps : defn.getChildNode(name).getProperties()) {
                            if (ps.getName().equals(":dirListing")) continue;
                            state.append("  @").append(ps.getName()).append('=').append(ps.isArray() ? String.valueOf(ps.getValue(Type.STRINGS)) : ps.getValue(Type.STRING)).append('\n');
                        }
                        File sub = new File(dir, name.substring(1));
                        sub.mkdirs();
                        Directory d = new OakDirectory(defn, name, def, true);
                        String[] files = d.listAll();
                        Arrays.sort(files);
                        for (String f : files) {
                            IndexInput in = d.openInput(f, IOContext.READONCE);
                            byte[] bytes = new byte[(int) in.length()];
                            in.readBytes(bytes, 0, bytes.length);
                            in.close();
                            Files.write(new File(sub, f).toPath(), bytes);
                            state.append("  ").append(f).append(' ').append(bytes.length).append('\n');
                        }
                        d.close();
                    }
                    if (defn.hasChildNode(":status")) {
                        for (PropertyState ps : defn.getChildNode(":status").getProperties()) {
                            state.append(":status @").append(ps.getName()).append('=').append(ps.isArray() ? String.valueOf(ps.getValue(Type.STRINGS)) : ps.getValue(Type.STRING)).append('\n');
                        }
                    }
                    Files.write(new File(dir, "STATE.txt").toPath(), state.toString().getBytes("UTF-8"));
                    System.out.print("close " + closes + "\n" + state);
                    break;
                }
                default:
                    throw new IllegalArgumentException(line);
            }
        }
    }
}
