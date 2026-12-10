import java.lang.reflect.Method;
import java.text.DateFormatSymbols;
import java.util.*;

/** Dumps DateFormatSymbols(Locale.ENGLISH)'s zone strings as SimpleDateFormat fills them. */
public class ZoneNames {
    static String hex(String s) {
        if (s == null) return "-";
        StringBuilder b = new StringBuilder("=");
        for (char c : s.toCharArray()) {
            if (c >= 0x20 && c < 0x7f && c != '\\' && c != '\t') b.append(c);
            else b.append(String.format("\\u%04x", (int) c));
        }
        return b.toString();
    }
    public static void main(String[] a) throws Exception {
        DateFormatSymbols symbols = DateFormatSymbols.getInstance(Locale.ENGLISH);
        Method wrapper = DateFormatSymbols.class.getDeclaredMethod("getZoneStringsWrapper");
        wrapper.setAccessible(true);
        String[][] rows = (String[][]) wrapper.invoke(symbols);
        Class<?> util = Class.forName("sun.util.locale.provider.TimeZoneNameUtility");
        Method retrieve = util.getDeclaredMethod("retrieveDisplayName", String.class, boolean.class, int.class, Locale.class);
        retrieve.setAccessible(true);
        System.err.println("rows " + rows.length);
        for (String[] row : rows) {
            StringBuilder b = new StringBuilder(row[0]);
            for (int i = 1; i <= 4; i++) {
                String name = row[i];
                if (name != null && name.isEmpty()) {
                    name = (String) retrieve.invoke(null, row[0], i >= 3, i % 2, Locale.ENGLISH);
                }
                b.append('\t').append(hex(name));
            }
            System.out.println(b);
        }
        String[] eras = symbols.getEras();
        System.err.println("ampm " + Arrays.toString(symbols.getAmPmStrings()) + " eras " + Arrays.toString(eras));
        System.err.println("months " + Arrays.toString(symbols.getMonths()) + Arrays.toString(symbols.getShortMonths()));
        System.err.println("weekdays " + Arrays.toString(symbols.getWeekdays()) + Arrays.toString(symbols.getShortWeekdays()));
        DateFormatSymbols us = DateFormatSymbols.getInstance(Locale.US);
        System.err.println("us ampm " + Arrays.toString(us.getAmPmStrings()));
        java.text.DecimalFormatSymbols d = java.text.DecimalFormatSymbols.getInstance(Locale.ENGLISH);
        System.err.println("nan " + hex(d.getNaN()) + " inf " + hex(d.getInfinity()) + " minus " + hex(d.getMinusSign() + "") + " exp " + d.getExponentSeparator() + " zero " + d.getZeroDigit());
        java.text.DecimalFormatSymbols du = java.text.DecimalFormatSymbols.getInstance(Locale.US);
        System.err.println("us nan " + hex(du.getNaN()) + " inf " + hex(du.getInfinity()) + " minus " + hex(du.getMinusSign() + "") + " exp " + du.getExponentSeparator());
        System.err.println("default locale " + Locale.getDefault() + " " + Locale.getDefault(Locale.Category.FORMAT));
    }
}
