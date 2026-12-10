import java.lang.reflect.Field;
import java.util.*;

/** Dumps the image's ZoneInfo tables: one line per zone ID. */
public class TzDump {
    static Object get(Object o, String name) throws Exception {
        Field f = o.getClass().getDeclaredField(name);
        f.setAccessible(true);
        return f.get(o);
    }
    public static void main(String[] a) throws Exception {
        System.err.println("default " + TimeZone.getDefault().getID());
        String[] ids = TimeZone.getAvailableIDs();
        System.err.println("ids " + ids.length);
        Map<String, String> data = new LinkedHashMap<>();
        StringBuilder out = new StringBuilder();
        int unique = 0;
        long trans = 0;
        for (String id : ids) {
            TimeZone tz = TimeZone.getTimeZone(id);
            StringBuilder sb = new StringBuilder();
            sb.append(get(tz, "rawOffset")).append(' ').append(get(tz, "dstSavings")).append(' ').append(get(tz, "willGMTOffsetChange"));
            long[] t = (long[]) get(tz, "transitions");
            int[] o = (int[]) get(tz, "offsets");
            int[] p = (int[]) get(tz, "simpleTimeZoneParams");
            sb.append(" T");
            if (t != null) { for (long v : t) sb.append(' ').append(Long.toString(v, 36)); trans += t.length; }
            sb.append(" O");
            if (o != null) for (int v : o) sb.append(' ').append(v);
            sb.append(" P");
            if (p != null) for (int v : p) sb.append(' ').append(v);
            String key = sb.toString();
            if (!data.containsKey(key)) { data.put(key, "z" + unique++); }
            out.append(id).append('\t').append(tz.getID()).append('\t').append(data.get(key)).append('\n');
        }
        System.err.println("unique " + unique + " transitions " + trans);
        StringBuilder blocks = new StringBuilder();
        for (Map.Entry<String, String> e : data.entrySet()) blocks.append(e.getValue()).append('\t').append(e.getKey()).append('\n');
        System.out.print(blocks);
        System.out.print("--\n");
        System.out.print(out);
        for (String probe : new String[]{"UTC", "GMT", "Z", "EST", "est", "PST", "GMT+5", "GMT0", "UT", "Etc/GMT+5"}) {
            TimeZone tz = TimeZone.getTimeZone(probe);
            System.err.println(probe + " -> " + tz.getID() + " " + tz.getClass().getName() + " raw " + tz.getRawOffset());
        }
    }
}
