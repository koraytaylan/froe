import java.lang.reflect.Field;
public class Chars {
  public static void main(String[] a) throws Exception {
    Class<?> c = Class.forName("com.sun.org.apache.xerces.internal.util.XMLChar");
    Field f = c.getDeclaredField("CHARS"); f.setAccessible(true);
    byte[] chars = (byte[]) f.get(null);
    String[] names = {"VALID","SPACE","NAME_START","NAME","PUBID","CONTENT","NCNAME_START","NCNAME"};
    for (int bit = 0; bit < 8; bit++) {
      StringBuilder sb = new StringBuilder();
      int n = 0; int start = -1;
      for (int i = 0; i <= 0x10000; i++) {
        boolean on = i < 0x10000 && (chars[i] & (1 << bit)) != 0;
        if (on && start < 0) start = i;
        if (!on && start >= 0) { sb.append(String.format("(0x%04X, 0x%04X), ", start, i - 1)); n++; if (n % 6 == 0) sb.append("\n    "); start = -1; }
      }
      System.out.println("/// `XMLChar.MASK_" + names[bit] + "` ranges.\npub(super) const " + names[bit] + ": &[(u16, u16)] = &[\n    " + sb.toString().trim() + "\n];");
    }
  }
}
