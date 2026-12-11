/*
 * The sentence BreakIterator and the PostingsHighlighter of the pinned
 * image, as known-answer vectors for froe's
 * `index::lucene::search::text::postings_highlight`.
 *
 * froe models `BreakIterator.getSentenceInstance(Locale.ROOT)` black-box
 * (clean-room: no JDK source) and ports Lucene 4.7.2's PostingsHighlighter
 * as `LucenePropertyIndex.getExcerpt` calls it (QI §6.2.2):
 * `new PostingsHighlighter().highlightFields(names, query, searcher,
 * new int[]{docID}, maxPassages)`.
 *
 * Hand-run generator: its output is committed as
 * `crates/froe/tests/fixtures/jdk-sentence-vectors.tsv`, which the tests of
 * `postings_highlight` replay. Run it inside the pinned image, against
 * that image's jar and JVM, with only the `oak-lucene` jar on the class
 * path (it carries every Lucene class used):
 *
 *   timeout 600 podman run --rm --pull=never --network none --platform linux/amd64 \
 *     --entrypoint /bin/sh -v crates/froe-cli/tests/interop/judge:/judge:ro \
 *     docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
 *     -c 'CP=/opt/sling/artifacts/org/apache/jackrabbit/oak-lucene/1.90.0/oak-lucene-1.90.0.jar; \
 *         mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /judge/SentenceVectors.java \
 *         && java -cp "/tmp/classes:$CP" SentenceVectors' \
 *     > crates/froe/tests/fixtures/jdk-sentence-vectors.tsv
 *
 * Tab-separated lines; text columns escape every UTF-16 unit outside
 * printable ASCII, and the backslash, as Java escapes (backslash, u, four
 * upper-case hex digits):
 *
 *   s ID SIGNATURE        a class signature: the boundaries `next()`
 *                         answers for each context of CONTEXTS around the
 *                         code point (`X` in a context stands for it too)
 *   r FIRST ID            from code point FIRST (hex) on, signature ID
 *   t ID ANSWERS          a backward signature: `preceding(o)` on a fresh
 *                         iterator for every o of every BACK_CONTEXTS text
 *                         around the code point
 *   u FIRST ID            from code point FIRST (hex) on, backward
 *                         signature ID
 *   f TEXT B,B,...        every boundary `next()` answers from the start
 *   p TEXT O:P:N,...      on a fresh iterator, `preceding(O)` is P, and
 *                         the `next()` after it N, for every O in 1..length
 *   o TEXT S,... P:N,...  one iterator shared by every `o` line, driven as
 *                         `highlightDoc` drives it over ascending match
 *                         starts S: for a start at or past the passage end,
 *                         `preceding(S + 1)` then `next()`
 *   q TEXT OP=R,...       one iterator after setText(TEXT), driven by a
 *                         random script: `pK` is `preceding(K)`, `n` is
 *                         `next()`, R what it answered (the iterator
 *                         remembers what `preceding` last answered)
 *   hd CASE DOC FIELD HOW VALUE
 *                         a document field: HOW `o` stored and indexed with
 *                         offsets, `p` stored and indexed with positions,
 *                         `s` stored only; values are whitespace-analyzed
 *   hq CASE KIND ...      the query: `T field text`, `P field word...`,
 *                         `X field prefix`, `F field text`, `A`, or
 *                         `B` then `occur field text` triples (`+ - ?`)
 *   hf CASE DOC N FIELD...  highlightFields(FIELDs, query, {DOC}, N each)
 *   h CASE KEY ARRAY ...  the map it answers, in iteration order:
 *                         each key and `Arrays.toString` of its value; or
 *                         `!` and the exception
 *
 * The last line names the JVM that ran it.
 */
import java.text.BreakIterator;
import java.util.*;
import java.util.concurrent.*;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.search.*;
import org.apache.lucene.search.postingshighlight.PostingsHighlighter;
import org.apache.lucene.store.RAMDirectory;
import org.apache.lucene.util.Version;

