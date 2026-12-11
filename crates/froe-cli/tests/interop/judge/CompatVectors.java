/*
 * compatVersion 1's `LuceneIndex` excerpts and failures, as known-answer
 * vectors for froe's `query::indexes::lucene::cursor::compat`.
 *
 * `LuceneIndex.getExcerpt` (oak-lucene 1.90.0) highlights each stored
 * `:fulltext…`/`full:…` field with its own `Highlighter(new
 * SimpleHTMLFormatter("<strong>", "</strong>"), new SimpleHTMLEncoder(),
 * null)`, a `QueryScorer(query)` with `setExpandMultiTermQuery(true)`, and
 * `getBestTextFragments(tokenStream, text, true, 2)`, joining the
 * fragments with `...`. This prints that join for the definition analyzer
 * of a default index (`OakAnalyzer(LUCENE_47)` under
 * `LimitTokenCountAnalyzer(10000)`), and the exceptions the compat cursor
 * lets escape where `LucenePropertyIndex` would catch them: a `null`
 * re-check query searched, and `new Term(field, null)`.
 *
 * Hand-run generator: the expectations are copied into
 * `crates/froe/src/query/indexes/lucene/cursor/compat/feature_tests.rs`. Run it
 * inside the pinned image with only the `oak-lucene` jar on the class path:
 *
 *   timeout 300 podman run --rm --pull=never --network none --platform linux/amd64 \
 *     --entrypoint /bin/sh -v crates/froe-cli/tests/interop/judge:/judge:ro \
 *     docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
 *     -c 'CP=/opt/sling/artifacts/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar; \
 *         mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /judge/CompatVectors.java \
 *         && java -cp "/tmp/classes:$CP" CompatVectors'
 *
 * Prints `<case> => [<score> "<fragment>", ...] "<excerpt>"` (Rust string
 * escapes), `exception <case> => <toString>`, then the JVM that ran it.
 */
import org.apache.jackrabbit.oak.plugins.index.lucene.OakAnalyzer;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer;
import org.apache.lucene.index.MultiReader;
import org.apache.lucene.index.Term;
import org.apache.lucene.search.*;
import org.apache.lucene.search.highlight.*;
import org.apache.lucene.util.Version;

public final class CompatVectors {
  static final Highlighter HL = new Highlighter(new SimpleHTMLFormatter("<strong>", "</strong>"), new SimpleHTMLEncoder(), null);
  static final Analyzer AN = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 10000);

  static String lit(String s) {
    StringBuilder b = new StringBuilder("\"");
    for (char c : s.toCharArray()) {
      if (c == '"' || c == '\\') b.append('\\').append(c);
      else if (c < 0x20 || c > 0x7e) b.append(String.format("\\u{%x}", (int) c));
      else b.append(c);
    }
    return b.append('"').toString();
  }

  static void run(String name, Query q, String field, String text) {
    QueryScorer scorer = new QueryScorer(q);
    scorer.setExpandMultiTermQuery(true);
    HL.setFragmentScorer(scorer);
    try {
      TextFragment[] f = HL.getBestTextFragments(AN.tokenStream(field, text), text, true, 2);
      StringBuilder list = new StringBuilder("[");
      StringBuilder excerpt = new StringBuilder();
      for (TextFragment fragment : f) {
        if (list.length() > 1) list.append(", ");
        list.append(fragment.getScore()).append(' ').append(lit(fragment.toString()));
        if (excerpt.length() > 0) excerpt.append("...");
        excerpt.append(fragment.toString());
      }
      System.out.println(name + " => " + list.append(']') + " " + lit(excerpt.toString()));
    } catch (Exception e) {
      System.out.println(name + " => " + e);
    }
  }

  static TermQuery tq(String f, String s) { return new TermQuery(new Term(f, s)); }

  static String repeat(String s, int n) { StringBuilder b = new StringBuilder(); for (int i = 0; i < n; i++) b.append(s); return b.toString(); }

  public static void main(String[] a) throws Exception {
    String ft = ":fulltext";
    String e1 = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. The quick brown fox jumps over the lazy dog. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Another fox appears here, and a fox again near the end of this rather long text.";
    run("e1_fox", tq(ft, "fox"), ft, e1);
    run("e1_none", tq(ft, "zebra"), ft, e1);
    String quick = "brown bears and the quick brown fox; quick thinking, brown paper, and quick brown again much later in the long text that goes on and on past one hundred characters";
    run("quick", tq(ft, "quick"), ft, quick);
    run("short", tq(ft, "hello"), ft, "hello world");
    // A later fragment scoring higher comes first.
    BooleanQuery bq = new BooleanQuery();
    bq.add(tq(ft, "fox"), BooleanClause.Occur.SHOULD);
    bq.add(tq(ft, "dog"), BooleanClause.Occur.SHOULD);
    String later = "fox " + repeat("filler words here ", 8) + "and then a fox and a dog together " + repeat("more filler text ", 8) + "the end";
    run("later_better", bq, ft, later);
    // Every fragment scores: the best two are contiguous and merge.
    String every = repeat("fox and some words to fill the fragment out ", 8);
    run("contiguous", tq(ft, "fox"), ft, every);
    // Fragments apart are joined with `...`, the better first.
    String apart = "fox " + repeat("filler words here ", 20) + "a fox and a dog " + repeat("more filler text ", 20) + "fox end";
    run("apart", bq, ft, apart);
    run("three", tq(ft, "fox"), ft, apart);
    run("title", tq("full:jcr:title", "fox"), "full:jcr:title", "Foxes and/or the <quick> fox's \"den\"");
    try {
      new IndexSearcher(new MultiReader()).search((Query) null, 100);
      System.out.println("exception search_null => none");
    } catch (Exception e) {
      System.out.println("exception search_null => " + e);
    }
    try {
      new Term(":spellcheck", (String) null);
      System.out.println("exception term_null => none");
    } catch (Exception e) {
      System.out.println("exception term_null => " + e);
    }
    System.out.println("java.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.runtime.version") + " " + System.getProperty("os.arch"));
  }
}
