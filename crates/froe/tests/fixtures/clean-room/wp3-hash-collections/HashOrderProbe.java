// WP3 probe: the iteration order of java.util.HashMap and HashSet after a
// scripted history of puts, removes, putAll/addAll, clear, presized and
// copy construction (spec-java-hash-collections.md §3, §4, §9.1).
//
// Public API only (process.md §2.1.5): HashMap, HashSet, ArrayList and the
// documented hashCode/compareTo of String, Long and Integer, plus a
// probe-local key class with PDFBox COSObjectKey's documented hash and
// order.
//
//   java HashOrderProbe.java                    hand-picked scenarios
//   java HashOrderProbe.java fuzz SEED COUNT    seeded random scenarios
//   java HashOrderProbe.java generic            hand-picked C and N scenarios
//   java HashOrderProbe.java generic SEED COUNT seeded random C and N scenarios
//
// Input column: "TYPE CONTAINER;KEY KEY ...;OP OP ..." where
//   TYPE      S (String), L (Long), I (Integer), K (number.generation key),
//             C (HASH.ID: a Comparable probe key with that hashCode, ordered
//               by ID), N (HASH: a probe key that is not Comparable, with
//               that hashCode, equal when the hashes are)
//   CONTAINER map or set
//   KEY       the script's keys, numbered from 0 in this list
//   OP        +i put/add key i     -i remove key i
//             s+i add key i to the side map/set
//             a   putAll/addAll the side map/set into the main one, then
//                 start a new side one
//             c   clear()          n  replace by new HashMap()/HashSet()
//             N<cap> replace by new HashMap(cap)/HashSet(cap)
//             C   replace by new HashMap(main)/new HashSet(main)
//             =   print the keys in iteration order
// Result column: each print as the key numbers joined by ",", prints
// joined by "|".
//
// Written clean-room; no JDK or prior-port source consulted.

import java.io.BufferedWriter;
import java.io.IOException;
import java.io.OutputStreamWriter;
import java.io.UncheckedIOException;
import java.io.Writer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collection;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.SplittableRandom;

public class HashOrderProbe {
    public static void main(String[] arguments) throws IOException {
        if (arguments.length == 0) {
            try (Vectors vectors = new Vectors("HashOrderProbe")) {
                HandPicked.all(vectors);
            }
        } else if (arguments.length == 3 && arguments[0].equals("fuzz")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("HashOrderProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "hash-order-scripts/SplittableRandom");
                Fuzz fuzz = new Fuzz(new SplittableRandom(seed));
                for (int index = 0; index < count; index++) {
                    String script = fuzz.script();
                    run(vectors, "fuzz/" + seed + "/" + index, script);
                }
            }
        } else if (arguments.length == 1 && arguments[0].equals("generic")) {
            try (Vectors vectors = new Vectors("HashOrderProbe")) {
                HandPicked.generic(vectors);
            }
        } else if (arguments.length == 3 && arguments[0].equals("generic")) {
            long seed = Long.parseLong(arguments[1]);
            int count = Integer.parseInt(arguments[2]);
            try (Vectors vectors = new Vectors("HashOrderProbe")) {
                vectors.metadata("seed", Long.toString(seed));
                vectors.metadata("generator", "hash-order-generic-scripts/SplittableRandom");
                Fuzz fuzz = new Fuzz(new SplittableRandom(seed));
                for (int index = 0; index < count; index++) {
                    String script = fuzz.scriptFor(fuzz.random.nextBoolean() ? 'C' : 'N');
                    run(vectors, "generic-fuzz/" + seed + "/" + index, script);
                }
            }
        } else {
            throw new IllegalArgumentException("usage: [fuzz SEED COUNT | generic [SEED COUNT]]");
        }
    }

    static void run(Vectors vectors, String caseId, String script) {
        vectors.run(caseId, Vectors.escape(script), () -> replay(script));
    }

    // ---- The replayer ----

    /** COSObjectKey's documented hash and order, as PDFBox defines them. */
    record ObjectKey(long number, int generation) implements Comparable<ObjectKey> {
        @Override
        public int hashCode() {
            return Long.hashCode((number << 4) + generation);
        }

