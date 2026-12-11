import org.apache.lucene.util.ArrayUtil;

/**
 * The heap probe behind facets.rs's TOP_N_HEAP_LIMIT (plan 0013, follow-up
 * to task 1360). SortedSetDocValuesFacetCounts.getDim allocates its
 * TopOrdAndIntQueue lazily, once a label is counted, as
 * PriorityQueue(topN, false): new Object[topN + 1], or an
 * IllegalArgumentException past ArrayUtil.MAX_ARRAY_LENGTH. This replays that
 * allocation with oak-lucene's own classes in the pinned image's JVM, at its
 * ergonomic heap (no -Xmx, as Sling runs it; QE §1.4), and reports what each
 * topN does, the largest that allocates in an otherwise empty heap, and the
 * JVM's own heap size.
 */
public class HeapProbe {
    static String tryAlloc(int n) {
        System.gc();
        try {
            Class.forName("org.apache.lucene.facet.TopOrdAndIntQueue")
                    .getConstructor(int.class).newInstance(n);
            return "ok";
        } catch (java.lang.reflect.InvocationTargetException e) {
            return e.getCause().toString();
        } catch (Throwable t) {
            return t.toString();
        }
    }

    public static void main(String[] a) throws Exception {
        Runtime r = Runtime.getRuntime();
        System.out.println("maxMemory=" + r.maxMemory());
        System.out.println("ArrayUtil from " + ArrayUtil.class.getProtectionDomain().getCodeSource().getLocation()
                + " MAX_ARRAY_LENGTH=" + ArrayUtil.MAX_ARRAY_LENGTH);
        Class<?> t = Class.forName("org.apache.lucene.facet.TopOrdAndIntQueue");
        System.out.println("TopOrdAndIntQueue from " + t.getProtectionDomain().getCodeSource().getLocation());
        int[] fixed = {1 << 24, 1 << 26, 1 << 27, 1 << 28, 1 << 29, 1 << 30,
                Integer.MAX_VALUE - 257, Integer.MAX_VALUE - 256, Integer.MAX_VALUE - 255,
                Integer.MAX_VALUE};
        for (int n : fixed) {
            System.out.println("topN=" + n + " -> " + tryAlloc(n));
        }
        long lo = 1;
        long hi = Integer.MAX_VALUE - 256;
        while (lo < hi) {
            long mid = (lo + hi + 1) >>> 1;
            if (tryAlloc((int) mid).equals("ok")) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        System.out.println("largest topN allocated=" + lo + "; topN=" + (lo + 1) + " -> "
                + tryAlloc((int) lo + 1));
    }
}
