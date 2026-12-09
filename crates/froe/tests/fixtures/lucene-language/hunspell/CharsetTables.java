// Dumps every charset the image's JVM knows, for froe's Hunspell port:
// its canonical name and its aliases (README.md).
//
// Usage: java CharsetTables > charsets.tsv
// Columns: name \t aliases (sorted, comma-separated)

import java.nio.charset.Charset;
import java.util.*;

public class CharsetTables {
    public static void main(String[] args) {
        for (Charset cs : Charset.availableCharsets().values()) {
            List<String> aliases = new ArrayList<>(cs.aliases());
            Collections.sort(aliases);
            System.out.print(cs.name() + "\t" + String.join(",", aliases) + "\n");
        }
    }
}