        @Override
        public int compareTo(ObjectKey other) {
            int byNumber = Long.compare(number, other.number);
            return byNumber != 0 ? byNumber : Integer.compare(generation, other.generation);
        }
    }

    /** A key with a chosen hashCode, ordered by its ID. */
    record ComparableKey(int hash, int id) implements Comparable<ComparableKey> {
        @Override
        public int hashCode() {
            return hash;
        }

        @Override
        public int compareTo(ComparableKey other) {
            int byId = Integer.compare(id, other.id);
            return byId != 0 ? byId : Integer.compare(hash, other.hash);
        }
    }

    /** A key with a chosen hashCode that is not Comparable. */
    static final class PlainKey {
        final int hash;

        PlainKey(int hash) {
            this.hash = hash;
        }

        @Override
        public int hashCode() {
            return hash;
        }

        @Override
        public boolean equals(Object other) {
            return other instanceof PlainKey plain && plain.hash == hash;
        }
    }

    static Object parseKey(char type, String token) {
        switch (type) {
            case 'S': return token;
            case 'L': return Long.parseLong(token);
            case 'I': return Integer.parseInt(token);
            case 'N': return new PlainKey(Integer.parseInt(token));
            case 'C': {
                int dot = token.indexOf('.');
                return new ComparableKey(Integer.parseInt(token.substring(0, dot)),
                    Integer.parseInt(token.substring(dot + 1)));
            }
            case 'K': {
                int dot = token.indexOf('.');
                return new ObjectKey(Long.parseLong(token.substring(0, dot)),
                    Integer.parseInt(token.substring(dot + 1)));
            }
            default: throw new IllegalArgumentException("key type " + type);
        }
    }

    /** One container under test: a HashMap or a HashSet. */
    static final class Container {
        final boolean map;
        Map<Object, Integer> asMap;
        HashSet<Object> asSet;

        Container(boolean map, int capacity) {
            this.map = map;
            if (map) {
                asMap = capacity < 0 ? new HashMap<>() : new HashMap<>(capacity);
            } else {
                asSet = capacity < 0 ? new HashSet<>() : new HashSet<>(capacity);
            }
        }

        Container(Container source) {
            this.map = source.map;
            if (map) {
                asMap = new HashMap<>(source.asMap);
            } else {
                asSet = new HashSet<>(source.asSet);
            }
        }

        void add(Object key, int value) {
            if (map) {
                asMap.put(key, value);
            } else {
                asSet.add(key);
            }
        }

        void remove(Object key) {
            if (map) {
                asMap.remove(key);
            } else {
                asSet.remove(key);
            }
        }

        void addAll(Container side) {
            if (map) {
                asMap.putAll(side.asMap);
            } else {
                asSet.addAll(side.asSet);
            }
        }

        void clear() {
            if (map) {
                asMap.clear();
            } else {
                asSet.clear();
            }
        }

        Collection<Object> keys() {
            return map ? asMap.keySet() : asSet;
        }
    }

    static String replay(String script) {
        String[] parts = script.split(";", -1);
        char type = parts[0].charAt(0);
        boolean map = parts[0].endsWith("map");
        String[] tokens = parts[1].isEmpty() ? new String[0] : parts[1].split(" ");
        List<Object> keys = new ArrayList<>();
        Map<Object, Integer> numbers = new HashMap<>();
        for (String token : tokens) {
            Object key = parseKey(type, token);
            numbers.put(key, keys.size());
            keys.add(key);
        }
        Container main = new Container(map, -1);
        Container side = new Container(map, -1);
        StringBuilder printed = new StringBuilder();
        boolean first = true;
        int step = 0;
        for (String op : parts[2].split(" ")) {
            step++;
            if (op.startsWith("s+")) {
                side.add(keys.get(Integer.parseInt(op.substring(2))), step);
            } else if (op.startsWith("+")) {
                main.add(keys.get(Integer.parseInt(op.substring(1))), step);
            } else if (op.startsWith("-")) {
                main.remove(keys.get(Integer.parseInt(op.substring(1))));
            } else if (op.equals("a")) {
                main.addAll(side);
                side = new Container(map, -1);
            } else if (op.equals("c")) {
                main.clear();
            } else if (op.equals("n")) {
                main = new Container(map, -1);
            } else if (op.startsWith("N")) {
                main = new Container(map, Integer.parseInt(op.substring(1)));
            } else if (op.equals("C")) {
                main = new Container(main);
            } else if (op.equals("=")) {
                if (!first) {
                    printed.append('|');
                }
                first = false;
                StringBuilder order = new StringBuilder();
                for (Object key : main.keys()) {
                    if (order.length() > 0) {
                        order.append(',');
                    }
                    order.append(numbers.get(key));
                }
                printed.append(order);
            } else {
                throw new IllegalArgumentException("op " + op);
            }
        }
        return printed.toString();
    }

