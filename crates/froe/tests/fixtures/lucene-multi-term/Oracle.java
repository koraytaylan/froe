import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.analysis.tokenattributes.TermToBytesRefAttribute;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.search.*;
import org.apache.lucene.store.RAMDirectory;
import org.apache.lucene.util.AttributeImpl;
import org.apache.lucene.util.BytesRef;
import org.apache.lucene.util.Version;

/**
 * Oracle for froe's multi-term rewrites (plan 0013, task 1345): builds the
 * term dictionaries each case describes as a real Lucene 4.7.2 index (one
 * segment per "segment" line, in order, never merged), constructs each
 * query, and prints what MultiTermQuery.rewrite(reader) returns under the
 * class's own rewrite method and under SCORING_BOOLEAN_QUERY_REWRITE.
 *
 * Input lines (tab-separated):
 *   case NAME
 *   segment FIELD ITEMS      ITEMS: space-separated HEX:DF, long:V:DF,
 *                            int:V:DF or double:BITSHEX:DF; document i of
 *                            the segment holds every item whose DF > i
 *   empty N                  a segment of N documents without the field
 *   query ID BOOSTBITS KIND ARGS...
 *     prefix FIELD HEX | wildcard FIELD HEX | regexp FIELD HEX
 *     range FIELD LOWER UPPER INCLUDELOWER INCLUDEUPPER   (bounds HEX or -)
 *     numeric FIELD long|int|double MIN MAX MININCLUSIVE MAXINCLUSIVE
 *     fuzzy FIELD HEX MAXEDITS PREFIXLENGTH MAXEXPANSIONS TRANSPOSITIONS
 * Output lines: CASE ID construct|default|scoring DUMP, where DUMP is
 *   !Class: message, CS(BOOSTBITS)[filter], CS(BOOSTBITS)[DUMP],
 *   B(COORDDISABLED,MSM,BOOSTBITS){OCCUR DUMP;...} or T(HEX,BOOSTBITS).
 */
public class Oracle {
  public interface BytesTermAttribute extends TermToBytesRefAttribute {
    void setBytes(byte[] bytes);
  }

  public static final class BytesTermAttributeImpl extends AttributeImpl implements BytesTermAttribute, TermToBytesRefAttribute {
    private final BytesRef shared = new BytesRef();
    private byte[] current = new byte[0];
    public void setBytes(byte[] bytes) { current = bytes; }
    public int fillBytesRef() {
      shared.bytes = current;
      shared.offset = 0;
      shared.length = current.length;
      return shared.hashCode();
    }
    public BytesRef getBytesRef() { return shared; }
    public void clear() {}
    public void copyTo(AttributeImpl target) { ((BytesTermAttribute) target).setBytes(current); }
  }

  static final class BytesStream extends TokenStream {
    private final BytesTermAttribute term = addAttribute(BytesTermAttribute.class);
    private final List<byte[]> terms;
    private int next;
    BytesStream(List<byte[]> terms) { this.terms = terms; }
    public boolean incrementToken() {
      if (next == terms.size()) return false;
      clearAttributes();
      term.setBytes(terms.get(next++));
      return true;
    }
    public void reset() { next = 0; }
  }

  static final FieldType BYTES_TYPE = new FieldType();
  static {
    BYTES_TYPE.setIndexed(true);
    BYTES_TYPE.setTokenized(true);
    BYTES_TYPE.setOmitNorms(true);
    BYTES_TYPE.setIndexOptions(FieldInfo.IndexOptions.DOCS_ONLY);
    BYTES_TYPE.freeze();
  }

  static byte[] hex(String text) {
    byte[] out = new byte[text.length() / 2];
    for (int i = 0; i < out.length; i++) out[i] = (byte) Integer.parseInt(text.substring(2 * i, 2 * i + 2), 16);
    return out;
  }

  static String hex(BytesRef bytes) {
    StringBuilder out = new StringBuilder();
    for (int i = 0; i < bytes.length; i++) out.append(String.format("%02x", bytes.bytes[bytes.offset + i] & 0xff));
    return out.toString();
  }

  static String bits(float value) { return String.format("%08x", Float.floatToRawIntBits(value)); }

  static String dump(Query query) {
    if (query instanceof ConstantScoreQuery) {
      ConstantScoreQuery constant = (ConstantScoreQuery) query;
      String inner = constant.getQuery() == null ? "filter" : dump(constant.getQuery());
      return "CS(" + bits(query.getBoost()) + ")[" + inner + "]";
    }
    if (query instanceof BooleanQuery) {
      BooleanQuery bool = (BooleanQuery) query;
      StringBuilder out = new StringBuilder("B(" + (bool.isCoordDisabled() ? 1 : 0) + ","
          + bool.getMinimumNumberShouldMatch() + "," + bits(query.getBoost()) + "){");
      for (BooleanClause clause : bool.clauses()) {
        out.append(clause.getOccur() == BooleanClause.Occur.MUST ? "+"
            : clause.getOccur() == BooleanClause.Occur.MUST_NOT ? "-" : "");
        out.append(dump(clause.getQuery())).append(';');
      }
      return out.append('}').toString();
    }
    if (query instanceof TermQuery) {
      return "T(" + hex(((TermQuery) query).getTerm().bytes()) + "," + bits(query.getBoost()) + ")";
    }
    return "?" + query.getClass().getSimpleName();
  }

  static String failure(Throwable error) {
    return "!" + error.getClass().getSimpleName() + ": " + error.getMessage();
  }

