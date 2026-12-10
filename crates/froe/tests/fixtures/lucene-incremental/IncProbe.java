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
 *   gen SEED FROM COUNT [BODY [WIDTH [BINARY [add]]]]
 *                         the lines of the seeded generator (see generate)
 *   dels PREFIX COUNT WIDTH
 *                         COUNT deletes of PREFIX + i, padded with 'z' to WIDTH
 *   big PATH COUNT WIDTH  an update of PATH whose body holds COUNT words
 *                         w<i>, each padded with 'z' to WIDTH chars
 *   scheduler serial|cmssync|cms
 *                         the merge scheduler of the writers opened from
 *                         here on: SerialMergeScheduler, or
 *                         ConcurrentMergeScheduler(1, 1) whose caller waits
 *                         for its merge thread to go idle after each
 *                         merge() (the merge thread running ahead of the
 *                         writer's thread), or the plain one (the default)
 *   trace                 from here on, after every upd/add/del, append
 *                         "<call> <activeBytes> <deleteBytes> <flushCount>"
 *                         to OUT/TRACE-<n>.txt for the n-th session
 * Field specs: s:name=value (StringField, not stored), t:name=a_b_c (TextField,
 * underscores become spaces), n:name=123 (NumericDocValuesField),
 * d:name=value (SortedDocValuesField), st:name=value (StoredField),
 * o:name=a_b (TextField indexing offsets), f:name=a_b (TextField indexing
 * frequencies only), ss:name=a,b (one SortedSetDocValuesField per value),
 * p:name=a|x_b|y (TextField with DelimitedPayloadTokenFilter payloads),
 * b:name=value (BinaryDocValuesField).
 */
public class IncProbe {
    public static void main(String[] a) throws Exception {
        File dir = new File(a[1]);
        File out = new File(a[2]);
        Directory d = FSDirectory.open(dir, NoLockFactory.getNoLockFactory());
        IndexWriter w = null;
        int closes = 0;
        String mergePolicy = a.length > 3 ? a[3] : "tiered";
        List<String> lines = new ArrayList<>();
        for (String line : Files.readAllLines(Paths.get(a[0]))) {
            String[] g = line.trim().split(" +");
            if (g[0].equals("gen")) {
                lines.addAll(generate(Long.parseLong(g[1]), Integer.parseInt(g[2]), Integer.parseInt(g[3]),
                        g.length > 4 ? Integer.parseInt(g[4]) : 60, g.length > 5 ? Integer.parseInt(g[5]) : 0,
                        g.length > 6 ? Integer.parseInt(g[6]) : 0, g.length > 7 && g[7].equals("add")));
            } else if (g[0].equals("dels")) {
                for (int i = 0; i < Integer.parseInt(g[2]); i++) {
                    lines.add("del " + padded(g[1] + i, Integer.parseInt(g[3])));
                }
            } else if (g[0].equals("big")) {
                StringBuilder big = new StringBuilder("upd ").append(g[1]).append(" t:body=");
                for (int i = 0; i < Integer.parseInt(g[2]); i++) {
                    if (i > 0) big.append('_');
                    big.append(padded("w" + i, Integer.parseInt(g[3])));
                }
                lines.add(big.toString());
            } else {
                lines.add(line);
            }
        }
        boolean trace = false;
        String scheduler = "cms";
        int calls = 0;
        PrintWriter traceOut = null;
        for (String line : lines) {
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
                    if (scheduler.equals("serial")) {
                        c.setMergeScheduler(new SerialMergeScheduler());
                    } else {
                        ConcurrentMergeScheduler cms = scheduler.equals("cmssync")
                                ? new ConcurrentMergeScheduler() {
                                    @Override
                                    public void merge(IndexWriter writer) throws IOException {
                                        super.merge(writer);
                                        sync();
                                    }
                                }
                                : new ConcurrentMergeScheduler();
                        cms.setMaxMergesAndThreads(1, 1);
                        c.setMergeScheduler(cms);
                    }
                    c.setRAMBufferSizeMB(IndexWriterConfig.DEFAULT_RAM_BUFFER_SIZE_MB);
                    c.setMaxBufferedDeleteTerms(IndexWriterConfig.DISABLE_AUTO_FLUSH);
                    if (mergePolicy.equals("no")) c.setMergePolicy(NoMergePolicy.COMPOUND_FILES);
                    else if (mergePolicy.equals("mitigated")) c.setMergePolicy(new org.apache.jackrabbit.oak.plugins.index.lucene.writer.CommitMitigatingTieredMergePolicy());
                    else c.setMergePolicy(new TieredMergePolicy());
                    w = new IndexWriter(d, c);
                    break;
                }
                case "scheduler":
                    scheduler = p[1];
                    break;
                case "trace":
                    trace = true;
                    break;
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
                            case "b": doc.add(new BinaryDocValuesField(name, new BytesRef(value))); break;
                            case "o": doc.add(new Field(name, value.replace('_', ' '), typed(FieldInfo.IndexOptions.DOCS_AND_FREQS_AND_POSITIONS_AND_OFFSETS))); break;
                            case "f": doc.add(new Field(name, value.replace('_', ' '), typed(FieldInfo.IndexOptions.DOCS_AND_FREQS))); break;
                            case "ss":
                                for (String v : value.split(",")) doc.add(new SortedSetDocValuesField(name, new BytesRef(v)));
                                break;
                            case "p":
                                doc.add(new TextField(name, new org.apache.lucene.analysis.payloads.DelimitedPayloadTokenFilter(
                                        new org.apache.lucene.analysis.core.WhitespaceTokenizer(Version.LUCENE_47, new StringReader(value.replace('_', ' '))),
                                        '|', new org.apache.lucene.analysis.payloads.IdentityEncoder())));
                                break;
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
                    calls++;
                    if (trace) traceOut = trace(w, out, closes, calls, traceOut);
                    break;
                }
                case "del":
                    w.deleteDocuments(new Term(":path", p[1]));
                    w.deleteDocuments(new PrefixQuery(new Term(":path", p[1] + "/")));
                    calls++;
                    if (trace) traceOut = trace(w, out, closes, calls, traceOut);
                    break;
                case "close": {
                    if (traceOut != null) { traceOut.close(); traceOut = null; }
                    calls = 0;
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

    static FieldType typed(FieldInfo.IndexOptions options) {
        FieldType type = new FieldType(TextField.TYPE_NOT_STORED);
        type.setIndexOptions(options);
        type.freeze();
        return type;
    }

    static Object field(Object target, String name) throws Exception {
        Class<?> c = target.getClass();
        while (c != null) {
            try {
                java.lang.reflect.Field f = c.getDeclaredField(name);
                f.setAccessible(true);
                return f.get(target);
            } catch (NoSuchFieldException e) {
                c = c.getSuperclass();
            }
        }
        throw new NoSuchFieldException(name);
    }

    static Object call(Object target, String name) throws Exception {
        java.lang.reflect.Method m = target.getClass().getDeclaredMethod(name);
        m.setAccessible(true);
        return m.invoke(target);
    }

    /** The flush control's active and delete bytes and the flush count after a call. */
    static PrintWriter trace(IndexWriter w, File out, int closes, int calls, PrintWriter traceOut) throws Exception {
        if (traceOut == null) {
            out.mkdirs();
            traceOut = new PrintWriter(new FileWriter(new File(out, "TRACE-" + (closes + 1) + ".txt")));
        }
        Object control = field(field(w, "docWriter"), "flushControl");
        traceOut.println(calls + " " + call(control, "activeBytes") + " " + call(control, "getDeleteBytesUsed")
                + " " + ((java.util.concurrent.atomic.AtomicInteger) field(w, "flushCount")).get());
        return traceOut;
    }

    static String padded(String text, int width) {
        StringBuilder padded = new StringBuilder(text);
        while (padded.length() < width) padded.append('z');
        return padded.toString();
    }

    static long state;

    static int next() {
        state = state * 6364136223846793005L + 1442695040888963407L;
        return (int) (state >>> 33);
    }

    static String word(int k) {
        return "v" + Integer.toString(k, 36);
    }

    static String words(int count, int range, String separator) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < count; i++) {
            if (i > 0) b.append(separator);
            b.append(word(next() % range));
        }
        return b.toString();
    }

    /**
     * COUNT documents /d/FROM.. from a 64-bit LCG seeded with SEED: an update
     * per document (one in twenty re-updating an earlier path of the run),
     * one in fifty followed by a subtree delete of an earlier path. The body
     * holds BODY words of a 30000-word vocabulary or, with a WIDTH, BODY
     * words of the document's own, each padded with 'z' to WIDTH chars.
     * With a BINARY, each document carries a binary doc value of up to
     * BINARY - 1 bytes; with add, each is an addDocument of its own path and
     * no delete follows (a reindex's calls).
     */
    static List<String> generate(long seed, int from, int count, int body, int width, int binary, boolean add) {
        state = seed;
        List<String> lines = new ArrayList<>();
        for (int j = from; j < from + count; j++) {
            int r = next();
            String path = (!add && j > from && r % 20 == 0) ? "/d/" + (from + next() % (j - from)) : "/d/" + j;
            StringBuilder line = new StringBuilder(add ? "add " : "upd ").append(path);
            if (width > 0) {
                line.append(" t:body=");
                for (int i = 0; i < body; i++) {
                    if (i > 0) line.append('_');
                    StringBuilder unique = new StringBuilder("u").append(Integer.toString(j, 36)).append('x').append(i);
                    while (unique.length() < width) unique.append('z');
                    line.append(unique);
                }
            } else {
                line.append(" t:body=").append(words(body, 30000, "_"));
            }
            line.append(" o:full=").append(words(20, 2000, "_"));
            line.append(" s:type=type").append(next() % 13);
            line.append(" f:tags=").append(words(4, 500, "_"));
            line.append(" n:num=").append((long) next() - (1L << 30));
            line.append(" d:sort=k").append(next() % 5000);
            if (next() % 3 == 0) {
                int values = 1 + next() % 4;
                line.append(" ss:multi=");
                for (int v = 0; v < values; v++) {
                    if (v > 0) line.append(',');
                    line.append('m').append(next() % 50);
                }
            }
            if (next() % 7 == 0) {
                line.append(" p:pay=");
                for (int v = 0; v < 3; v++) {
                    if (v > 0) line.append('_');
                    line.append(word(next() % 300)).append("|x").append(next() % 9);
                }
            }
            if (binary > 0) {
                int length = next() % binary;
                line.append(" b:bin=");
                for (int v = 0; v < length; v++) line.append((char) ('a' + (j + v) % 26));
            }
            lines.add(line.toString());
            if (!add && next() % 50 == 0) {
                lines.add("del /d/" + (from + next() % (j - from + 1)));
            }
        }
        return lines;
    }
}
