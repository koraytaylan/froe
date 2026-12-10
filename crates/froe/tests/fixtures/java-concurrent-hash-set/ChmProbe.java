import java.nio.file.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Replays an operation script (+name adds, -name removes, = prints the
 * iteration order) on ConcurrentHashMap.newKeySet() — what Oak's
 * SetUtils.newConcurrentHashSet() returns — and prints each order.
 */
public class ChmProbe {
  public static void main(String[] a) throws Exception {
    Set<String> set = ConcurrentHashMap.newKeySet();
    StringBuilder out = new StringBuilder();
    for (String line : Files.readAllLines(Paths.get(a[0]))) {
      if (line.isEmpty()) continue;
      char op = line.charAt(0);
      String name = line.substring(1);
      if (op == '+') set.add(name);
      else if (op == '-') set.remove(name);
      else out.append(String.join(",", set)).append('\n');
    }
    Files.write(Paths.get(a[1]), out.toString().getBytes("UTF-8"));
  }
}