public final class SentenceVectors {
  static final String[][] CONTEXTS = {
    {"", ""}, {"", "X"}, {"A", "b"}, {"A", "B"}, {"A", " B"}, {"A", " b"},
    {"A.", "B"}, {"A.", "b"}, {"A.", " B"}, {"A.", " b"}, {"A?", "b"}, {"A?", " b"},
    {"A. ", "b"}, {"A. ", ""}, {"A. ", "B"}, {"A? ", "b"}, {"A.", ""}, {"A?", ""},
    {"", ". B"}, {"", "? b"}, {"", " B"}, {"A.)", "b"}, {"A. ", " b"}, {"A. ", "Xb"},
    {"1.", "2"}, {"A..", "b"}, {"A", "X B"}, {"A", ") B"}, {"A", "\" B"}, {"A ", " b"},
    {"", " b"}, {" ", "b"}, {"A.", " b"}, {"A. ", "1"}, {"A.", "1"},
    {"A", "X b"}, {"A.", "X b"}, {"A. ", "X B"}, {"A.", ". B"}, {"A.", "? B"},
    {"A", "? b"}, {"A", ". b"}, {"A", ".b"}, {"A.\u0301", "b"}, {"A. \u0301", "b"},
    {"A.\u00ad", " b"}, {"A. ", ". b"}, {"A. ", "( b"}, {"a.", "a"}, {"a. ", "a"},
    {"#.", "#"}, {"#.\"", "#"}, {"A. \"", "#b"}, {"A.", "X#"}, {"A", ".X"},
  };

  /** Texts around a code point X that `preceding` answers differently for an Open (Ps, Pi) code point than for an Other one. */
  static final String[] BACK_CONTEXTS = {"#?##_.X2", "A. X", "X. b", "#.X#"};

  static String backSignature(BreakIterator bi, String x) {
    StringBuilder o = new StringBuilder();
    for (String c : BACK_CONTEXTS) {
      String t = c.replace("X", x);
      for (int k = 1; k <= t.length(); k++) { bi.setText(t); o.append(bi.preceding(k)).append(','); }
      o.append('|');
    }
    return o.toString();
  }

  static void backSignatures() throws Exception {
    final int max = 0x110000;
    final String[] sigs = new String[max];
    final ConcurrentHashMap<String, String> canonical = new ConcurrentHashMap<>();
    ExecutorService ex = Executors.newFixedThreadPool(Runtime.getRuntime().availableProcessors());
    List<Future<?>> fs = new ArrayList<>();
    for (int lo = 0; lo < max; lo += 0x4000) {
      final int from = lo, to = Math.min(max, lo + 0x4000);
      fs.add(ex.submit(() -> {
        BreakIterator bi = BreakIterator.getSentenceInstance(Locale.ROOT);
        for (int c = from; c < to; c++) sigs[c] = canonical.computeIfAbsent(backSignature(bi, cp(c)), k -> k);
      }));
    }
    for (Future<?> f : fs) f.get();
    ex.shutdown();
    Map<String, Integer> ids = new LinkedHashMap<>();
    StringBuilder runs = new StringBuilder();
    int prev = -1;
    for (int c = 0; c < max; c++) {
      Integer id = ids.get(sigs[c]);
      if (id == null) { id = ids.size(); ids.put(sigs[c], id); }
      if (id != prev) { runs.append(String.format("u\t%X\t%d%n", c, id)); prev = id; }
    }
    for (Map.Entry<String, Integer> e : ids.entrySet()) System.out.println("t\t" + e.getValue() + "\t" + e.getKey());
    System.out.print(runs);
  }

  /** Code points standing for every class the model tells apart. */
  static final int[] ALPHABET = {
    0x23, 0x20, 0x3f, 0x22, 0x29, 0x62, 0x2e, 0x41, 0x301, 0x964, 0x2029, 0xffff, 0x10000,
    0x10107, 0x1d41a, 0x10376, 0xd800, 0xdc00, 0x32, 0xff0e, 0xa0, 0x9, 0xa, 0xd, 0xc, 0xb,
    0x85, 0x0, 0x378, 0x903, 0xe000, 0x2d, 0x28, 0x5f, 0x2b, 0x24, 0x5e, 0xa6, 0xab, 0x3000,
    0x2028, 0x21, 0x3002, 0xff01, 0xff1f, 0x27, 0xbb, 0x16ee, 0xb2, 0x2c, 0x1c5, 0x2b0, 0xaa,
    0x488, 0xad, 0xfeff, 0x965, 0x18cd6, 0x10400, 0x10780, 0x1000c, 0x11000, 0xf0000,
    0x10ead, 0x10100, 0x1d6c1, 0x11fdd, 0x1f3fb, 0x10137, 0x10428, 0x101fd, 0x104a0,
    0x10140, 0x110bd, 0x13430,
  };

