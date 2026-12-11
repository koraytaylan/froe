/*
 * Oak's SQL-2 parser on a list of statements, as known-answer vectors for
 * froe's `query::language::sql2` (QL §3-§5, §9).
 *
 * The oracle is `org.apache.jackrabbit.oak.query.SQL2Parser` itself, from
 * the pinned image's `oak-core` 1.90.0 bundle, configured as
 * `QueryEngineImpl.parseQuery` configures it and run as
 * `parser.parse(statement, false)`: the statement is parsed, not
 * initialised. Node types come from a fixed provider that froe's tests
 * rebuild as a store (`TYPES` below), and names map through a
 * `GlobalNameMapper` over the namespaces of `NAMESPACES`.
 *
 * Hand-run generator: its output is the fixture
 * `crates/froe/tests/fixtures/query/sql2-parse-vectors.txt` (and, for SQL-1,
 * `sql1-parse-vectors.txt`). Run it inside
 * the pinned image, against that image's jars and JVM, with the input list
 * (`<mode> <escaped statement>` lines, modes `sql2`, `nolit` for
 * `JCR-SQL2-noLiterals`, `xpath` for converted text, `sql1` and `sql1nolit`
 * for `sql-noLiterals`) on stdin:
 *
 *   timeout 300 podman run --rm --pull=never --network none --platform linux/amd64 -i \
 *     --entrypoint /bin/sh -v crates/froe-cli/tests/interop/judge:/judge:ro \
 *     docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
 *     -c 'A=/opt/sling/artifacts; CP=$(ls $A/org/apache/jackrabbit/oak-core/1.90.0/*.jar \
 *           $A/org/apache/jackrabbit/oak-api/1.90.0/*.jar $A/org/apache/jackrabbit/oak-commons/1.90.0/*.jar \
 *           $A/org/apache/jackrabbit/oak-core-spi/1.90.0/*.jar $A/org/apache/jackrabbit/oak-store-spi/1.90.0/*.jar \
 *           $A/org/apache/jackrabbit/oak-query-spi/1.90.0/*.jar $A/org/apache/jackrabbit/oak-shaded-guava/1.90.0/*.jar \
 *           $A/org/apache/jackrabbit/oak-jackrabbit-api/1.90.0/*.jar $A/org/apache/jackrabbit/oak-security-spi/1.90.0/*.jar \
 *           $A/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/*.jar \
 *           $A/org/apache/sling/org.apache.sling.jcr.jcr-wrapper/2.0.0/*.jar \
 *           $A/org/apache/sling/org.apache.sling.commons.log/6.0.4/*-all.jar \
 *           $A/org/apache/commons/commons-lang3/3.20.0/*.jar $A/org/apache/commons/commons-collections4/4.5.0/*.jar \
 *           $A/commons-io/commons-io/2.21.0/*.jar | tr "\n" ":"); \
 *         mkdir -p /tmp/classes && javac -nowarn -cp "$CP" -d /tmp/classes /judge/Sql2ParseVectors.java \
 *         && java -cp "/tmp/classes:$CP" Sql2ParseVectors' < vectors.txt
 *
 * Prints, per statement, the input line, then `=> ` and the parsed
 * query's `toString()` (QL §9) or the exception's `toString()`, and for a
 * parsed query `== ` and the flags `toString()` does not show (read by
 * reflection). Texts escape a backslash, newline, tab and carriage
 * return as in Java source, and every other unit outside printable ASCII
 * as a backslash, `u` and four hex digits. The last line names the JVM.
 */
import java.io.*;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.*;
import org.apache.jackrabbit.oak.namepath.impl.GlobalNameMapper;
import org.apache.jackrabbit.oak.namepath.impl.NamePathMapperImpl;
import org.apache.jackrabbit.oak.query.*;
import org.apache.jackrabbit.oak.query.ast.NodeTypeInfo;
import org.apache.jackrabbit.oak.query.ast.NodeTypeInfoProvider;

public final class Sql2ParseVectors {
  /** name, mixin, then the named single-valued properties. */
  static final String[][] TYPES = {
    {"nt:base", "false", "jcr:primaryType"},
    {"nt:unstructured", "false", "jcr:primaryType"},
    {"nt:file", "false", "jcr:primaryType", "jcr:created", "jcr:createdBy"},
    {"nt:folder", "false", "jcr:primaryType", "jcr:created", "jcr:createdBy"},
    {"mix:referenceable", "true", "jcr:uuid"},
    {"nt:resource", "false", "jcr:primaryType", "jcr:data", "jcr:encoding", "jcr:mimeType",
        "jcr:lastModified", "jcr:lastModifiedBy"},
    {"test:empty", "false"},
  };

  static final String[][] NAMESPACES = {
    {"", ""},
    {"jcr", "http://www.jcp.org/jcr/1.0"},
    {"nt", "http://www.jcp.org/jcr/nt/1.0"},
    {"mix", "http://www.jcp.org/jcr/mix/1.0"},
    {"test", "http://example.org/test"},
  };

