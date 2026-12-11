import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.jackrabbit.oak.plugins.index.lucene.util.TokenizerChain;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.Tokenizer;
import org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer;
import org.apache.lucene.analysis.ngram.NGramFilterFactory;
import org.apache.lucene.analysis.standard.StandardTokenizerFactory;
import org.apache.lucene.analysis.synonym.SynonymFilterFactory;
import org.apache.lucene.analysis.tokenattributes.CharTermAttribute;
import org.apache.lucene.analysis.tokenattributes.PositionIncrementAttribute;
import org.apache.lucene.analysis.util.ResourceLoader;
import org.apache.lucene.analysis.util.TokenFilterFactory;
import org.apache.lucene.index.Term;
import org.apache.lucene.queryparser.classic.ParseException;
import org.apache.lucene.queryparser.classic.QueryParser;
import org.apache.lucene.queryparser.classic.QueryParserBase;
import org.apache.lucene.queryparser.flexible.core.QueryNodeException;
import org.apache.lucene.queryparser.flexible.standard.StandardQueryParser;
import org.apache.lucene.queryparser.flexible.standard.config.StandardQueryConfigHandler;
import org.apache.lucene.search.*;
import org.apache.lucene.util.Version;

/**
 * Oracle for what Lucene 4.7.2's query-side analysis callers make of an
 * analyzer that throws, at each stage of its stream, and of one whose first
 * token has position increment 0. Every analyzer is wrapped in
 * LimitTokenCountAnalyzer(10000), as Oak 1.90.0's
 * LuceneIndexDefinition.createAnalyzer wraps the definition's.
 *
 * Input lines: analyzer TAB caller TAB text.
 *
 * Analyzers:
 *   fail:STAGE:KIND:N  a test tokenizer (no real factory reaches these
 *                      exceptions, see the froe tests) emitting t0..t(N-1),
 *                      each at position increment 1, and throwing at STAGE
 *                      (open = Analyzer.initReader, which can only throw
 *                      the unchecked one, reset, increment = the
 *                      incrementToken after the N tokens, end, close, none)
 *                      an IOException("boom") (KIND io) or an
 *                      IllegalStateException("boom") (KIND runtime);
 *   incs:I,J,...       a test tokenizer emitting t0, t1, ... at those
 *                      position increments;
 *   syn-ngram[=RULES]  a real chain, through Oak's TokenizerChain and the
 *                      image's factories: Standard tokenizer, Synonym
 *                      (synonyms RULES, default "a, bb"), NGram
 *                      (minGramSize = maxGramSize = 2). It is the nearest a
 *                      real chain comes to a first token at increment 0:
 *                      "a" yields "a" then "bb" at increment 0, but the
 *                      CodepointCountFilter under NGramTokenFilter drops "a"
 *                      and carries its increment to "bb".
 *
 * Callers, each as Oak 1.90.0's LucenePropertyIndex calls it:
 *   classic   new QueryParser(LUCENE_47, "", analyzer).parse(text), a
 *             ParseException rethrown as new RuntimeException(e) (a native
 *             lucene query);
 *   standard  tokenToQuery: StandardQueryParser with allowLeadingWildcard
 *             and AND, parse(text, ":fulltext"), a QueryNodeException
 *             rethrown as new RuntimeException(e);
 *   phrase    the spellcheck re-check: new QueryParser(LUCENE_47,
 *             ":fulltext", analyzer).createPhraseQuery(":fulltext",
 *             QueryParserBase.escape(text));
 *   suggest   the suggest re-check (suggestAnalyzed): new
 *             QueryParser(LUCENE_47, ":suggest", analyzer).parse("\"" +
 *             QueryParserBase.escape(text) + "\"");
 *   tokens    the stream of ":fulltext" itself, printed "~" and then
 *             " term/increment" per token.
 *
 * Output lines: analyzer TAB caller TAB escaped text TAB result, where the
 * result is "= <Query.toString()>" TAB a structural dump, "= null" for a
 * null query, or "! " and the exception chain, each link's toString()
 * joined by " | ". A BooleanClause whose query is null dumps as "null".
 * Escaping doubles a backslash and writes controls, DEL and surrogates as
 * \\uXXXX.
 */