  /** The classes around sentence ends, for dense texts (`(` stands for Ps and Pi, which only `preceding` tells from Other). */
  static final int[] ENDS = {
    0x23, 0x20, 0x3f, 0x22, 0x29, 0x62, 0x2e, 0x41, 0x301, 0x964, 0x2029, 0xffff, 0x32,
    0x1000c, 0x28,
  };

  static String cp(int c) {
    return (c >= 0xd800 && c <= 0xdfff) ? String.valueOf((char) c) : new String(Character.toChars(c));
  }

  static String esc(String s) {
    StringBuilder b = new StringBuilder();
    for (char c : s.toCharArray()) {
      if (c < 0x20 || c > 0x7e || c == '\\') b.append(String.format("\\u%04X", (int) c));
      else b.append(c);
    }
    return b.toString();
  }

  static String signature(BreakIterator bi, String x) {
    StringBuilder o = new StringBuilder();
    for (String[] c : CONTEXTS) {
      bi.setText(c[0].replace("X", x) + x + c[1].replace("X", x));
      for (int n = bi.next(); n != BreakIterator.DONE; n = bi.next()) o.append(n).append(',');
      o.append('|');
    }
    return o.toString();
  }

  static void signatures() throws Exception {
    final int max = 0x110000;
    final String[] sigs = new String[max];
    final ConcurrentHashMap<String, String> canonical = new ConcurrentHashMap<>();
    ExecutorService ex = Executors.newFixedThreadPool(Runtime.getRuntime().availableProcessors());
    List<Future<?>> fs = new ArrayList<>();
    for (int lo = 0; lo < max; lo += 0x4000) {
      final int from = lo, to = Math.min(max, lo + 0x4000);
      fs.add(ex.submit(() -> {
        BreakIterator bi = BreakIterator.getSentenceInstance(Locale.ROOT);
        for (int c = from; c < to; c++) sigs[c] = signature(bi, cp(c));
      }));
    }
    for (Future<?> f : fs) f.get();
    ex.shutdown();
    Map<String, Integer> ids = new LinkedHashMap<>();
    StringBuilder runs = new StringBuilder();
    int prev = -1;
    for (int c = 0; c < max; c++) {
      Integer id = ids.get(sigs[c]);
      if (id == null) { id = ids.size(); ids.put(sigs[c], id); }
      if (id != prev) { runs.append(String.format("r\t%X\t%d%n", c, id)); prev = id; }
    }
    for (Map.Entry<String, Integer> e : ids.entrySet()) System.out.println("s\t" + e.getValue() + "\t" + e.getKey());
    System.out.print(runs);
  }

  static String random(Random r, int[] alphabet, int maxLength) {
    StringBuilder b = new StringBuilder();
    int n = 1 + r.nextInt(maxLength);
    for (int i = 0; i < n; i++) b.append(cp(alphabet[r.nextInt(alphabet.length)]));
    return b.toString();
  }

  static final String[] TEXTS = {
    "Hello world. this is lower",
    "The quick brown fox jumps over the lazy dog. The dog sleeps! Does it? Yes.",
    "Mr. Smith went to Washington. He said \"Hi.\" Then he left.",
    "It costs 3.14 dollars. Really (I think.) Maybe not...  Next one.",
    "\"Quoted.\" 'Single.' (Paren.) [Bracket.] End",
    "a.b.c. d. E. f",
    "Line one\nLine two\r\nLine three\u2029Para two\u2028line",
    "\u0939\u093f\u0928\u094d\u0926\u0940\u0964 \u0905\u0917\u0932\u093e\u0965 x",
    "\u65e5\u672c\u8a9e\u3002\u6587\u7ae0\uff01\u6b21\uff1f\u7d42\u308f\u308a",
    "Emoji \ud83d\ude00. Next \ud835\udc00 sentence. \ud801\udc00 upper.",
    "Ends with space. ",
    "...",
    ".",
    " ",
    "A",
    "Wait\u2026 what? \u201cQuote.\u201d Next.",
  };

