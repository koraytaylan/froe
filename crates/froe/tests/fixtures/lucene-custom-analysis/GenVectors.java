import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

import org.apache.jackrabbit.oak.api.Type;
import org.apache.jackrabbit.oak.plugins.memory.ArrayBasedBlob;
import org.apache.jackrabbit.oak.plugins.memory.EmptyNodeState;
import org.apache.jackrabbit.oak.spi.state.NodeBuilder;
import org.apache.jackrabbit.oak.spi.state.NodeState;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.miscellaneous.PerFieldAnalyzerWrapper;
import org.apache.lucene.analysis.tokenattributes.*;
import org.apache.lucene.util.BytesRef;
import org.apache.lucene.util.Version;

/**
 * Runs analyzer definitions through Oak 1.90's own NodeStateAnalyzerFactory
 * and prints every token stream they produce.
 *
 * Usage: java GenVectors cases.txt > vectors.txt
 *
 * Input, one directive per line, tab-separated, strings escaped (\\ \t \n \r \\uXXXX):
 *   case <id>
 *   node <path>                              create a child (in this order)
 *   prop <path> <name> <type> <value>        String Long Double Boolean Name Binary(hex) Strings(values joined by \u0001)
 *   data <path> <hex>                        a resource node: <path>/jcr:content/@jcr:data, binary
 *   field <name>                             following inputs go to this field (default "f")
 *   input <value>
 *   end
 * Paths are relative to the analyzer node; "." is the node itself.
 * Every node that has children gets a :childOrder in creation order.
 */
