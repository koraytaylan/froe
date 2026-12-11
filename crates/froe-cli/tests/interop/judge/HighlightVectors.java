/*
 * The fallback excerpt highlighter of Oak's Lucene index, as known-answer
 * vectors for froe's `index::lucene::search::text::fallback_highlight`.
 *
 * froe ports Lucene 4.7.2's `Highlighter`, `QueryScorer`,
 * `WeightedSpanTermExtractor`, `MemoryIndex` and span classes (QI §6.2.2).
 * The oracle is that code itself, from the pinned image's `oak-lucene`
 * 1.90.0 bundle, configured as `LucenePropertyIndex.getExcerpt` configures
 * it: `new Highlighter(new SimpleHTMLFormatter("<strong>", "</strong>"),
 * new SimpleHTMLEncoder(), null)`, `new QueryScorer(query)` with
 * `setExpandMultiTermQuery(true)`, and
 * `getBestTextFragments(tokenStream, text, true, 1)`. Analyzed texts go
 * through `OakAnalyzer(LUCENE_47)` under `LimitTokenCountAnalyzer(10000)`,
 * the definition analyzer of a default index; the rest use fixed tokens.
 *
 * Hand-run generator: the expectations are copied into the tests of
 * `fallback_highlight/mod.rs` (highlight rows) and
 * `fallback_highlight/span_extractor.rs` (`spans` rows). Run it inside the
 * pinned image, against that image's jar and JVM, with only the
 * `oak-lucene` jar on the class path (it carries every class used):
 *
 *   timeout 300 podman run --rm --pull=never --network none --platform linux/amd64 \
 *     --entrypoint /bin/sh -v crates/froe-cli/tests/interop/judge:/judge:ro \
 *     docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
 *     -c 'CP=/opt/sling/artifacts/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar; \
 *         mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /judge/HighlightVectors.java \
 *         && java -cp "/tmp/classes:$CP" HighlightVectors'
 *
 * Prints `<case> => <score> "<fragment>"` (Rust string escapes, `none`
 * when no fragment scores, or the exception), then
 * `spans <text> <terms> <slop> <inOrder> => (start, end) ...` for
 * `SpanNearQuery` spans over a whitespace-analyzed `MemoryIndex`, then
 * the JVM that ran it.
 */
import java.util.*;
import org.apache.jackrabbit.oak.plugins.index.lucene.OakAnalyzer;
import org.apache.lucene.analysis.*;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer;
import org.apache.lucene.analysis.tokenattributes.*;
import org.apache.lucene.index.*;
import org.apache.lucene.index.memory.MemoryIndex;
import org.apache.lucene.search.*;
import org.apache.lucene.search.highlight.*;
import org.apache.lucene.search.spans.*;
import org.apache.lucene.util.Version;

