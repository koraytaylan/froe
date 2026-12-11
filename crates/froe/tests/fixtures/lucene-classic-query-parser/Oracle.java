import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.jackrabbit.oak.plugins.index.lucene.OakAnalyzer;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.miscellaneous.LimitTokenCountAnalyzer;
import org.apache.lucene.index.Term;
import org.apache.lucene.queryparser.classic.ParseException;
import org.apache.lucene.queryparser.classic.QueryParser;
import org.apache.lucene.search.*;
import org.apache.lucene.util.Version;

/**
 * Oracle for froe's port of Lucene 4.7.2's classic query parser: parses each
 * input line exactly as Oak 1.90.0's LucenePropertyIndex parses the text of a
 * native('lucene', ...) query -- new QueryParser(LUCENE_47, "", analyzer)
 * .parse(text), a ParseException rethrown as new RuntimeException(e) -- and
 * prints a structural dump of the query, or the exception chain Oak sees.
 *
 * Input lines: chain TAB text, where chain is default (OakAnalyzer under
 * LimitTokenCountAnalyzer(10000)), original (indexOriginalTerm) or limit3
 * (a cap of 3 tokens). A text starting with "#hex:" is UTF-16 code units in
 * hex, separated by spaces.
 *
 * Output lines: chain TAB escaped text TAB result, where the result is
 * "= <Query.toString()>" TAB a structural dump, or "! " and the exception
 * chain, each link's toString() joined by " | ". Escaping doubles a
 * backslash and writes controls, DEL and surrogates as \\uXXXX.
 */
public class Oracle {
  public static void main(String[] args) throws Exception {
    List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
    PrintStream out = new PrintStream(new FileOutputStream(args[1]), true, "UTF-8");
    out.println("# locale=" + Locale.getDefault() + " timezone=" + TimeZone.getDefault().getID()
        + " maxClauseCount=" + BooleanQuery.getMaxClauseCount());
    for (String line : lines) {
      if (line.isEmpty() || line.startsWith("//")) continue;
      String[] parts = line.split("\t", 2);
      String chain = parts[0];
      String text = parts[1];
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
      } else if (chain.equals("limit3")) {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 3);
      } else {
        analyzer = new LimitTokenCountAnalyzer(new OakAnalyzer(Version.LUCENE_47), 10000);
      }
      String result;
      try {
        QueryParser parser = new QueryParser(Version.LUCENE_47, "", analyzer);
        Query query;
        try {
          query = parser.parse(text);
        } catch (ParseException e) {
          throw new RuntimeException(e);
        }
        result = "= " + esc(query.toString()) + "\t" + dump(query);
      } catch (Throwable t) {
        StringBuilder sb = new StringBuilder("! ");
        for (Throwable link = t; link != null; link = link.getCause()) {
          if (link != t) sb.append(" | ");
          sb.append(link.toString());
        }
        result = esc(sb.toString());
      }
      out.println(chain + "\t" + esc(text) + "\t" + result);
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
      String field = ((RegexpQuery) q).getField();
      return "regexp(" + esc(field) + "|" + esc(q.toString(field)) + ")";
    } else if (q instanceof MatchAllDocsQuery) {
      return "all" + boost(q);
    }
    return "?" + q.getClass().getName();
  }
}