  static final class Info implements NodeTypeInfo {
    final String[] row;
    Info(String[] row) { this.row = row; }
    public boolean exists() { return row != null; }
    public String getNodeTypeName() { return row[0]; }
    public Set<String> getSuperTypes() { return new HashSet<>(); }
    public Set<String> getPrimarySubTypes() { return new HashSet<>(); }
    public Set<String> getMixinSubTypes() { return new HashSet<>(); }
    public boolean isMixin() { return Boolean.parseBoolean(row[1]); }
    public Iterable<String> getNamesSingleValuesProperties() {
      return Arrays.asList(row).subList(2, row.length);
    }
  }

  static final NodeTypeInfoProvider PROVIDER = name -> {
    for (String[] row : TYPES) {
      if (row[0].equals(name)) return new Info(row);
    }
    return new Info(null);
  };

  public static void main(String[] args) throws Exception {
    Map<String, String> mappings = new HashMap<>();
    for (String[] ns : NAMESPACES) mappings.put(ns[0], ns[1]);
    NamePathMapperImpl mapper = new NamePathMapperImpl(new GlobalNameMapper(mappings));
    BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
    PrintStream out = new PrintStream(System.out, true, "UTF-8");
    for (String line; (line = in.readLine()) != null; ) {
      if (line.isEmpty() || line.startsWith("#")) {
        out.println(line);
        continue;
      }
      int space = line.indexOf(' ');
      String mode = space < 0 ? line : line.substring(0, space);
      String statement = space < 0 ? "" : unescape(line.substring(space + 1));
      QueryEngineSettings settings = new QueryEngineSettings();
      SQL2Parser parser = new SQL2Parser(mapper, PROVIDER, settings,
          settings.getQueryStatsReporter().getQueryExecution(statement, "JCR-SQL2"));
      switch (mode) {
        case "sql2": break;
        case "nolit": parser.setAllowNumberLiterals(false); parser.setAllowTextLiterals(false); break;
        case "xpath": parser.setIncludeSelectorNameInWildcardColumns(false); break;
        case "sql1": parser.setSupportSQL1(true); break;
        case "sql1nolit":
          parser.setSupportSQL1(true); parser.setAllowNumberLiterals(false); parser.setAllowTextLiterals(false); break;
        default: throw new IllegalArgumentException(mode);
      }
      out.println(mode + " " + escape(statement));
      try {
        Query q = parser.parse(statement, false);
        out.println("=> " + escape(q.toString()));
        out.println("== " + escape(describe(q, statement)));
      } catch (Throwable e) {
        out.println("=> " + escape(e.toString()));
      }
      out.println();
    }
    out.println("# jvm " + System.getProperty("java.vm.vendor") + " " + System.getProperty("java.runtime.version"));
  }

  static Object field(Object o, String name) throws Exception {
    Field f = o.getClass().getDeclaredField(name);
    f.setAccessible(true);
    return f.get(o);
  }

  static String optional(Object o) {
    Optional<?> v = (Optional<?>) o;
    return v.isPresent() ? String.valueOf(v.get()) : "-";
  }

  static String describe(Query q, String statement) throws Exception {
    StringBuilder b = new StringBuilder();
    if (q instanceof UnionQueryImpl) {
      b.append("union(all=").append(field(q, "unionAll"))
          .append(" explain=").append(field(q, "explain"))
          .append(" measure=").append(field(q, "measure"))
          .append(" internal=").append(field(q, "isInternal"))
          .append(" limit=").append(optional(field(q, "limit")))
          .append(" offset=").append(optional(field(q, "offset")))
          .append(" ordered=").append(field(q, "orderings") != null)
          .append(" ").append(describe((Query) field(q, "left"), statement))
          .append(" ").append(describe((Query) field(q, "right"), statement))
          .append(")");
    } else {
      QueryOptions o = (QueryOptions) field(q, "queryOptions");
      b.append("query(distinct=").append(field(q, "distinct"))
          .append(" explain=").append(field(q, "explain"))
          .append(" measure=").append(field(q, "measure"))
          .append(" internal=").append(field(q, "isInternal"))
          .append(" limit=").append(optional(field(q, "limit")))
          .append(" offset=").append(optional(field(q, "offset")))
          .append(" traversal=").append(o.traversal)
          .append(" index-name=").append(o.indexName)
          .append(" index-tag=").append(o.indexTag)
          .append(" prefetches=").append(optional(o.prefetchCount))
          .append(" prefetch=").append(o.prefetch)
          .append(" same-statement=").append(statement.equals(field(q, "statement")))
          .append(")");
    }
    return b.toString();
  }

  static String escape(String s) {
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < s.length(); i++) {
      char c = s.charAt(i);
      if (c == '\\') b.append("\\\\");
      else if (c == '\n') b.append("\\n");
      else if (c == '\t') b.append("\\t");
      else if (c == '\r') b.append("\\r");
      else if (c < 0x20 || c >= 0x7f) b.append(String.format("\\u%04X", (int) c));
      else b.append(c);
    }
    return b.toString();
  }

  static String unescape(String s) {
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < s.length(); i++) {
      char c = s.charAt(i);
      if (c != '\\') { b.append(c); continue; }
      char n = s.charAt(++i);
      switch (n) {
        case 'n': b.append('\n'); break;
        case 't': b.append('\t'); break;
        case 'r': b.append('\r'); break;
        case 'u': b.append((char) Integer.parseInt(s.substring(i + 1, i + 5), 16)); i += 4; break;
        default: b.append(n);
      }
    }
    return b.toString();
  }
}
