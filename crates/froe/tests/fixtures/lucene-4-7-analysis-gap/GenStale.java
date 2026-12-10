import java.io.File;
import org.apache.jackrabbit.oak.plugins.index.lucene.OakCodec;
import org.apache.lucene.analysis.core.KeywordAnalyzer;
import org.apache.lucene.index.DirectoryReader;
import org.apache.lucene.index.IndexWriter;
import org.apache.lucene.index.IndexWriterConfig;
import org.apache.lucene.index.SerialMergeScheduler;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.IndexSearcher;
import org.apache.lucene.search.TermQuery;
import org.apache.lucene.search.TopDocs;
import org.apache.lucene.store.Directory;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.util.Version;

/** Whether a failed updateDocument leaves the earlier commit's document live. */
public class GenStale {
    static IndexWriter open(Directory directory) throws Exception {
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, new KeywordAnalyzer());
        config.setCodec(new OakCodec());
        config.setUseCompoundFile(true);
        config.setMergeScheduler(new SerialMergeScheduler());
        return new IndexWriter(directory, config);
    }

    public static void main(String[] arguments) throws Exception {
        File file = new File(arguments[0], "stale");
        file.mkdirs();
        Directory directory = FSDirectory.open(file);
        IndexWriter first = open(directory);
        first.addDocument(GenAnalysisGap.doc("/0",
                GenAnalysisGap.positions("m", GenAnalysisGap.list(GenAnalysisGap.t("old", 1, 0, 3)), null)));
        first.close();
        IndexWriter second = open(directory);
        try {
            second.updateDocument(new Term(":path", "/0"), GenAnalysisGap.doc("/0",
                    GenAnalysisGap.positions("m", GenAnalysisGap.list(GenAnalysisGap.t("new", 1, 0, 3)),
                            GenAnalysisGap.iae(1))));
            System.out.println("update\tadded");
        } catch (RuntimeException e) {
            System.out.println("update\t" + e);
        }
        second.close();
        DirectoryReader reader = DirectoryReader.open(directory);
        IndexSearcher searcher = new IndexSearcher(reader);
        System.out.println("maxDoc\t" + reader.maxDoc() + "\tnumDocs\t" + reader.numDocs());
        for (String term : new String[] {"old", "new"}) {
            TopDocs hits = searcher.search(new TermQuery(new Term("m", term)), 10);
            System.out.println("m:" + term + "\t" + hits.totalHits);
        }
        TopDocs paths = searcher.search(new TermQuery(new Term(":path", "/0")), 10);
        System.out.println(":path=/0\t" + paths.totalHits);
        reader.close();
        directory.close();
    }
}
