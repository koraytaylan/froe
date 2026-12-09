// Prints the ranges of the five Character.getType categories the
// normalizers group reads -- UPPERCASE_LETTER, LOWERCASE_LETTER,
// OTHER_LETTER, NON_SPACING_MARK, FORMAT -- as the running JVM knows them,
// over every code point. Run inside the pinned image (see README.md); its
// output is the table in
// crates/froe/src/index/lucene/analysis/language/normalizers/categories.rs.
//
// Output: one line per maximal range, "<first hex> <last hex> <Lu|Ll|Lo|Mn|Cf>".

public class JvmCategories {
    public static void main(String[] args) {
        System.out.println("# java.version " + System.getProperty("java.version"));
        int start = -1;
        String current = null;
        for (int cp = 0; cp <= 0x110000; cp++) {
            String name = cp == 0x110000 ? null : name(Character.getType(cp));
            if (name == null ? current != null : !name.equals(current)) {
                if (current != null) {
                    System.out.printf("%x %x %s%n", start, cp - 1, current);
                }
                current = name;
                start = cp;
            }
        }
    }

    static String name(int type) {
        switch (type) {
            case Character.UPPERCASE_LETTER: return "Lu";
            case Character.LOWERCASE_LETTER: return "Ll";
            case Character.OTHER_LETTER: return "Lo";
            case Character.NON_SPACING_MARK: return "Mn";
            case Character.FORMAT: return "Cf";
            default: return null;
        }
    }
}