    // ---- Script building ----

    static String compose(char type, boolean map, List<String> keys, List<String> ops) {
        return type + (map ? " map" : " set") + ";" + String.join(" ", keys) + ";" + String.join(" ", ops);
    }

    static int spread(int hash) {
        return hash ^ (hash >>> 16);
    }

    static int hashOf(char type, String token) {
        return parseKey(type, token).hashCode();
    }

    // ---- Hand-picked scenarios ----

    static final class HandPicked {
        static void all(Vectors vectors) {
            pinnedExamples(vectors);
            sizing(vectors);
            putAllRelations(vectors);
            clearKeepsCapacity(vectors);
            crowdedSmallTables(vectors);
            trees(vectors);
            treeRemovals(vectors);
            treeSplits(vectors);
            stringTies(vectors);
            surrogateStrings(vectors);
        }

        /**
         * The tree scenarios over N keys (no compareTo, distinct hashes) and
         * C keys (compareTo deciding between equal hashes).
         */
        static void generic(Vectors vectors) {
            trees(vectors, 'N', "generic/N/");
            treeRemovals(vectors, 'N', "generic/N/");
            treeSplits(vectors, 'N', "generic/N/");
            crowdedSmallTables(vectors, 'N', "generic/N/");
            for (int fold : new int[] {0, 1, 2}) {
                String prefix = "generic/C" + fold + "/";
                trees(vectors, 'C', prefix);
                treeRemovals(vectors, 'C', prefix);
                treeSplits(vectors, 'C', prefix);
                crowdedSmallTables(vectors, 'C', prefix);
            }
            plainTies(vectors);
        }

        /** Equal hashes in plain slots, fewer than nine keys a slot. */
        static void plainTies(Vectors vectors) {
            for (boolean map : new boolean[] {true, false}) {
                List<String> keys = new ArrayList<>();
                for (int index = 0; index < 24; index++) {
                    keys.add((index % 3) * 16 + "." + (23 - index));
                }
                List<String> ops = new ArrayList<>();
                for (int index = 0; index < keys.size(); index++) {
                    ops.add("+" + index);
                    ops.add("=");
                }
                for (int index = 0; index < keys.size(); index += 4) {
                    ops.add("-" + index);
                    ops.add("=");
                }
                ops.add("C");
                ops.add("=");
                run(vectors, "generic/plain-ties/" + (map ? "map" : "set"), compose('C', map, keys, ops));
            }
        }

        /**
         * Re-expresses integer tokens as keys of `type` with related hashes:
         * I and N as they are; C as HASH.ID, where the prefix "generic/C1/"
         * or "generic/C2/" folds the bits above the low eight so that 2 or 4
         * keys share each hash ("generic/C0/" keeps the hashes).
         */
        static List<String> typed(char type, String prefix, List<String> tokens) {
            if (type != 'C') {
                return tokens;
            }
            int fold = prefix.endsWith("C0/") ? 1 : prefix.endsWith("C1/") ? 2 : 4;
            List<String> keys = new ArrayList<>();
            for (int index = 0; index < tokens.size(); index++) {
                int hash = Integer.parseInt(tokens.get(index));
                int folded = (hash & ~255) / fold & ~255 | (hash & 255);
                keys.add(folded + "." + ((index * 37) % 101));
            }
            return keys;
        }

        static List<String> range(String prefix, int count) {
            List<String> keys = new ArrayList<>();
            for (int index = 0; index < count; index++) {
                keys.add(prefix + index);
            }
            return keys;
        }

        static List<String> putAll(int count) {
            List<String> ops = new ArrayList<>();
            for (int index = 0; index < count; index++) {
                ops.add("+" + index);
            }
            return ops;
        }