public class Oracle {
  public static void main(String[] args) throws Exception {
    List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
    PrintStream out = new PrintStream(new FileOutputStream(args[1]), true, "UTF-8");
    for (String line : lines) {
      if (line.isEmpty() || line.startsWith("//")) continue;
      String[] parts = line.split("\t", 3);
      String spec = parts[0];
      String caller = parts[1];
      String text = parts[2];
      Analyzer analyzer = new LimitTokenCountAnalyzer(analyzer(spec), 10000);
      String result;
      if (caller.equals("tokens")) {
        out.println(spec + "\t" + caller + "\t" + esc(text) + "\t" + tokens(analyzer, text));
        continue;
      }
      try {
        Query query = parse(caller, analyzer, text);
        result = query == null ? "= null" : "= " + esc(query.toString()) + "\t" + dump(query);
      } catch (Throwable t) {
        StringBuilder sb = new StringBuilder("! ");
        for (Throwable link = t; link != null; link = link.getCause()) {
          if (link != t) sb.append(" | ");
          sb.append(link.toString());
        }
        result = esc(sb.toString());
      }
      out.println(spec + "\t" + caller + "\t" + esc(text) + "\t" + result);
    }
    out.println("# end");
  }

  /** The stream of field ":fulltext" as "term/increment" items joined by spaces. */
  static String tokens(Analyzer analyzer, String text) throws IOException {
    StringBuilder sb = new StringBuilder("~");
    try (org.apache.lucene.analysis.TokenStream stream = analyzer.tokenStream(":fulltext", text)) {
      CharTermAttribute term = stream.addAttribute(CharTermAttribute.class);
      PositionIncrementAttribute position = stream.addAttribute(PositionIncrementAttribute.class);
      stream.reset();
      while (stream.incrementToken()) {
        sb.append(' ').append(esc(term.toString())).append('/').append(position.getPositionIncrement());
      }
      stream.end();
    }
    return sb.toString();
  }

  static Query parse(String caller, Analyzer analyzer, String text) throws Exception {
    switch (caller) {
      case "classic":
        try {
          return new QueryParser(Version.LUCENE_47, "", analyzer).parse(text);
        } catch (ParseException e) {
          throw new RuntimeException(e);
        }
      case "standard":
        try {
          StandardQueryParser parser = new StandardQueryParser(analyzer);
          parser.setAllowLeadingWildcard(true);
          parser.setDefaultOperator(StandardQueryConfigHandler.Operator.AND);
          return parser.parse(text, ":fulltext");
        } catch (QueryNodeException e) {
          throw new RuntimeException(e);
        }
      case "phrase":
        return new QueryParser(Version.LUCENE_47, ":fulltext", analyzer)
            .createPhraseQuery(":fulltext", QueryParserBase.escape(text));
      case "suggest":
        return new QueryParser(Version.LUCENE_47, ":suggest", analyzer)
            .parse("\"" + QueryParserBase.escape(text) + "\"");
      default:
        throw new IllegalArgumentException(caller);
    }
  }

  static Analyzer analyzer(String spec) throws IOException {
    if (spec.startsWith("syn-ngram")) {
      String rules = spec.contains("=") ? spec.substring(spec.indexOf("=") + 1) : "a, bb";
      Map<String, String> tokenizer = new HashMap<>();
      tokenizer.put("luceneMatchVersion", "LUCENE_47");
      Map<String, String> synonym = new HashMap<>();
      synonym.put("luceneMatchVersion", "LUCENE_47");
      synonym.put("synonyms", "syn.txt");
      Map<String, String> ngram = new HashMap<>();
      ngram.put("luceneMatchVersion", "LUCENE_47");
      ngram.put("minGramSize", "2");
      ngram.put("maxGramSize", "2");
      SynonymFilterFactory synonyms = new SynonymFilterFactory(synonym);
      synonyms.inform(new ResourceLoader() {
        public InputStream openResource(String resource) {
          return new ByteArrayInputStream((rules + "\n").getBytes(StandardCharsets.UTF_8));
        }

        public <T> Class<? extends T> findClass(String cname, Class<T> expectedType) {
          try {
            return Class.forName(cname).asSubclass(expectedType);
          } catch (ClassNotFoundException e) {
            throw new RuntimeException(e);
          }
        }

        public <T> T newInstance(String cname, Class<T> expectedType) {
          try {
            return findClass(cname, expectedType).getDeclaredConstructor().newInstance();
          } catch (Exception e) {
            throw new RuntimeException(e);
          }
        }
      });
      return new TokenizerChain(new StandardTokenizerFactory(tokenizer),
          new TokenFilterFactory[] {synonyms, new NGramFilterFactory(ngram)});
    }
    String[] fields = spec.split(":");
    if (fields[0].equals("incs")) {
      String[] values = fields[1].split(",");
      int[] increments = new int[values.length];
      for (int i = 0; i < values.length; i++) increments[i] = Integer.parseInt(values[i]);
      return new TestAnalyzer("none", false, increments);
    }
    int count = Integer.parseInt(fields[3]);
    int[] increments = new int[count];
    Arrays.fill(increments, 1);
    return new TestAnalyzer(fields[1], fields[2].equals("io"), increments);
  }

