import java.lang.reflect.*; import java.util.*;
public class Enc {
  public static void main(String[] a) throws Exception {
    Class<?> c = Class.forName("com.sun.org.apache.xerces.internal.util.EncodingMap");
    Field f = c.getDeclaredField("fIANA2JavaMap"); f.setAccessible(true);
    Map<String,String> m = new TreeMap<>((Map<String,String>) f.get(null));
    for (Map.Entry<String,String> e : m.entrySet()) {
      System.out.println("    (\"" + e.getKey() + "\", \"" + e.getValue() + "\"),");
    }
  }
}