        static void pinnedExamples(Vectors vectors) {
            List<String> keys = List.of("width", "height", "duration", "framerate", "a", "b");
            List<String> ops = putAll(keys.size());
            ops.add("=");
            run(vectors, "pinned/amf-six-keys", compose('S', true, keys, ops));
            List<String> growing = range("key", 30);
            List<String> growOps = new ArrayList<>();
            for (int index = 0; index < 30; index++) {
                growOps.add("+" + index);
                growOps.add("=");
            }
            run(vectors, "pinned/doubling-at-13-and-25", compose('S', false, growing, growOps));
        }

        /** Copies and presized tables of every size up to 100. */
        static void sizing(Vectors vectors) {
            for (boolean map : new boolean[] {true, false}) {
                String kind = map ? "map" : "set";
                for (int size = 0; size <= 100; size++) {
                    List<String> ops = putAll(size);
                    ops.add("C");
                    ops.add("=");
                    for (int extra = 0; extra < 3; extra++) {
                        ops.add("+" + (size + extra));
                        ops.add("=");
                    }
                    List<String> all = range("n", size + 3);
                    run(vectors, "sizing/copy-" + kind + "/" + size, compose('S', map, all, ops));
                }
                for (int capacity : new int[] {0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 250, 256, 1000}) {
                    List<String> ops = new ArrayList<>();
                    ops.add("N" + capacity);
                    for (int index = 0; index < 40; index++) {
                        ops.add("+" + index);
                        ops.add("=");
                    }
                    run(vectors, "sizing/presized-" + kind + "/" + capacity, compose('I', map, intKeys(40, 37), ops));
                }
            }
        }

        static List<String> intKeys(int count, int stride) {
            List<String> keys = new ArrayList<>();
            for (int index = 0; index < count; index++) {
                keys.add(Integer.toString(index * stride));
            }
            return keys;
        }

        /** putAll into fresh, presized and filled maps, of every size relation. */
        static void putAllRelations(Vectors vectors) {
            List<String> keys = intKeys(120, 13);
            for (boolean map : new boolean[] {true, false}) {
                String kind = map ? "map" : "set";
                for (int before : new int[] {-1, 0, 1, 5, 12, 13, 24, 40}) {
                    for (int sideSize : new int[] {1, 2, 3, 6, 7, 12, 13, 24, 25, 48, 49, 70}) {
                        for (String start : new String[] {"n", "N2", "N64"}) {
                            List<String> ops = new ArrayList<>();
                            ops.add(start);
                            if (before >= 0) {
                                for (int index = 0; index < before; index++) {
                                    ops.add("+" + index);
                                }
                                if (before == 0) {
                                    ops.add("+119");
                                    ops.add("-119");
                                }
                            }
                            for (int index = 0; index < sideSize; index++) {
                                ops.add("s+" + (40 + index));
                            }
                            ops.add("a");
                            ops.add("=");
                            ops.add("+118");
                            ops.add("=");
                            run(vectors, "put-all/" + kind + "/" + start + "/" + before + "/" + sideSize,
                                compose('I', map, keys, ops));
                        }
                    }
                }
            }
        }

        static void clearKeepsCapacity(Vectors vectors) {
            List<String> keys = intKeys(80, 7);
            List<String> ops = putAll(60);
            ops.add("c");
            ops.add("=");
            for (int index = 60; index < 80; index++) {
                ops.add("+" + index);
            }
            ops.add("=");
            run(vectors, "clear/keeps-capacity", compose('I', true, keys, ops));
        }

        /** Nine or more keys in one slot of tables smaller than 64. */
        static void crowdedSmallTables(Vectors vectors) {
            crowdedSmallTables(vectors, 'I', "");
        }

        static void crowdedSmallTables(Vectors vectors, char type, String prefix) {
            for (int capacity : new int[] {1, 2, 4, 8, 16, 32}) {
                List<String> keys = new ArrayList<>();
                for (int index = 0; index < 40; index++) {
                    keys.add(Integer.toString(5 + index * 128));
                }
                List<String> ops = new ArrayList<>();
                ops.add("N" + capacity);
                for (int index = 0; index < 40; index++) {
                    ops.add("+" + index);
                    ops.add("=");
                }
                run(vectors, prefix + "crowded/one-slot/" + capacity,
                    compose(type, true, typed(type, prefix, keys), ops));
            }
        }