  static void boundaries(BreakIterator bi, String text) {
    bi.setText(text);
    StringBuilder b = new StringBuilder();
    for (int n = bi.next(); n != BreakIterator.DONE; n = bi.next()) b.append(n).append(',');
    System.out.println("f\t" + esc(text) + "\t" + b);
  }

  static void preceding(String text) {
    StringBuilder b = new StringBuilder();
    for (int o = 1; o <= text.length(); o++) {
      BreakIterator bi = BreakIterator.getSentenceInstance(Locale.ROOT);
      bi.setText(text);
      int p = bi.preceding(o);
      int n = bi.next();
      b.append(o).append(':').append(p).append(':').append(n).append(',');
    }
    System.out.println("p\t" + esc(text) + "\t" + b);
  }

  static final BreakIterator SHARED = BreakIterator.getSentenceInstance(Locale.ROOT);

  static void driven(Random r, String text) {
    List<Integer> starts = new ArrayList<>();
    for (int i = 0; i < text.length(); i++) if (r.nextInt(4) == 0) starts.add(i);
    SHARED.setText(text);
    StringBuilder s = new StringBuilder(), b = new StringBuilder();
    int end = -1;
    for (int start : starts) {
      s.append(start).append(',');
      if (start >= end) {
        int p = SHARED.preceding(start + 1);
        int n = SHARED.next();
        end = Math.min(n, text.length());
        b.append(p).append(':').append(n).append(',');
      }
    }
    if (starts.isEmpty()) return; // nothing to replay
    System.out.println("o\t" + esc(text) + "\t" + s + "\t" + b);
  }

