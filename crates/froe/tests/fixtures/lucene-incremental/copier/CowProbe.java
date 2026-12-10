import java.io.*;
import java.util.*;
import java.util.concurrent.*;
import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.index.lucene.FieldFactory;
import org.apache.jackrabbit.oak.plugins.index.lucene.IndexCopier;
import org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition;
import org.apache.jackrabbit.oak.plugins.index.lucene.writer.IndexWriterUtils;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.store.*;

/**
 * Drives oak-lucene 1.90.0's own IndexCopier / CopyOnWriteDirectory under
 * the two extreme schedules of its copier thread, and prints what reaches
 * the remote directory (the BufferedOakDirectory whose files go to the
 * blob store): every createOutput ("upload") and deleteFile, in order,
 * then the remote's listing.
 *
 *   lazy   the copier thread runs no task before IndexWriter.close
 *          returns: Lucene deleted every transient file first
 *   eager  the copier runs each task as soon as it is queued: it reaches
 *          every closed file before Lucene deletes it
 *
 * Args: lazy|eager WORKDIR
 */
public class CowProbe {
  static final List<String> log = Collections.synchronizedList(new ArrayList<String>());

  public static void main(String[] a) throws Exception {
    String mode = a[0];
    NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
    NodeBuilder defn = root.child("oak:index").child("lucene");
    defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
    defn.setProperty("type", "lucene");
    defn.setProperty("compatVersion", 2L);
    NodeBuilder prop = defn.child("indexRules").child("nt:base").child("properties").child("title");
    prop.setProperty("name", "jcr:title");
    prop.setProperty("analyzed", true);
    LuceneIndexDefinition def = new LuceneIndexDefinition(root.getNodeState(), defn.getNodeState(), "/oak:index/lucene");

    final CountDownLatch gate = new CountDownLatch(1);
    final ExecutorService pool = Executors.newSingleThreadExecutor();
    Executor executor;
    if (mode.equals("lazy")) {
      executor = new Executor() {
        public void execute(final Runnable r) {
          pool.execute(new Runnable() {
            public void run() {
              try { gate.await(); } catch (InterruptedException e) { throw new RuntimeException(e); }
              r.run();
            }
          });
        }
      };
    } else {
      executor = new Executor() {
        public void execute(Runnable r) { r.run(); }
      };
    }
    Directory remote = new FilterDirectory(new RAMDirectory()) {
      @Override
      public IndexOutput createOutput(String name, IOContext context) throws IOException {
        log.add("upload " + name);
        return super.createOutput(name, context);
      }
      @Override
      public void deleteFile(String name) throws IOException {
        log.add("delete " + name);
        super.deleteFile(name);
      }
      @Override
      public void close() throws IOException {
        String[] listing = listAll();
        Arrays.sort(listing);
        log.add("remote " + Arrays.toString(listing));
        super.close();
      }
    };
    IndexCopier copier = new IndexCopier(executor, new File(a[1]));
    Directory cow = copier.wrapForWrite(def, remote, false, ":data", IndexCopier.COWDirectoryTracker.NOOP);
    IndexWriter w = new IndexWriter(cow, IndexWriterUtils.getIndexWriterConfig(def, false));
    String[][] nodes = {{"/content/a", "zebra crossing"}, {"/content/b", "okapi plains"}, {"/content/c", "zebra okapi"}};
    for (String[] n : nodes) {
      Document d = new Document();
      d.add(FieldFactory.newPathField(n[0]));
      d.add(new TextField("full:jcr:title", n[1], Field.Store.NO));
      w.updateDocument(new Term(":path", n[0]), d);
    }
    w.close();
    log.add("writer closed");
    gate.countDown();
    cow.close();
    pool.shutdown();
    for (String line : log) System.out.println(line);
  }
}