  static Document document(String field, List<String> items, int doc) {
    Document document = new Document();
    List<byte[]> bytes = new ArrayList<>();
    for (String item : items) {
      String[] parts = item.split(":", -1);
      int df = Integer.parseInt(parts[parts.length - 1]);
      if (df <= doc) continue;
      if (parts.length == 2) bytes.add(hex(parts[0]));
      else if (parts[0].equals("long")) document.add(new LongField(field, Long.parseLong(parts[1]), Field.Store.NO));
      else if (parts[0].equals("int")) document.add(new IntField(field, Integer.parseInt(parts[1]), Field.Store.NO));
      else document.add(new DoubleField(field,
          Double.longBitsToDouble(Long.parseUnsignedLong(parts[1], 16)), Field.Store.NO));
    }
    if (!bytes.isEmpty()) document.add(new Field(field, new BytesStream(bytes), BYTES_TYPE));
    return document;
  }

  static int documents(List<String> items) {
    int count = 0;
    for (String item : items) {
      String[] parts = item.split(":", -1);
      count = Math.max(count, Integer.parseInt(parts[parts.length - 1]));
    }
    return count;
  }

  static BytesRef bound(String text) { return text.equals("-") ? null : new BytesRef(hex(text)); }

  static Query construct(String[] parts) {
    String kind = parts[3];
    String field = parts[4];
    switch (kind) {
      case "prefix": return new PrefixQuery(new Term(field, new BytesRef(hex(parts[5]))));
      case "wildcard": return new WildcardQuery(new Term(field, new BytesRef(hex(parts[5]))));
      case "regexp": return new RegexpQuery(new Term(field, new BytesRef(hex(parts[5]))));
      case "range": return new TermRangeQuery(field, bound(parts[5]), bound(parts[6]),
          parts[7].equals("1"), parts[8].equals("1"));
      case "numeric": {
        boolean minInclusive = parts[8].equals("1");
        boolean maxInclusive = parts[9].equals("1");
        String min = parts[6], max = parts[7];
        if (parts[5].equals("long")) return NumericRangeQuery.newLongRange(field, 4,
            min.equals("-") ? null : Long.parseLong(min), max.equals("-") ? null : Long.parseLong(max),
            minInclusive, maxInclusive);
        if (parts[5].equals("int")) return NumericRangeQuery.newIntRange(field, 4,
            min.equals("-") ? null : Integer.parseInt(min), max.equals("-") ? null : Integer.parseInt(max),
            minInclusive, maxInclusive);
        return NumericRangeQuery.newDoubleRange(field, 4,
            min.equals("-") ? null : Double.longBitsToDouble(Long.parseUnsignedLong(min, 16)),
            max.equals("-") ? null : Double.longBitsToDouble(Long.parseUnsignedLong(max, 16)),
            minInclusive, maxInclusive);
      }
      case "fuzzy": return new FuzzyQuery(new Term(field, new BytesRef(hex(parts[5]))),
          Integer.parseInt(parts[6]), Integer.parseInt(parts[7]), Integer.parseInt(parts[8]),
          parts[9].equals("1"));
      default: throw new IllegalStateException(kind);
    }
  }

  public static void main(String[] args) throws Exception {
    List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
    PrintStream out = new PrintStream(new FileOutputStream(args[1]), true, "UTF-8");
    String name = null;
    RAMDirectory directory = null;
    IndexWriter writer = null;
    DirectoryReader reader = null;
    for (String line : lines) {
      if (line.isEmpty() || line.startsWith("//")) continue;
      String[] parts = line.split("\t", -1);
      if (parts[0].equals("case")) {
        if (reader != null) reader.close();
        reader = null;
        name = parts[1];
        directory = new RAMDirectory();
        IndexWriterConfig config = new IndexWriterConfig(Version.LUCENE_47, new WhitespaceAnalyzer(Version.LUCENE_47));
        config.setMergePolicy(NoMergePolicy.NO_COMPOUND_FILES);
        writer = new IndexWriter(directory, config);
      } else if (parts[0].equals("segment") || parts[0].equals("empty")) {
        if (parts[0].equals("segment")) {
          List<String> items = Arrays.asList(parts[2].split(" "));
          for (int doc = 0, n = documents(items); doc < n; doc++) writer.addDocument(document(parts[1], items, doc));
        } else {
          for (int doc = 0, n = Integer.parseInt(parts[1]); doc < n; doc++) writer.addDocument(new Document());
        }
        writer.commit();
      } else if (parts[0].equals("query")) {
        if (reader == null) {
          writer.close();
          reader = DirectoryReader.open(directory);
        }
        String prefix = name + "\t" + parts[1] + "\t";
        Query query;
        try {
          query = construct(parts);
        } catch (RuntimeException e) {
          out.println(prefix + "construct\t" + failure(e));
          continue;
        }
        query.setBoost(Float.intBitsToFloat((int) Long.parseLong(parts[2], 16)));
        try {
          out.println(prefix + "default\t" + dump(query.rewrite(reader)));
        } catch (RuntimeException e) {
          out.println(prefix + "default\t" + failure(e));
        }
        MultiTermQuery scoring = (MultiTermQuery) query.clone();
        scoring.setRewriteMethod(MultiTermQuery.SCORING_BOOLEAN_QUERY_REWRITE);
        try {
          out.println(prefix + "scoring\t" + dump(scoring.rewrite(reader)));
        } catch (RuntimeException e) {
          out.println(prefix + "scoring\t" + failure(e));
        }
      }
    }
    if (reader != null) reader.close();
    out.close();
  }
}