        /** Keys colliding in the low `bits` bits, inserted in a given order. */
        static List<String> colliding(int residue, int bits, int count) {
            List<String> keys = new ArrayList<>();
            for (int index = 0; index < count; index++) {
                keys.add(Integer.toString(residue + (index << bits)));
            }
            return keys;
        }

        static void trees(Vectors vectors) {
            trees(vectors, 'I', "");
        }

        static void trees(Vectors vectors, char type, String prefix) {
            for (int count : new int[] {9, 10, 12, 16, 25, 40, 70}) {
                for (String order : new String[] {"ascending", "descending", "shuffled"}) {
                    List<String> keys = colliding(3, 8, count);
                    List<Integer> sequence = new ArrayList<>();
                    for (int index = 0; index < count; index++) {
                        sequence.add(index);
                    }
                    if (order.equals("descending")) {
                        java.util.Collections.reverse(sequence);
                    } else if (order.equals("shuffled")) {
                        java.util.Collections.shuffle(sequence, new java.util.Random(count));
                    }
                    for (int capacity : new int[] {64, 128, 256}) {
                        List<String> ops = new ArrayList<>();
                        ops.add("N" + capacity);
                        for (int index : sequence) {
                            ops.add("+" + index);
                            ops.add("=");
                        }
                        run(vectors, prefix + "tree/" + order + "/" + count + "/" + capacity,
                            compose(type, true, typed(type, prefix, keys), ops));
                    }
                }
            }
        }

        static void treeRemovals(Vectors vectors) {
            treeRemovals(vectors, 'I', "");
        }

        static void treeRemovals(Vectors vectors, char type, String prefix) {
            for (int count : new int[] {9, 10, 11, 14, 20, 33}) {
                List<String> keys = colliding(7, 8, count);
                for (int victim = 0; victim < count; victim++) {
                    List<String> ops = new ArrayList<>();
                    ops.add("N64");
                    for (int index = 0; index < count; index++) {
                        ops.add("+" + index);
                    }
                    ops.add("=");
                    ops.add("-" + victim);
                    ops.add("=");
                    for (int next = 0; next < count; next++) {
                        int other = (victim + 1 + next * 5) % count;
                        ops.add("-" + other);
                        ops.add("=");
                    }
                    run(vectors, prefix + "tree-remove/" + count + "/" + victim,
                        compose(type, true, typed(type, prefix, keys), ops));
                }
            }
        }

        /** Doublings that split a tree slot into halves of every size. */
        static void treeSplits(Vectors vectors) {
            treeSplits(vectors, 'I', "");
        }

        static void treeSplits(Vectors vectors, char type, String prefix) {
            for (int high = 0; high <= 12; high++) {
                for (int low : new int[] {0, 3, 6, 7, 9}) {
                    if (low + high < 9) {
                        continue;
                    }
                    List<String> keys = new ArrayList<>();
                    for (int index = 0; index < low; index++) {
                        keys.add(Integer.toString(9 + (index << 8)));
                    }
                    for (int index = 0; index < high; index++) {
                        keys.add(Integer.toString(9 + 64 + (index << 8)));
                    }
                    List<String> filler = new ArrayList<>();
                    for (int index = 0; index < 60; index++) {
                        filler.add(Integer.toString(100_000 + index * 3));
                    }
                    List<String> all = new ArrayList<>(keys);
                    all.addAll(filler);
                    List<String> ops = new ArrayList<>();
                    ops.add("N64");
                    for (int index = 0; index < keys.size(); index++) {
                        ops.add("+" + ((index * 7) % keys.size()));
                    }
                    ops.add("=");
                    for (int index = 0; index < filler.size(); index++) {
                        ops.add("+" + (keys.size() + index));
                        if (index % 10 == 9) {
                            ops.add("=");
                        }
                    }
                    ops.add("=");
                    run(vectors, prefix + "tree-split/" + low + "/" + high,
                        compose(type, true, typed(type, prefix, all), ops));
                }
            }
        }