  static final class TestAnalyzer extends Analyzer {
    final String stage;
    final boolean io;
    final int[] increments;

    TestAnalyzer(String stage, boolean io, int[] increments) {
      this.stage = stage;
      this.io = io;
      this.increments = increments;
    }

    @Override
    protected Reader initReader(String fieldName, Reader reader) {
      // initReader declares no checked exception: an open failure is unchecked.
      if (stage.equals("open")) throw new IllegalStateException("boom");
      return reader;
    }

    @Override
    protected TokenStreamComponents createComponents(String fieldName, Reader reader) {
      return new TokenStreamComponents(new TestTokenizer(reader, stage, io, increments));
    }
  }

  static final class TestTokenizer extends Tokenizer {
    final String stage;
    final boolean io;
    final int[] increments;
    final CharTermAttribute term = addAttribute(CharTermAttribute.class);
    final PositionIncrementAttribute position = addAttribute(PositionIncrementAttribute.class);
    int next;

    TestTokenizer(Reader reader, String stage, boolean io, int[] increments) {
      super(reader);
      this.stage = stage;
      this.io = io;
      this.increments = increments;
    }

    void fail() throws IOException {
      if (io) throw new IOException("boom");
      throw new IllegalStateException("boom");
    }

    @Override
    public boolean incrementToken() throws IOException {
      clearAttributes();
      if (next == increments.length) {
        if (stage.equals("increment")) fail();
        return false;
      }
      term.setEmpty().append("t" + next);
      position.setPositionIncrement(increments[next]);
      next++;
      return true;
    }

    @Override
    public void reset() throws IOException {
      super.reset();
      next = 0;
      if (stage.equals("reset")) fail();
    }

    @Override
    public void end() throws IOException {
      super.end();
      if (stage.equals("end")) fail();
    }

    @Override
    public void close() throws IOException {
      super.close();
      if (stage.equals("close")) fail();
    }
  }

  static String esc(String s) {
    StringBuilder sb = new StringBuilder();
    for (int i = 0; i < s.length(); i++) {
      char c = s.charAt(i);
      if (c < 0x20 || c == 0x7f || Character.isSurrogate(c) || c == '\\') {
        if (c == '\\') sb.append("\\\\");
        else sb.append(String.format("\\u%04x", (int) c));
      } else {
        sb.append(c);
      }
    }
    return sb.toString();
  }

  static String boost(Query q) {
    return q.getBoost() == 1.0f ? "" : "^" + q.getBoost();
  }

  static String term(Term t) {
    return esc(t.field()) + "|" + esc(t.text());
  }

  static String dump(Query q) {
    if (q == null) {
      return "null";
    } else if (q instanceof TermQuery) {
      return "term(" + term(((TermQuery) q).getTerm()) + ")" + boost(q);
    } else if (q instanceof BooleanQuery) {
      BooleanQuery b = (BooleanQuery) q;
      StringBuilder sb = new StringBuilder("bool[" + (b.isCoordDisabled() ? "nocoord" : "coord")
          + "," + b.getMinimumNumberShouldMatch() + "](");
      String sep = "";
      for (BooleanClause c : b.getClauses()) {
        sb.append(sep).append(c.getOccur().name()).append(' ').append(dump(c.getQuery()));
        sep = ", ";
      }
      return sb.append(")").append(boost(q)).toString();
    } else if (q instanceof PhraseQuery) {
      PhraseQuery p = (PhraseQuery) q;
      StringBuilder sb = new StringBuilder("phrase[" + p.getSlop() + "](");
      Term[] terms = p.getTerms();
      int[] positions = p.getPositions();
      for (int i = 0; i < terms.length; i++) {
        sb.append(i == 0 ? "" : ", ").append(term(terms[i])).append('@').append(positions[i]);
      }
      return sb.append(")").append(boost(q)).toString();
    } else if (q instanceof MultiPhraseQuery) {
      MultiPhraseQuery p = (MultiPhraseQuery) q;
      StringBuilder sb = new StringBuilder("multi[" + p.getSlop() + "](");
      List<Term[]> arrays = p.getTermArrays();
      int[] positions = p.getPositions();
      for (int i = 0; i < arrays.size(); i++) {
        sb.append(i == 0 ? "" : ", ").append(positions[i]).append(":{");
        Term[] terms = arrays.get(i);
        for (int j = 0; j < terms.length; j++) {
          sb.append(j == 0 ? "" : ", ").append(term(terms[j]));
        }
        sb.append('}');
      }
      return sb.append(")").append(boost(q)).toString();
    }
    return "?" + q.getClass().getName();
  }
}
