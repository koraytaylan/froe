import java.util.*; import java.nio.charset.*;
public class Aliases {
  public static void main(String[] a) {
    for (Charset cs : Charset.availableCharsets().values()) {
      boolean single = false;
      try { single = cs.newEncoder().maxBytesPerChar() == 1.0f; } catch (Exception x) {}
      StringBuilder b = new StringBuilder("    (\"" + cs.name() + "\", " + single + ", &[");
      List<String> al = new ArrayList<>(new TreeSet<>(cs.aliases()));
      for (int i = 0; i < al.size(); i++) b.append(i == 0 ? "" : ", ").append('"').append(al.get(i)).append('"');
      System.out.println(b.append("]),"));
    }
  }
}