        /** "Aa"/"BB" words: equal hashes, ordered by compareTo in trees. */
        static void stringTies(Vectors vectors) {
            for (int blocks = 2; blocks <= 6; blocks++) {
                List<String> words = new ArrayList<>();
                for (int mask = 0; mask < (1 << blocks); mask++) {
                    StringBuilder word = new StringBuilder();
                    for (int block = 0; block < blocks; block++) {
                        word.append((mask >> block & 1) == 0 ? "Aa" : "BB");
                    }
                    words.add(word.toString());
                }
                for (String start : new String[] {"n", "N64"}) {
                    List<String> ops = new ArrayList<>();
                    ops.add(start);
                    for (int index = 0; index < words.size(); index++) {
                        ops.add("+" + ((index * 5) % words.size()));
                    }
                    ops.add("=");
                    for (int index = 0; index < words.size(); index += 3) {
                        ops.add("-" + index);
                        ops.add("=");
                    }
                    run(vectors, "string-ties/" + blocks + "/" + start, compose('S', false, words, ops));
                }
            }
        }

        static void surrogateStrings(Vectors vectors) {
            List<String> keys = List.of(
                "a", "\ud800", "\udfff", "𝕊", "Ａ", "\ud800x", "x\udc00",
                "😀", "", "z\ud800\ud800", "Aa", "BB");
            List<String> ops = putAll(keys.size());
            ops.add("=");
            run(vectors, "surrogates/map", compose('S', true, keys, ops));
        }
    }

    // ---- Seeded random scenarios ----

    static final class Fuzz {
        static final String ALPHABET =
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:_.-";
        static final int[] CAPACITIES = {0, 1, 2, 3, 4, 8, 12, 16, 17, 32, 64, 100, 128, 250, 256, 1000};

        final SplittableRandom random;
        /** Strings by the low 8 bits of their mixed hash. */
        final List<List<String>> stringBuckets = new ArrayList<>();
        final List<String> stringPool = new ArrayList<>();

        Fuzz(SplittableRandom random) {
            this.random = random;
            for (int bucket = 0; bucket < 256; bucket++) {
                stringBuckets.add(new ArrayList<>());
            }
            HashSet<String> seen = new HashSet<>();
            while (stringPool.size() < 60_000) {
                String text = randomString();
                if (text.indexOf(' ') < 0 && text.indexOf(';') < 0 && seen.add(text)) {
                    stringPool.add(text);
                    stringBuckets.get(spread(text.hashCode()) & 255).add(text);
                }
            }
        }

        String randomString() {
            int shape = random.nextInt(20);
            if (shape < 3) {
                StringBuilder word = new StringBuilder();
                int blocks = 1 + random.nextInt(6);
                for (int block = 0; block < blocks; block++) {
                    word.append(random.nextBoolean() ? "Aa" : "BB");
                }
                if (random.nextInt(3) == 0) {
                    word.insert(0, ALPHABET.charAt(random.nextInt(ALPHABET.length())));
                }
                return word.toString();
            }
            int length = 1 + random.nextInt(shape < 10 ? 4 : 14);
            StringBuilder text = new StringBuilder();
            for (int index = 0; index < length; index++) {
                int kind = random.nextInt(40);
                if (kind == 0) {
                    text.append((char) random.nextInt(0xd800, 0xe000));
                } else if (kind == 1) {
                    text.appendCodePoint(random.nextInt(0x10000, 0x110000));
                } else if (kind == 2) {
                    text.append((char) random.nextInt(0x80, 0xd800));
                } else {
                    text.append(ALPHABET.charAt(random.nextInt(ALPHABET.length())));
                }
            }
            return text.toString();
        }

