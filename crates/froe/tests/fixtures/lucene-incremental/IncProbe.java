import java.io.*;
import java.nio.file.*;
import java.util.*;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.search.PrefixQuery;
import org.apache.lucene.store.*;
import org.apache.lucene.util.*;

/**
 * Replays a script of Oak-shaped writer calls through oak-lucene 1.90.0's
 * inlined Lucene, with DefaultIndexWriter's configuration, and copies the
 * directory after every close.
 *
 * Script lines:
 *   open [codec]          new IndexWriter (CREATE_OR_APPEND); codec oak|lucene46
 *   upd PATH f=v ...      updateDocument(:path=PATH, doc)
 *   add PATH f=v ...      addDocument(doc)
 *   del PATH              deleteDocuments(term) + deleteDocuments(prefix PATH/)
 *   close                 writer.close(), then dump to OUT/<n>
 * Field specs: s:name=value (StringField, not stored), t:name=a_b_c (TextField,
 * underscores become spaces), n:name=123 (NumericDocValuesField),
 * d:name=value (SortedDocValuesField), st:name=value (StoredField).
 */
public class IncProbe {
    public static void main(String[] a) throws Exception {
        File dir = new File(a[1]);
        File out = new File(a[2]);
        Directory d = FSDirectory.open(dir, NoLockFactory.getNoLockFactory());
        IndexWriter w = null;
        int closes = 0;
        String mergePolicy = a.length > 3 ? a[3] : "tiered";
        for (String line : Files.readAllLines(Paths.get(a[0]))) {
            line = line.trim();
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] p = line.split(" +");
            switch (p[0]) {
                case "open": {
                    IndexWriterConfig c = new IndexWriterConfig(Version.LUCENE_47, new WhitespaceAnalyzer(Version.LUCENE_47));
                    if (p.length > 1 && p[1].equals("lucene46")) {
                        c.setCodec(new org.apache.lucene.codecs.lucene46.Lucene46Codec());
                    } else {
                        c.setCodec(new org.apache.jackrabbit.oak.plugins.index.lucene.OakCodec());
                    }
                    ConcurrentMergeScheduler cms = new ConcurrentMergeScheduler();
                    cms.setMaxMergesAndThreads(1, 1);
                    c.setMergeScheduler(cms);
                    c.setRAMBufferSizeMB(IndexWriterConfig.DEFAULT_RAM_BUFFER_SIZE_MB);
                    c.setMaxBufferedDeleteTerms(IndexWriterConfig.DISABLE_AUTO_FLUSH);
                    if (mergePolicy.equals("no")) c.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
                    else if (mergePolicy.equals("mitigated")) c.setMergePolicy(new org.apache.jackrabbit.oak.plugins.index.lucene.writer.CommitMitigatingTieredMergePolicy());
                    else c.setMergePolicy(new TieredMergePolicy());
                    w = new IndexWriter(d, c);
                    break;
                }
                case "sleep":
                    Thread.sleep(Long.parseLong(p[1]));
                    break;
                case "upd":
                case "add": {
                    Document doc = new Document();
                    doc.add(new StringField(":path", p[1], Field.Store.YES));
                    for (int i = 2; i < p.length; i++) {
                        String spec = p[i];
                        int colon = spec.indexOf(':');
                        int eq = spec.indexOf('=');
                        String kind = spec.substring(0, colon);
                        String name = spec.substring(colon + 1, eq);
                        String value = spec.substring(eq + 1);
                        switch (kind) {
                            case "s": doc.add(new StringField(name, value, Field.Store.NO)); break;
                            case "t": doc.add(new TextField(name, value.replace('_', ' '), Field.Store.NO)); break;
                            case "n": doc.add(new NumericDocValuesField(name, Long.parseLong(value))); break;
                            case "d": doc.add(new SortedDocValuesField(name, new BytesRef(value))); break;
                            case "st": doc.add(new StoredField(name, value)); break;
                            default: throw new IllegalArgumentException(spec);
                        }
                    }
                    try {
                        if (p[0].equals("upd")) w.updateDocument(new Term(":path", p[1]), doc);
                        else w.addDocument(doc);
                    } catch (IllegalArgumentException e) {
                        // As Oak's editor goes on past a document Lucene refuses.
                        System.out.println("IAE " + p[1] + ": " + e.getMessage());
                    }
                    break;
                }
                case "del":
                    w.deleteDocuments(new Term(":path", p[1]));
                    w.deleteDocuments(new PrefixQuery(new Term(":path", p[1] + "/")));
                    break;
                case "close": {
                    w.close();
                    w = null;
                    closes++;
                    File target = new File(out, Integer.toString(closes));
                    target.mkdirs();
                    StringBuilder sb = new StringBuilder();
                    String[] names = d.listAll();
                    Arrays.sort(names);
                    for (String f : names) {
                        Files.copy(new File(dir, f).toPath(), new File(target, f).toPath(), StandardCopyOption.REPLACE_EXISTING);
                        sb.append("file ").append(f).append(' ').append(d.fileLength(f)).append('\n');
                    }
                    SegmentInfos sis = new SegmentInfos();
                    sis.read(d);
                    sb.append("generation=").append(sis.getGeneration()).append(" version=").append(sis.getVersion()).append(" counter=").append(sis.counter).append('\n');
                    for (SegmentCommitInfo ci : sis) {
                        sb.append("seg ").append(ci.info.name).append(" docs=").append(ci.info.getDocCount())
                          .append(" delGen=").append(ci.getDelGen()).append(" delCount=").append(ci.getDelCount())
                          .append(" cfs=").append(ci.info.getUseCompoundFile())
                          .append(" size=").append(ci.sizeInBytes())
                          .append(" diag=").append(ci.info.getDiagnostics()).append('\n');
                    }
                    Files.write(new File(target, "STATE.txt").toPath(), sb.toString().getBytes("UTF-8"));
                    System.out.print("== close " + closes + "\n" + sb);
                    break;
                }
                default:
                    throw new IllegalArgumentException(line);
            }
        }
    }
}