  static void script(Random r, String text) {
    BreakIterator bi = BreakIterator.getSentenceInstance(Locale.ROOT);
    bi.setText(text);
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < 8; i++) {
      if (r.nextInt(3) == 0) {
        b.append("n=").append(bi.next()).append(',');
      } else {
        int k = 1 + r.nextInt(text.length());
        b.append('p').append(k).append('=').append(bi.preceding(k)).append(',');
      }
    }
    System.out.println("q\t" + esc(text) + "\t" + b);
  }

  // ---------------------------------------------------------------------
  // The highlighter.

  static final FieldType OFFSETS = new FieldType(TextField.TYPE_STORED);
  static final FieldType POSITIONS = new FieldType(TextField.TYPE_STORED);
  static {
    OFFSETS.setIndexOptions(FieldInfo.IndexOptions.DOCS_AND_FREQS_AND_POSITIONS_AND_OFFSETS);
    OFFSETS.freeze();
    POSITIONS.setIndexOptions(FieldInfo.IndexOptions.DOCS_AND_FREQS_AND_POSITIONS);
    POSITIONS.freeze();
  }

  static final class Case {
    final String name;
    final List<String[]> fields = new ArrayList<>(); // doc, field, how, value
    String[] query;
    int doc = 0, passages = 1;
    String[] names;
    Case(String name) { this.name = name; }
    Case field(int doc, String field, String how, String value) { fields.add(new String[]{"" + doc, field, how, value}); return this; }
    Case query(String... q) { query = q; return this; }
    Case ask(int doc, int passages, String... names) { this.doc = doc; this.passages = passages; this.names = names; return this; }
  }

  static Query query(String[] q) {
    switch (q[0]) {
      case "T": return new TermQuery(new Term(q[1], q[2]));
      case "P": { PhraseQuery p = new PhraseQuery(); for (int i = 2; i < q.length; i++) p.add(new Term(q[1], q[i])); return p; }
      case "X": return new PrefixQuery(new Term(q[1], q[2]));
      case "F": return new FuzzyQuery(new Term(q[1], q[2]));
      case "A": return new MatchAllDocsQuery();
      case "B": {
        BooleanQuery b = new BooleanQuery();
        for (int i = 1; i + 2 < q.length; i += 3) {
          BooleanClause.Occur o = q[i].equals("+") ? BooleanClause.Occur.MUST : q[i].equals("-") ? BooleanClause.Occur.MUST_NOT : BooleanClause.Occur.SHOULD;
          b.add(new TermQuery(new Term(q[i + 1], q[i + 2])), o);
        }
        return b;
      }
      default: throw new IllegalArgumentException(q[0]);
    }
  }

  static String repeat(String s, int n) { StringBuilder b = new StringBuilder(); for (int i = 0; i < n; i++) b.append(s); return b.toString(); }

  static void highlight(Case c) throws Exception {
    for (String[] f : c.fields) System.out.println("hd\t" + c.name + "\t" + f[0] + "\t" + esc(f[1]) + "\t" + f[2] + "\t" + esc(f[3]));
    StringBuilder q = new StringBuilder("hq\t" + c.name);
    for (String part : c.query) q.append('\t').append(esc(part));
    System.out.println(q);
    StringBuilder ask = new StringBuilder("hf\t" + c.name + "\t" + c.doc + "\t" + c.passages);
    for (String n : c.names) ask.append('\t').append(esc(n));
    System.out.println(ask);

    RAMDirectory dir = new RAMDirectory();
    IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, new WhitespaceAnalyzer(Version.LUCENE_47));
    IndexWriter w = new IndexWriter(dir, config);
    int docs = 0;
    for (String[] f : c.fields) docs = Math.max(docs, Integer.parseInt(f[0]) + 1);
    for (int d = 0; d < docs; d++) {
      Document doc = new Document();
      for (String[] f : c.fields) {
        if (Integer.parseInt(f[0]) != d) continue;
        switch (f[2]) {
          case "o": doc.add(new Field(f[1], f[3], OFFSETS)); break;
          case "p": doc.add(new Field(f[1], f[3], POSITIONS)); break;
          case "s": doc.add(new StoredField(f[1], f[3])); break;
          default: throw new IllegalArgumentException(f[2]);
        }
      }
      w.addDocument(doc);
    }
    w.close();
    DirectoryReader reader = DirectoryReader.open(dir);
    IndexSearcher searcher = new IndexSearcher(reader);
    int[] max = new int[c.names.length];
    Arrays.fill(max, c.passages);
    StringBuilder out = new StringBuilder("h\t" + c.name);
    try {
      Map<String, String[]> result = new PostingsHighlighter().highlightFields(c.names, query(c.query), searcher, new int[]{c.doc}, max);
      for (Map.Entry<String, String[]> e : result.entrySet()) out.append('\t').append(esc(e.getKey())).append('\t').append(esc(Arrays.toString(e.getValue())));
    } catch (Exception e) {
      out.append("\t!\t").append(esc(e.toString()));
    }
    System.out.println(out);
    reader.close();
  }

  static List<Case> cases() {
    String title = "full:jcr:title", desc = "full:jcr:description", text = "full:text";
    List<Case> cs = new ArrayList<>();
    cs.add(new Case("e3").field(0, title, "o", "The quick brown fox jumps over the lazy dog").query("T", title, "fox").ask(0, 1, title));
    cs.add(new Case("second_sentence").field(0, text, "o", "First sentence here. The fox is second. Third one.").query("T", text, "fox").ask(0, 1, text));
    String many = "A fox here. Nothing at all in this one. The fox and the fox again. " + repeat("Filler words go on. ", 4) + "Last fox.";
    cs.add(new Case("best_passage").field(0, text, "o", many).query("T", text, "fox").ask(0, 1, text));
    cs.add(new Case("two_passages").field(0, text, "o", many).query("T", text, "fox").ask(0, 2, text));
    cs.add(new Case("three_passages").field(0, text, "o", many).query("B", "?", text, "fox", "?", text, "nothing", "?", text, "Last").ask(0, 3, text));
    cs.add(new Case("no_match").field(0, text, "o", "One sentence. Two sentences. Three.").query("T", text, "zebra").ask(0, 1, text));
    cs.add(new Case("other_field_term").field(0, title, "o", "A fox title. More.").query("T", ":fulltext", "fox").ask(0, 1, title));
    cs.add(new Case("multi_valued").field(0, title, "o", "alpha fox").field(0, title, "o", "beta fox. gamma").query("T", title, "fox").ask(0, 1, title));
    cs.add(new Case("duplicate_names").field(0, title, "o", "alpha fox").field(0, title, "o", "beta fox").query("T", title, "fox").ask(0, 1, title, title));
    cs.add(new Case("three_names").field(0, title, "o", "alpha fox").field(0, title, "o", "beta fox").field(0, title, "o", "fox three").query("T", title, "fox").ask(0, 1, title, title, title));
    cs.add(new Case("two_fields").field(0, title, "o", "Title fox here.").field(0, desc, "o", "Description with fox here. And more.").query("B", "?", title, "fox", "?", desc, "fox").ask(0, 1, desc, title));
    cs.add(new Case("missing_field").field(0, title, "o", "Title fox here.").query("T", title, "fox").ask(0, 1, title, desc));
    cs.add(new Case("no_offsets").field(0, title, "p", "Title fox here.").query("T", title, "fox").ask(0, 1, title));
    cs.add(new Case("stored_only").field(0, title, "s", "Title fox here.").query("T", title, "fox").ask(0, 1, title));
    cs.add(new Case("second_doc").field(0, title, "o", "zero fox").field(1, title, "o", "One. The fox of doc one. Two.").field(2, title, "o", "two fox").query("T", title, "fox").ask(1, 1, title));
    cs.add(new Case("must_not").field(0, text, "o", "Keep fox. Drop dog. Both fox and dog.").query("B", "+", text, "fox", "-", text, "dog").ask(0, 1, text));
    cs.add(new Case("phrase").field(0, text, "o", "quick fox here. brown fox here. quick brown fox").query("P", text, "brown", "fox").ask(0, 1, text));
    cs.add(new Case("prefix").field(0, text, "o", "quick fox. brown fox.").query("X", text, "fo").ask(0, 1, text));
    cs.add(new Case("fuzzy").field(0, text, "o", "quick fox. brown fox.").query("F", text, "fix").ask(0, 1, text));
    cs.add(new Case("match_all").field(0, text, "o", "quick fox. brown fox.").query("A").ask(0, 1, text));
    String longText = repeat("word ", 1999) + "endfox fox";
    cs.add(new Case("past_limit").field(0, text, "o", longText).query("T", text, "fox").ask(0, 1, text));
    cs.add(new Case("spanning_limit").field(0, text, "o", repeat("word ", 1998) + "wordy foxes").query("T", text, "foxes").ask(0, 1, text));
    cs.add(new Case("limit_and_earlier").field(0, text, "o", "A fox here. " + repeat("word ", 1997) + "a fox fox").query("T", text, "fox").ask(0, 1, text));
    cs.add(new Case("unicode").field(0, text, "o", "Caf\u00e9 \ud83d\ude00 na\u00efve. \ud83d\ude00fox \u00e9t\u00e9. Fin.").query("T", text, "\ud83d\ude00fox").ask(0, 1, text));
    cs.add(new Case("abbreviation").field(0, text, "o", "Mr. Fox met Dr. Who. Then fox. left").query("T", text, "fox.").ask(0, 2, text));
    cs.add(new Case("ties").field(0, text, "o", "fox one. fox two. fox six.").query("T", text, "fox").ask(0, 2, text));
    cs.add(new Case("unicode_sentences").field(0, text, "o", "\u65e5\u672c\u3002fox \u6587\u7ae0\uff01 \ud801\udc00 fox \u3002 end fox").query("T", text, "fox").ask(0, 2, text));
    cs.add(new Case("odd_sentences").field(0, text, "o", "#.# fox #.\"# x fox. A.\u0964 fox").query("T", text, "fox").ask(0, 3, text));
    return cs;
  }

  public static void main(String[] a) throws Exception {
    signatures();
    backSignatures();
    BreakIterator bi = BreakIterator.getSentenceInstance(Locale.ROOT);
    for (String t : TEXTS) boundaries(bi, t);
    Random r = new Random(1352);
    for (int i = 0; i < 1500; i++) boundaries(bi, random(r, ALPHABET, 30));
    for (int i = 0; i < 1500; i++) boundaries(bi, random(r, ENDS, 30));
    for (String t : TEXTS) preceding(t);
    for (int i = 0; i < 600; i++) preceding(random(r, ALPHABET, 20));
    for (int i = 0; i < 1500; i++) preceding(random(r, ENDS, 16));
    for (String t : TEXTS) driven(r, t);
    for (int i = 0; i < 800; i++) driven(r, random(r, i % 2 == 0 ? ALPHABET : ENDS, 30));
    for (int i = 0; i < 1500; i++) script(r, random(r, i % 2 == 0 ? ALPHABET : ENDS, 24));
    for (Case c : cases()) highlight(c);
    System.out.println("#\tjava.vm: " + System.getProperty("java.vm.name") + " " + System.getProperty("java.runtime.version") + " " + System.getProperty("os.arch"));
  }
}