        String randomToken(char type) {
            switch (type) {
                case 'S':
                    return stringPool.get(random.nextInt(stringPool.size()));
                case 'L': {
                    int shape = random.nextInt(6);
                    if (shape == 0) {
                        return Long.toString(random.nextLong());
                    } else if (shape == 1) {
                        // Equal hashes: the two halves XOR to a small value.
                        long high = random.nextInt(1 << 20);
                        long low = high ^ random.nextInt(512);
                        return Long.toString((high << 32) | low);
                    } else if (shape == 2) {
                        return Long.toString(-random.nextInt(5000));
                    }
                    return Long.toString(random.nextInt(shape == 3 ? 300 : 200_000));
                }
                case 'N':
                case 'I': {
                    int shape = random.nextInt(4);
                    if (shape == 0) {
                        return Integer.toString(random.nextInt());
                    }
                    return Integer.toString(random.nextInt(shape == 1 ? 400 : 1 << 20) - (shape == 2 ? 1000 : 0));
                }
                case 'C': {
                    int shape = random.nextInt(4);
                    int hash = shape == 0 ? random.nextInt() : random.nextInt(48) << random.nextInt(14);
                    return hash + "." + random.nextInt(shape == 1 ? 4 : 1000);
                }
                default: {
                    long number = random.nextInt(random.nextBoolean() ? 400 : 100_000);
                    int generation = random.nextInt(10) == 0 ? random.nextInt(40) : random.nextInt(3);
                    return number + "." + generation;
                }
            }
        }

        /** A token whose mixed hash is `residue` modulo `modulus`. */
        String tokenIn(char type, int modulus, int residue) {
            if (type == 'S') {
                List<String> candidates = new ArrayList<>();
                for (int bucket = residue; bucket < 256; bucket += modulus) {
                    candidates.addAll(stringBuckets.get(bucket));
                }
                if (!candidates.isEmpty()) {
                    return candidates.get(random.nextInt(candidates.size()));
                }
            }
            for (int attempt = 0; attempt < 20 * modulus; attempt++) {
                String token = randomToken(type);
                if ((spread(hashOf(type, token)) & (modulus - 1)) == residue) {
                    return token;
                }
            }
            return randomToken(type);
        }

        List<String> pool(char type) {
            List<String> tokens = new ArrayList<>();
            HashSet<Object> seen = new HashSet<>();
            int strategy = random.nextInt(4);
            int hot = strategy == 0 ? 0 : 1 + random.nextInt(3);
            int modulus = new int[] {16, 64, 128, 256}[random.nextInt(4)];
            for (int slot = 0; slot < hot; slot++) {
                int residue = random.nextInt(modulus);
                int count = 6 + random.nextInt(random.nextInt(4) == 0 ? 80 : 25);
                for (int index = 0; index < count; index++) {
                    String token = tokenIn(type, modulus, residue);
                    if (seen.add(parseKey(type, token))) {
                        tokens.add(token);
                    }
                }
            }
            int others = random.nextInt(strategy == 0 ? 150 : 40);
            for (int index = 0; index < others; index++) {
                String token = randomToken(type);
                if (seen.add(parseKey(type, token))) {
                    tokens.add(token);
                }
            }
            if (tokens.isEmpty()) {
                tokens.add(randomToken(type));
            }
            // Shuffle so hot keys interleave with the others.
            for (int index = tokens.size() - 1; index > 0; index--) {
                int other = random.nextInt(index + 1);
                String swap = tokens.get(index);
                tokens.set(index, tokens.get(other));
                tokens.set(other, swap);
            }
            return tokens;
        }

        String script() {
            int typeChoice = random.nextInt(20);
            char type = typeChoice < 8 ? 'S' : typeChoice < 13 ? 'L' : typeChoice < 16 ? 'I' : 'K';
            return scriptFor(type);
        }