public class GenVectors {
    static PrintStream target;
    static String esc(CharSequence s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\') b.append("\\\\");
            else if (c == '\t') b.append("\\t");
            else if (c == '\n') b.append("\\n");
            else if (c == '\r') b.append("\\r");
            else if (c < 0x20 || c >= 0x7f) b.append(String.format("\\u%04x", (int) c));
            else b.append(c);
        }
        return b.toString();
    }

    static String unesc(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c != '\\') { b.append(c); continue; }
            char n = s.charAt(++i);
            switch (n) {
                case '\\': b.append('\\'); break;
                case 't': b.append('\t'); break;
                case 'n': b.append('\n'); break;
                case 'r': b.append('\r'); break;
                case 'u': b.append((char) Integer.parseInt(s.substring(i + 1, i + 5), 16)); i += 4; break;
                default: throw new IllegalArgumentException("bad escape " + n);
            }
        }
        return b.toString();
    }

    static byte[] hex(String s) {
        byte[] out = new byte[s.length() / 2];
        for (int i = 0; i < out.length; i++) out[i] = (byte) Integer.parseInt(s.substring(2 * i, 2 * i + 2), 16);
        return out;
    }

    static String chain(Throwable t) {
        StringBuilder b = new StringBuilder();
        Set<Throwable> seen = Collections.newSetFromMap(new IdentityHashMap<>());
        while (t != null && seen.add(t)) {
            if (b.length() > 0) b.append(" | ");
            b.append(t.getClass().getName());
            if (t.getMessage() != null) b.append(": ").append(t.getMessage());
            t = t.getCause();
        }
        return esc(b);
    }

    static final class Def {
        final LinkedHashMap<String, List<String>> children = new LinkedHashMap<>();
        final NodeBuilder root = EmptyNodeState.EMPTY_NODE.builder();
        Def() { children.put(".", new ArrayList<>()); }

        NodeBuilder at(String path) {
            NodeBuilder b = root;
            if (path.equals(".")) return b;
            String parent = ".";
            for (String part : path.split("/")) {
                List<String> names = children.computeIfAbsent(parent, k -> new ArrayList<>());
                if (!names.contains(part)) names.add(part);
                b = b.child(part);
                parent = parent.equals(".") ? part : parent + "/" + part;
            }
            return b;
        }

        NodeState build() {
            for (Map.Entry<String, List<String>> e : children.entrySet()) {
                if (e.getValue().isEmpty()) continue;
                at(e.getKey()).setProperty(":childOrder", e.getValue(), Type.NAMES);
            }
            return root.getNodeState();
        }
    }

    static void prop(NodeBuilder b, String name, String type, String value) {
        switch (type) {
            case "String": b.setProperty(name, value, Type.STRING); break;
            case "Long": b.setProperty(name, Long.parseLong(value), Type.LONG); break;
            case "Double": b.setProperty(name, Double.parseDouble(value), Type.DOUBLE); break;
            case "Boolean": b.setProperty(name, Boolean.parseBoolean(value), Type.BOOLEAN); break;
            case "Name": b.setProperty(name, value, Type.NAME); break;
            case "Binary": b.setProperty(name, new ArrayBasedBlob(hex(value)), Type.BINARY); break;
            case "Strings": b.setProperty(name, Arrays.asList(value.split("\u0001")), Type.STRINGS); break;
            default: throw new IllegalArgumentException("type " + type);
        }
    }

    public static void main(String[] args) throws Exception {
        Class<?> factoryClass = Class.forName("org.apache.jackrabbit.oak.plugins.index.lucene.NodeStateAnalyzerFactory");
        Constructor<?> ctor = factoryClass.getDeclaredConstructor(Version.class);
        ctor.setAccessible(true);
        Method create = factoryClass.getDeclaredMethod("createInstance", NodeState.class);
        create.setAccessible(true);

        PrintStream out = target != null ? target : new PrintStream(new FileOutputStream(FileDescriptor.out), true, "UTF-8");
        List<String> lines = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
        String id = null;
        Def def = null;
        List<String[]> inputs = new ArrayList<>();
        String field = "f";
        for (String line : lines) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] f = line.split("\t", -1);
            switch (f[0]) {
                case "case": id = f[1]; def = new Def(); inputs.clear(); field = "f"; break;
                case "node": def.at(f[1]); break;
                case "prop": prop(def.at(f[1]), unesc(f[2]), f[3], unesc(f[4])); break;
                case "data": def.at(f[1]).child("jcr:content").setProperty("jcr:data", new ArrayBasedBlob(hex(f[2])), Type.BINARY); break;
                case "field": field = unesc(f[1]); break;
                case "expect": break;
                case "input": inputs.add(new String[] {field, unesc(f[1])}); break;
                case "end": {
                    out.println("case\t" + id);
                    Analyzer analyzer;
                    try {
                        Object factory = ctor.newInstance(Version.LUCENE_47);
                        analyzer = (Analyzer) create.invoke(factory, def.build());
                    } catch (InvocationTargetException e) {
                        out.println("error\t" + chain(e.getCause()));
                        out.println("end");
                        break;
                    }
                    Analyzer wrapped = new PerFieldAnalyzerWrapper(analyzer);
                    for (String[] in : inputs) {
                        out.println("input\t" + esc(in[0]) + "\t" + esc(in[1]));
                        run(wrapped, in[0], in[1], out);
                    }
                    out.println("end");
                    break;
                }
                default: throw new IllegalArgumentException(line);
            }
        }
    }

    static void run(Analyzer analyzer, String field, String text, PrintStream out) {
        TokenStream ts = null;
        try {
            ts = analyzer.tokenStream(field, text);
            CharTermAttribute term = ts.addAttribute(CharTermAttribute.class);
            PositionIncrementAttribute inc = ts.addAttribute(PositionIncrementAttribute.class);
            PositionLengthAttribute len = ts.addAttribute(PositionLengthAttribute.class);
            OffsetAttribute off = ts.addAttribute(OffsetAttribute.class);
            TypeAttribute type = ts.addAttribute(TypeAttribute.class);
            FlagsAttribute flags = ts.addAttribute(FlagsAttribute.class);
            KeywordAttribute keyword = ts.addAttribute(KeywordAttribute.class);
            PayloadAttribute payload = ts.addAttribute(PayloadAttribute.class);
            ts.reset();
            int count = 0;
            while (ts.incrementToken()) {
                if (++count > 200000) throw new IllegalStateException("too many tokens");
                BytesRef p = payload.getPayload();
                String ph = "-";
                if (p != null) {
                    StringBuilder b = new StringBuilder("p");
                    for (int i = p.offset; i < p.offset + p.length; i++) b.append(String.format("%02x", p.bytes[i] & 0xff));
                    ph = b.toString();
                }
                out.println("tok\t" + esc(term) + "\t" + inc.getPositionIncrement() + "\t" + len.getPositionLength() + "\t"
                    + off.startOffset() + "\t" + off.endOffset() + "\t" + esc(type.type()) + "\t" + flags.getFlags() + "\t"
                    + (keyword.isKeyword() ? 1 : 0) + "\t" + ph);
            }
            ts.end();
            out.println("endstate\t" + off.startOffset() + "\t" + off.endOffset() + "\t" + inc.getPositionIncrement());
        } catch (Throwable e) {
            out.println("fail\t" + chain(e));
        } finally {
            if (ts != null) {
                try { ts.close(); } catch (Throwable e) { out.println("closefail\t" + chain(e)); }
            }
        }
    }
}
