import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.jackrabbit.oak.plugins.index.lucene.OakAnalyzer;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer;
import org.apache.lucene.index.Term;
import org.apache.lucene.queryparser.flexible.core.QueryNodeException;
import org.apache.lucene.queryparser.flexible.standard.StandardQueryParser;
import org.apache.lucene.queryparser.flexible.standard.config.StandardQueryConfigHandler;
import org.apache.lucene.search.*;
import org.apache.lucene.util.Version;

/**
 * Oracle for froe's port of the flexible standard query parser: parses each
 * input line exactly as Oak's LucenePropertyIndex.tokenToQuery(text, field,
 * analyzer) does (Oak 1.90.0) and prints a structural dump of the query, or
 * the exception Oak would throw.
 *
 * Input lines: chain TAB field TAB text, where chain is default (OakAnalyzer
 * under LimitTokenCountAnalyzer(10000)), original (indexOriginalTerm), limit3
 * (cap of 3 tokens) or original3 (indexOriginalTerm, cap of 3 tokens). A text starting with "#hex:" is UTF-16 code
 * units in hex, separated by spaces.
 */
public class Oracle {
  public static void main(String[] args) throws Exception {
    List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
    PrintStream out = new PrintStream(new FileOutputStream(args[1]), true, "UTF-8");
    for (String line : lines) {
      if (line.isEmpty() || line.startsWith("//")) continue;
      String[] parts = line.split("\t", 3);
      String chain = parts[0];
      String field = parts[1];
      String text = parts[2];
      if (text.startsWith("#hex:")) {
        StringBuilder sb = new StringBuilder();
        for (String unit : text.substring(5).trim().split(" ")) {
          sb.append((char) Integer.parseInt(unit, 16));
        }
        text = sb.toString();
      }
      Analyzer analyzer;
      if (chain.equals("original")) {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47, true), 10000);
      } else if (chain.equals("original3")) {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47, true), 3);
      } else if (chain.equals("limit3")) {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 3);
      } else {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 10000);
      }
      String result;
      try {
        StandardQueryParser parser = new StandardQueryParser(analyzer);
        parser.setAllowLeadingWildcard(true);
        parser.setDefaultOperator(StandardQueryConfigHandler.Operator.AND);
        Query query;
        try {
          query = parser.parse(text, field);
        } catch (QueryNodeException e) {
          throw new RuntimeException(e);
        }
        result = "= " + esc(query.toString()) + "\t" + dump(query);
      } catch (Throwable t) {
        result = "! " + esc(t.getClass().getName() + ": " + t.getMessage());
      }
      out.println(chain + "\t" + field + "\t" + esc(text) + "\t" + result);
    }
    out.println("# end");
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
    if (q instanceof TermQuery) {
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
    } else if (q instanceof PrefixQuery) {
      return "prefix(" + term(((PrefixQuery) q).getPrefix()) + ")" + boost(q);
    } else if (q instanceof WildcardQuery) {
      return "wildcard(" + term(((WildcardQuery) q).getTerm()) + ")" + boost(q);
    } else if (q instanceof FuzzyQuery) {
      FuzzyQuery f = (FuzzyQuery) q;
      return "fuzzy(" + term(f.getTerm()) + "," + f.getMaxEdits() + "," + f.getPrefixLength() + ","
          + f.getTranspositions() + ")" + boost(q);
    } else if (q instanceof TermRangeQuery) {
      TermRangeQuery r = (TermRangeQuery) q;
      return "range(" + esc(r.getField()) + "|"
          + (r.getLowerTerm() == null ? "null" : esc(r.getLowerTerm().utf8ToString())) + "|"
          + (r.getUpperTerm() == null ? "null" : esc(r.getUpperTerm().utf8ToString())) + "|"
          + r.includesLower() + "|" + r.includesUpper() + ")" + boost(q);
    } else if (q instanceof RegexpQuery) {
      return "regexp(" + esc(q.toString()) + ")";
    } else if (q instanceof MatchAllDocsQuery) {
      return "all" + boost(q);
    }
    return "?" + q.getClass().getName();
  }
}