        String scriptFor(char type) {
            boolean map = random.nextInt(5) < 3;
            List<String> keys = pool(type);
            int size = keys.size();
            List<String> ops = new ArrayList<>();
            List<Integer> present = new ArrayList<>();
            List<Integer> side = new ArrayList<>();
            if (random.nextInt(4) == 0) {
                ops.add("N" + CAPACITIES[random.nextInt(CAPACITIES.length)]);
            }
            int count = 5 + random.nextInt(random.nextInt(3) == 0 ? 400 : 120);
            for (int step = 0; step < count; step++) {
                int roll = random.nextInt(1000);
                if (roll < 560) {
                    int key = random.nextInt(size);
                    ops.add("+" + key);
                    if (!present.contains(key)) {
                        present.add(key);
                    }
                } else if (roll < 780) {
                    int key = !present.isEmpty() && random.nextInt(5) > 0
                        ? present.get(random.nextInt(present.size()))
                        : random.nextInt(size);
                    ops.add("-" + key);
                    present.remove(Integer.valueOf(key));
                } else if (roll < 850) {
                    int key = random.nextInt(size);
                    ops.add("s+" + key);
                    if (!side.contains(key)) {
                        side.add(key);
                    }
                } else if (roll < 868) {
                    ops.add("a");
                    for (int key : side) {
                        if (!present.contains(key)) {
                            present.add(key);
                        }
                    }
                    side.clear();
                } else if (roll < 874) {
                    ops.add("c");
                    present.clear();
                } else if (roll < 880) {
                    if (random.nextBoolean()) {
                        ops.add("n");
                    } else {
                        ops.add("N" + CAPACITIES[random.nextInt(CAPACITIES.length)]);
                    }
                    present.clear();
                } else if (roll < 905) {
                    ops.add("C");
                } else if (roll < 925) {
                    ops.add("=");
                } else {
                    int key = random.nextInt(size);
                    ops.add("+" + key);
                    if (!present.contains(key)) {
                        present.add(key);
                    }
                }
            }
            ops.add("=");
            return compose(type, map, keys, ops);
        }
    }

    // ---- Copied unchanged from HarnessExampleProbe.java ----

    /**
     * Writes the harness TSV: `# key: value` metadata lines, one header line,
     * one row per case, and an `# end: COUNT` trailer the loader checks.
     */
    static final class Vectors implements AutoCloseable {
        static final String NULL = "\\N";

        interface Action {
            Object run() throws Throwable;
        }

        private final Writer out =
            new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.US_ASCII), 1 << 16);
        private long cases;
        private boolean headerWritten;

        Vectors(String probe) {
            metadata("probe", probe);
            metadata("java.version", System.getProperty("java.version"));
            metadata("java.vendor", System.getProperty("java.vendor"));
            metadata("java.runtime.version", System.getProperty("java.runtime.version"));
        }

        void metadata(String key, String value) {
            if (headerWritten) {
                throw new IllegalStateException("metadata after the first case");
            }
            write("# " + key + ": " + escape(value) + "\n");
        }

        /** Runs one case; `input` is already in its column form (escaped or hex). */
        void run(String caseId, String input, Action action) {
            Object result;
            try {
                result = action.run();
            } catch (Throwable thrown) {
                String message = thrown.getMessage();
                row(caseId, input, NULL, thrown.getClass().getName(),
                    message == null ? NULL : escape(message));
                return;
            }
            row(caseId, input, result == null ? NULL : escape(String.valueOf(result)), NULL, NULL);
        }

        private void row(String caseId, String input, String result, String exception, String message) {
            if (!headerWritten) {
                write("case_id\tinput\tresult\texception_class\texception_message\n");
                headerWritten = true;
            }
            write(escape(caseId) + "\t" + input + "\t" + result + "\t" + exception + "\t" + message + "\n");
            cases++;
        }

        @Override
        public void close() throws IOException {
            write("# end: " + cases + "\n");
            out.flush();
        }

        private void write(String text) {
            try {
                out.write(text);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
        }

        /** Printable ASCII stays; `\\`, `\t`, `\n`, `\r`; every other UTF-16 unit is `\\uXXXX`. */
        static String escape(String text) {
            StringBuilder escaped = new StringBuilder(text.length());
            for (int index = 0; index < text.length(); index++) {
                char unit = text.charAt(index);
                switch (unit) {
                    case '\\' -> escaped.append("\\\\");
                    case '\t' -> escaped.append("\\t");
                    case '\n' -> escaped.append("\\n");
                    case '\r' -> escaped.append("\\r");
                    default -> {
                        if (unit >= 0x20 && unit < 0x7f) {
                            escaped.append(unit);
                        } else {
                            escaped.append(String.format("\\u%04X", (int) unit));
                        }
                    }
                }
            }
            return escaped.toString();
        }

        /** Lower-case hex, for byte-array inputs and results. */
        static String hex(byte[] bytes) {
            StringBuilder hex = new StringBuilder(bytes.length * 2);
            for (byte value : bytes) {
                hex.append(Character.forDigit((value >> 4) & 0xf, 16)).append(Character.forDigit(value & 0xf, 16));
            }
            return hex.toString();
        }
    }
}
