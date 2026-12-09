import java.nio.charset.Charset;
import java.util.*;
public class All {
  public static void main(String[] a) throws Exception {
    TreeMap<String,String> out = new TreeMap<>();
    for (Charset ch : Charset.availableCharsets().values()) {
      Set<String> names = new TreeSet<>(ch.aliases()); names.add(ch.name());
      for (String n : names) {
        String l = n.toLowerCase(Locale.US);
        if (!l.matches("[-_:.a-z0-9]+")) continue;
        String r;
        try {
          r = org.apache.tika.utils.CharsetUtils.isSupported(l) ? org.apache.tika.utils.CharsetUtils.forName(l).name() : "-";
        } catch (IllegalArgumentException e) { r = "-"; }
        out.put(l, r);
      }
    }
    for (Map.Entry<String,String> e : out.entrySet()) System.out.println(e.getKey()+" "+e.getValue());
  }
}
