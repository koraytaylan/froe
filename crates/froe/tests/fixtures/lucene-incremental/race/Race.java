import java.io.*;
import java.security.MessageDigest;
import java.util.*;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.store.*;
import org.apache.lucene.util.Version;

/**
 * Forces the two interleavings of a near-real-time reader's merge and the
 * writer's close: the merge thread first (no delay), or close first (the
 * merge thread sleeps before IndexWriter.merge). Prints the commit.
 * Args: scenario (mergeonly|both|none) delayMillis
 */
public class Race {
  static volatile long delay;

  static final class SlowCms extends ConcurrentMergeScheduler {
    @Override
    protected void doMerge(MergePolicy.OneMerge merge) throws IOException {
      if (delay > 0) {
        try { Thread.sleep(delay); } catch (InterruptedException e) { throw new RuntimeException(e); }
      }
      super.doMerge(merge);
    }
  }

  static Document doc(String path, int words) {
    Document d = new Document();
    d.add(new StringField(":path", path, Field.Store.YES));
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < words; i++) b.append("w").append(i).append(' ');
    d.add(new TextField("body", b.toString(), Field.Store.NO));
    return d;
  }

  public static void main(String[] a) throws Exception {
    String scenario = a[0];
    delay = Long.parseLong(a[1]);
    boolean pairs = a.length > 2;
    Directory dir = new RAMDirectory();
    // Twelve one-document segments, the last two the smallest.
    for (int i = 0; i < 12; i++) {
      IndexWriterConfig c = new IndexWriterConfig(Version.LUCENE_47, new WhitespaceAnalyzer(Version.LUCENE_47));
      c.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
      IndexWriter w = new IndexWriter(dir, c);
      w.updateDocument(new Term(":path", "/n" + i), doc("/n" + i, i < 10 ? 40 : 2));
      if (pairs) w.updateDocument(new Term(":path", "/n" + i + "b"), doc("/n" + i + "b", i < 10 ? 40 : 2));
      w.close();
    }
    IndexWriterConfig c = new IndexWriterConfig(Version.LUCENE_47, new WhitespaceAnalyzer(Version.LUCENE_47));
    SlowCms cms = new SlowCms();
    cms.setMaxMergesAndThreads(1, 1);
    c.setMergeScheduler(cms);
    c.setMergePolicy(new TieredMergePolicy());
    IndexWriter w = new IndexWriter(dir, c);
    if (scenario.equals("mergeonly") || scenario.equals("both")) {
      w.deleteDocuments(new Term(":path", "/n0"));
    }
    if (scenario.equals("both")) {
      w.deleteDocuments(new Term(":path", "/n11"));
    }
    if (scenario.equals("pairmerge") || scenario.equals("pairboth")) {
      w.deleteDocuments(new Term(":path", "/n5"));
    }
    if (scenario.equals("pairboth")) {
      w.deleteDocuments(new Term(":path", "/n0"));
    }
    w.updateDocument(new Term(":path", "/x"), doc("/x", 3));
    DirectoryReader r = DirectoryReader.open(w, false);
    r.close();
    w.close();
    SegmentInfos infos = new SegmentInfos();
    infos.read(dir);
    StringBuilder out = new StringBuilder();
    out.append("version=").append(infos.getVersion()).append(" gen=").append(infos.getGeneration())
       .append(" counter=").append(infos.counter).append('\n');
    for (SegmentCommitInfo info : infos) {
      out.append(info.info.name).append(" docs=").append(info.info.getDocCount())
         .append(" del=").append(info.getDelCount()).append(" delGen=").append(info.getDelGen())
         .append(" cfs=").append(info.info.getUseCompoundFile())
         .append(" mergeFactor=").append(info.info.getDiagnostics().get("mergeFactor")).append('\n');
    }
    String[] files = dir.listAll();
    Arrays.sort(files);
    for (String f : files) {
      if (f.endsWith(".si")) continue;
      IndexInput in = dir.openInput(f, IOContext.DEFAULT);
      byte[] bytes = new byte[(int) in.length()];
      in.readBytes(bytes, 0, bytes.length);
      in.close();
      byte[] sha = MessageDigest.getInstance("SHA-256").digest(bytes);
      out.append(f).append(' ').append(bytes.length).append(' ')
         .append(String.format("%02x%02x%02x%02x", sha[0], sha[1], sha[2], sha[3])).append('\n');
    }
    System.out.print(out);
  }
}