public final class HighlightVectors {
  static final Highlighter HL = new Highlighter(new SimpleHTMLFormatter("<strong>", "</strong>"), new SimpleHTMLEncoder(), null);
  static final Analyzer AN = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 10000);

  static final class Fixed extends TokenStream {
    final String[] terms; final int[] inc, start, end; int i = 0;
    final CharTermAttribute t = addAttribute(CharTermAttribute.class);
    final PositionIncrementAttribute p = addAttribute(PositionIncrementAttribute.class);
    final OffsetAttribute o = addAttribute(OffsetAttribute.class);
    Fixed(String[] terms, int[] inc, int[] start, int[] end) { this.terms = terms; this.inc = inc; this.start = start; this.end = end; }
    public boolean incrementToken() {
      if (i >= terms.length) return false;
      clearAttributes(); t.setEmpty().append(terms[i]); p.setPositionIncrement(inc[i]); o.setOffset(start[i], end[i]); i++; return true;
    }
    public void reset() throws java.io.IOException { super.reset(); i = 0; }
  }

  static String lit(String s) {
    StringBuilder b = new StringBuilder("\"");
    for (char c : s.toCharArray()) {
      if (c == '"' || c == '\\') b.append('\\').append(c);
      else if (c < 0x20 || c > 0x7e) b.append(String.format("\\u{%x}", (int) c));
      else b.append(c);
    }
    return b.append('"').toString();
  }

  static void run(String name, Query q, String field, String text) throws Exception {
    run(name, q, AN.tokenStream(field, text), text);
  }

  static void run(String name, Query q, TokenStream ts, String text) throws Exception {
    QueryScorer scorer = new QueryScorer(q);
    scorer.setExpandMultiTermQuery(true);
    HL.setFragmentScorer(scorer);
    try {
      TextFragment[] f = HL.getBestTextFragments(ts, text, true, 1);
      if (f.length == 0) System.out.println(name + " => none");
      else System.out.println(name + " => " + f[0].getScore() + " " + lit(f[0].toString()));
    } catch (Exception e) {
      System.out.println(name + " => " + e);
    }
  }

  static Term t(String f, String s) { return new Term(f, s); }
  static TermQuery tq(String f, String s, float boost) { TermQuery q = new TermQuery(t(f, s)); q.setBoost(boost); return q; }

  static String repeat(String s, int n) { StringBuilder b = new StringBuilder(); for (int i = 0; i < n; i++) b.append(s); return b.toString(); }

  static void spans(String text, String[] words, int slop, boolean inOrder) throws Exception {
    MemoryIndex mi = new MemoryIndex(true);
    mi.addField("f", text, new WhitespaceAnalyzer(Version.LUCENE_47));
    AtomicReaderContext ctx = (AtomicReaderContext) mi.createSearcher().getTopReaderContext();
    SpanQuery[] cl = new SpanQuery[words.length];
    for (int i = 0; i < words.length; i++) cl[i] = new SpanTermQuery(new Term("f", words[i]));
    SpanNearQuery q = new SpanNearQuery(cl, slop, inOrder);
    Map<Term, TermContext> tc = new HashMap<>();
    TreeSet<Term> ts = new TreeSet<>(); q.extractTerms(ts);
    for (Term t : ts) tc.put(t, TermContext.build(ctx, t));
    Spans s = q.getSpans(ctx, null, tc);
    StringBuilder b = new StringBuilder();
    while (s.next()) b.append("(").append(s.start()).append(", ").append(s.end()).append(") ");
    System.out.println("spans " + text + " " + Arrays.toString(words) + " " + slop + " " + inOrder + " => " + b);
  }
  public static void main(String[] a) throws Exception {
    String ft = ":fulltext";
    String e1 = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. The quick brown fox jumps over the lazy dog. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Another fox appears here, and a fox again near the end of this rather long text.";
    run("e1", tq(ft, "fox", 1f), ft, e1);
    String e2 = "Foxes and/or the <quick> fox's \"den\" & 'more' fox/hound";
    run("e2", tq("full:jcr:title", "fox", 1f), "full:jcr:title", e2);
    String c = "brown bears and the quick brown fox; quick thinking, brown paper, and quick brown again much later in the long text that goes on and on past one hundred characters";
    PhraseQuery ph = new PhraseQuery(); ph.add(t(ft, "quick")); ph.add(t(ft, "brown"));
    run("phrase", ph, ft, c);
    PhraseQuery ph2 = new PhraseQuery(); ph2.add(t(ft, "brown")); ph2.add(t(ft, "quick")); ph2.setSlop(2);
    run("phrase_slop", ph2, ft, c);
    PhraseQuery ph3 = new PhraseQuery(); ph3.add(t(ft, "quick"), 0); ph3.add(t(ft, "fox"), 2); ph3.setBoost(3f);
    run("phrase_gap", ph3, ft, "fox and quick, then quick brown fox, quick fox");
    MultiPhraseQuery mp = new MultiPhraseQuery(); mp.add(new Term[]{t(ft, "quick"), t(ft, "slow")}); mp.add(new Term[]{t(ft, "brown")});
    run("multi_phrase", mp, ft, "slow brown cow, quick red fox, quick brown fox, brown slow");
    MultiPhraseQuery mp2 = new MultiPhraseQuery(); mp2.add(new Term[]{t(ft, "quick")}, 0); mp2.add(new Term[]{t(ft, "fox"), t(ft, "dog")}, 2);
    run("multi_phrase_gap", mp2, ft, "quick brown dog, quick fox, quick red fox");
    BooleanQuery bq = new BooleanQuery();
    bq.add(tq(ft, "fox", 2f), BooleanClause.Occur.MUST);
    bq.add(tq(ft, "dog", 0.5f), BooleanClause.Occur.SHOULD);
    bq.add(tq(ft, "lazy", 1f), BooleanClause.Occur.MUST_NOT);
    bq.add(new ConstantScoreQuery(tq("other", "cat", 1f)), BooleanClause.Occur.SHOULD);
    String f = "The lazy dog sleeps while the cat watches. " + repeat("Nothing happens here at all. ", 5) + "Then the quick fox arrives, and the dog and the cat run.";
    run("boolean", bq, ft, f);
    run("prefix", new PrefixQuery(t(ft, "qu")), ft, c);
    BooleanQuery pb = new BooleanQuery();
    PrefixQuery pq = new PrefixQuery(t(ft, "br")); pq.setBoost(2f);
    pb.add(pq, BooleanClause.Occur.SHOULD); pb.add(tq(ft, "brown", 0.25f), BooleanClause.Occur.SHOULD);
    run("prefix_then_term", pb, ft, c);
    run("unicode", tq(ft, "fox", 1f), ft, "café 😀 naïve <fox> & 'fox'/x");
    run("no_match", tq(ft, "zebra", 1f), ft, e1);
    // Overlapping fixed tokens: every word twice.
    int words = 8000;
    StringBuilder tb = new StringBuilder();
    List<String> terms = new ArrayList<>(); List<Integer> inc = new ArrayList<>(), st = new ArrayList<>(), en = new ArrayList<>();
    for (int i = 0; i < words; i++) {
      String w = (i == 7000) ? "target" : (i % 7 == 0 ? "seven" : "word");
      int s = tb.length(); tb.append(w).append(' ');
      terms.add(w); inc.add(1); st.add(s); en.add(s + w.length());
      terms.add(w.substring(0, 2)); inc.add(0); st.add(s); en.add(s + w.length());
    }
    String ot = tb.toString();
    String[] ta = terms.toArray(new String[0]);
    int[] ia = inc.stream().mapToInt(x->x).toArray(), sa = st.stream().mapToInt(x->x).toArray(), ea = en.stream().mapToInt(x->x).toArray();
    System.out.println("overlap text length " + ot.length());
    run("overlap_uncached", tq(ft, "target", 1f), new Fixed(ta, ia, sa, ea), ot);
    BooleanQuery ma = new BooleanQuery(); ma.add(tq(ft, "target", 1f), BooleanClause.Occur.SHOULD); ma.add(new MatchAllDocsQuery(), BooleanClause.Occur.SHOULD);
    run("overlap_cached", ma, new Fixed(ta, ia, sa, ea), ot);
    BooleanQuery ms = new BooleanQuery(); ms.add(tq(ft, "seven", 1f), BooleanClause.Occur.SHOULD); ms.add(new MatchAllDocsQuery(), BooleanClause.Occur.SHOULD);
    run("overlap_cached_seven", ms, new Fixed(ta, ia, sa, ea), ot);
    // A group of overlapping tokens whose first token does not score.
    run("group", tq(ft, "fi", 1f), new Fixed(new String[]{"wifi", "wi", "fi", "net"}, new int[]{1, 0, 1, 1}, new int[]{0, 0, 3, 6}, new int[]{5, 2, 5, 9}), "wi-fi net");
    run("bad_offsets", tq(ft, "fi", 1f), new Fixed(new String[]{"fi"}, new int[]{1}, new int[]{0}, new int[]{9}), "fi");
    // Long text: the tail beyond 51200 is dropped.
    String lt = "fox " + repeat("filler ", 7400) + "fox end";
    System.out.println("long text length " + lt.length());
    run("long", tq(ft, "fox", 1f), ft, lt);
    spans("a b a b c a x b", new String[]{"a", "b"}, 0, true);
    spans("a b a b c a x b", new String[]{"a", "b"}, 1, true);
    spans("a b a b c a x b", new String[]{"a", "z"}, 3, true);
    spans("a a a", new String[]{"a", "a"}, 0, true);
    spans("b a x a b", new String[]{"a", "b"}, 0, false);
    spans("b a x a b", new String[]{"a", "b"}, 1, false);
    spans("a b c a b c b a", new String[]{"a", "b", "c"}, 2, false);
    spans("c b a x a b", new String[]{"a", "b", "c"}, 1, true);
    System.out.println("java.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.runtime.version") + " " + System.getProperty("os.arch"));
  }
}
