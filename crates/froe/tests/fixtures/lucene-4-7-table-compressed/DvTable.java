import java.io.File;
import java.nio.file.*;
import java.util.*;
import org.apache.lucene.analysis.core.KeywordAnalyzer;
import org.apache.lucene.codecs.Codec;
import org.apache.lucene.codecs.lucene46.Lucene46Codec;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.store.*;
import org.apache.lucene.util.*;

/** HashSet<Long> iteration orders and a TABLE_COMPRESSED doc-values field, from the image's JDK and Lucene 4.7.2. */
public class DvTable {
    /** Document d's value of field "n", or null when the document lacks it. */
    static Long value(int d) {
        if (d % 7 == 3) return null;
        int r = (d * 37) % 230;
        if (r < 20) return ((long) (r + 1) << 32) | (r + 1);
        if (r < 45) return 64L * (r - 19);
        if (r < 60) return -((long) r * 1_000_003L);
        return (long) r * r * 7919L - 123456789L;
    }

    static void order(String name, long[] values) {
        HashSet<Long> set = new HashSet<>();
        for (long v : values) set.add(v);
        StringBuilder b = new StringBuilder("order " + name);
        for (Long v : set) b.append(' ').append(v);
        System.out.println(b);
    }

    public static void main(String[] a) throws Exception {
        // Unit orders.
        long[] colliding = new long[12];
        for (int k = 0; k < 12; k++) colliding[k] = ((long) (12 - k) << 32) | (12 - k);
        order("hash-zero-12", colliding);
        long[] mixed = new long[40];
        for (int k = 0; k < 40; k++) mixed[k] = (k % 2 == 0) ? 64L * (40 - k) : ((long) k << 32) | k;
        order("mixed-40", mixed);
        long[] grow = new long[120];
        for (int k = 0; k < 120; k++) grow[k] = (k % 3 == 0) ? 64L * (k + 1) : (k % 3 == 1) ? ((long) k << 32) | k : -k * 31L;
        order("grow-120", grow);
        order("extremes", new long[] {Long.MIN_VALUE, Long.MAX_VALUE, -1L, 0L, 1L, 1L << 32, -(1L << 32), 0xFFFFFFFFL, 4607182418800017408L, -4616189618054758400L, 65536L, 65537L, 16L, 17L, 32L});
        int documents = Integer.parseInt(a[1]);
        long[] field = new long[documents];
        for (int d = 0; d < documents; d++) { Long v = value(d); field[d] = v == null ? 0 : v; }
        order("field-n", field);

        // The segment.
        File dir = new File(a[0]);
        Directory dd = FSDirectory.open(dir);
        IndexWriterConfig c = new IndexWriterConfig(Version.LUCENE_47, new KeywordAnalyzer());
        c.setCodec(new Lucene46Codec());
        c.setUseCompoundFile(false);
        c.setRAMBufferSizeMB(256);
        c.setMaxBufferedDocs(IndexWriterConfig.DISABLE_AUTO_FLUSH);
        IndexWriter w = new IndexWriter(dd, c);
        for (int d = 0; d < documents; d++) {
            Document doc = new Document();
            Long v = value(d);
            if (v != null) doc.add(new NumericDocValuesField("n", v));
            w.addDocument(doc);
        }
        w.close();
        for (String f : dd.listAll()) System.out.println("file " + f + " " + dd.fileLength(f));
        DirectoryReader r = DirectoryReader.open(dd);
        NumericDocValues n = r.leaves().get(0).reader().getNumericDocValues("n");
        Bits has = r.leaves().get(0).reader().getDocsWithField("n");
        for (int d = 0; d < documents; d++) {
            Long v = value(d);
            long expect = v == null ? 0 : v;
            if (n.get(d) != expect || has.get(d) != (v != null)) throw new AssertionError("doc " + d);
        }
        System.out.println("read back ok");
    }
}
