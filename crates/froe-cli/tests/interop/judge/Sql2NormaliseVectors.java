/*
 * Oak's normalisation of parsed SQL-2 statements, as known-answer vectors
 * for froe's `query::engine::normalise` (QL §10, QE §2.2, §3.1).
 *
 * The oracle is `oak-core` 1.90.0 from the pinned image: each statement is
 * parsed as `QueryEngineImpl.parseQuery` parses it
 * (`SQL2Parser.parse(statement, false)`, node types and namespaces as in
 * `Sql2ParseVectors.java`, whose provider this reuses), then
 * `buildAlternativeQuery()` runs on the parsed query and `init()` on both,
 * in that order (QL §1.2 steps 4-5).
 *
 * Hand-run generator: its output is the fixture
 * `crates/froe/tests/fixtures/query/sql2-normalise-vectors.txt`. Run it as
 * `Sql2ParseVectors.java` is run (same class path), compiling both files
 * and running `Sql2NormaliseVectors`, with the input list (`sql2
 * <escaped statement>` lines) on stdin.
 *
 * Prints, per statement, the input line, then:
 *   `=> ` the parse error, when the parse fails (and nothing else);
 *   `alt same` when the alternative is the query itself, or `alt ` and its
 *     `toString()`, then `member ` and each member's `getStatement()`
 *     from left to right (past 32 members, one `members ` line instead:
 *     their count and the `hashCode()` of their statements joined by
 *     newlines); `alt! ` and the exception when building throws;
 *   `init ` and the initialised query's `toString()` (its constraint
 *     simplified) or `init! ` and the exception, then `binds ` and
 *     `getBindVariableNames()`;
 *   for an alternative, `alt-init ` and its `toString()` after `init()`, or
 *     `alt-init! ` and the exception.
 * Texts are escaped as in `Sql2ParseVectors.java`; a text other than the
 * statement longer than 1000 characters is printed as `~`, its length and
 * its `hashCode()`. The last line names the JVM.
 */
import java.io.*;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.*;
import org.apache.jackrabbit.oak.namepath.impl.GlobalNameMapper;
import org.apache.jackrabbit.oak.namepath.impl.NamePathMapperImpl;
import org.apache.jackrabbit.oak.query.*;

public final class Sql2NormaliseVectors {
  public static void main(String[] args) throws Exception {
    Map<String, String> mappings = new HashMap<>();
    for (String[] ns : Sql2ParseVectors.NAMESPACES) mappings.put(ns[0], ns[1]);
    NamePathMapperImpl mapper = new NamePathMapperImpl(new GlobalNameMapper(mappings));
    BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
    PrintStream out = new PrintStream(System.out, true, "UTF-8");
    for (String line; (line = in.readLine()) != null; ) {
      if (line.isEmpty() || line.startsWith("#")) {
        out.println(line);
        continue;
      }
      int space = line.indexOf(' ');
      String statement = Sql2ParseVectors.unescape(line.substring(space + 1));
      QueryEngineSettings settings = new QueryEngineSettings();
      SQL2Parser parser = new SQL2Parser(mapper, Sql2ParseVectors.PROVIDER, settings,
          settings.getQueryStatsReporter().getQueryExecution(statement, "JCR-SQL2"));
      out.println("sql2 " + Sql2ParseVectors.escape(statement));
      Query q;
      try {
        q = parser.parse(statement, false);
      } catch (Throwable e) {
        out.println("=> " + escape(e.toString()));
        out.println();
        continue;
      }
      Query alt = q;
      try {
        alt = q.buildAlternativeQuery();
        if (alt == q) {
          out.println("alt same");
        } else {
          out.println("alt " + escape(alt.toString()));
          List<Query> members = new ArrayList<>();
          leaves(alt, members);
          if (members.size() > 32) {
            List<String> statements = new ArrayList<>();
            for (Query m : members) statements.add(m.getStatement());
            out.println("members " + members.size() + " " + String.join("\n", statements).hashCode());
          } else {
            for (Query m : members) out.println("member " + escape(m.getStatement()));
          }
        }
      } catch (Throwable e) {
        out.println("alt! " + escape(e.toString()));
      }
      try {
        q.init();
        out.println("init " + escape(q.toString()));
        out.println("binds " + escape(String.valueOf(q.getBindVariableNames())));
      } catch (Throwable e) {
        out.println("init! " + escape(e.toString()));
      }
      if (alt != q) {
        try {
          alt.init();
          out.println("alt-init " + escape(alt.toString()));
        } catch (Throwable e) {
          out.println("alt-init! " + escape(e.toString()));
        }
      }
      out.println();
    }
    out.println("# jvm " + System.getProperty("java.vm.vendor") + " " + System.getProperty("java.runtime.version"));
  }

  /** The queries of a union tree, left to right, without recursion. */
  static void leaves(Query q, List<Query> into) throws Exception {
    Deque<Query> pending = new ArrayDeque<>();
    pending.push(q);
    while (!pending.isEmpty()) {
      Query next = pending.pop();
      if (next instanceof UnionQueryImpl) {
        pending.push((Query) field(next, "right"));
        pending.push((Query) field(next, "left"));
      } else {
        into.add(next);
      }
    }
  }

  static Object field(Object o, String name) throws Exception {
    Field f = o.getClass().getDeclaredField(name);
    f.setAccessible(true);
    return f.get(o);
  }

  static String escape(String s) {
    if (s.length() > 1000) return "~" + s.length() + " " + s.hashCode();
    return Sql2ParseVectors.escape(s);
  }
}
