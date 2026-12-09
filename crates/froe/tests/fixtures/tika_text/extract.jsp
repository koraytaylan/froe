<%@page session="false" import="java.io.*,java.util.*,java.nio.charset.StandardCharsets,org.apache.jackrabbit.oak.api.*,org.apache.jackrabbit.oak.spi.state.*,org.apache.jackrabbit.oak.plugins.memory.*"%><%
// Runs oak-search 1.90.0's FulltextBinaryTextExtractor.newBinary (embedded in
// the oak-lucene bundle) over every case of /vectors/<cases>.tsv and writes
// /vectors/<cases>.out.tsv. Installed in the pinned Sling image as
// /apps/froetika/html.jsp; see README.md.
//
// Case line: id, jcr:mimeType (hex UTF-8, or ~ for none), jcr:encoding (hex
// UTF-8, or ~), tika/maxExtractLength (or - for none), property name,
// availability (R: the blob stream answers available() with what remains,
// as ByteArrayInputStream and a short segment value's stream do; Z: it
// answers 0, as a long segment value's SegmentStream does), and the
// values' bytes (base64, comma separated).
// Result line: id, "ok", the number of values, each value as base64 of its
// UTF-16BE code units -- or id, "throws", the exception.
response.setContentType("text/plain");
String name = request.getParameter("cases");
org.osgi.framework.Bundle lucene = null;
for (org.osgi.framework.Bundle b : org.osgi.framework.FrameworkUtil.getBundle(NodeState.class).getBundleContext().getBundles()) {
    if ("org.apache.jackrabbit.oak-lucene".equals(b.getSymbolicName())) lucene = b;
}
Class<?> extractorClass = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.search.spi.binary.FulltextBinaryTextExtractor");
Class<?> cacheClass = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.search.ExtractedTextCache");
Class<?> definitionClass = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.lucene.LuceneIndexDefinition");
Class<?> baseDefinition = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.search.IndexDefinition");
java.lang.reflect.Method newBinary = extractorClass.getMethod("newBinary", PropertyState.class, NodeState.class, String.class);
Map<String, Object> definitions = new HashMap<String, Object>();
BufferedReader in = new BufferedReader(new InputStreamReader(new FileInputStream("/vectors/" + name + ".tsv"), StandardCharsets.UTF_8));
Writer w = new OutputStreamWriter(new FileOutputStream("/vectors/" + name + ".out.tsv"), StandardCharsets.UTF_8);
String line;
int count = 0;
while ((line = in.readLine()) != null) {
    if (line.isEmpty()) continue;
    String[] f = line.split("\t", -1);
    String id = f[0], mime = f[1], encoding = f[2], limit = f[3], property = f[4], availability = f[5], data = f[6];
    Object definition = definitions.get(limit);
    if (definition == null) {
        NodeBuilder defn = EmptyNodeState.EMPTY_NODE.builder();
        defn.setProperty("jcr:primaryType", "oak:QueryIndexDefinition", Type.NAME);
        defn.setProperty("type", "lucene");
        if (!limit.equals("-")) defn.child("tika").setProperty("maxExtractLength", Long.parseLong(limit));
        definition = definitionClass.getConstructor(NodeState.class, NodeState.class, String.class)
            .newInstance(EmptyNodeState.EMPTY_NODE, defn.getNodeState(), "/oak:index/probe");
        definitions.put(limit, definition);
    }
    Object cache = cacheClass.getConstructor(long.class, long.class).newInstance(0L, 0L);
    Object extractor = extractorClass.getConstructor(cacheClass, baseDefinition, boolean.class).newInstance(cache, definition, false);
    NodeBuilder node = EmptyNodeState.EMPTY_NODE.builder();
    if (!mime.equals("~")) node.setProperty("jcr:mimeType", unhex(mime));
    if (!encoding.equals("~")) node.setProperty("jcr:encoding", unhex(encoding));
    List<Blob> blobs = new ArrayList<Blob>();
    for (String part : data.split(",", -1)) {
        byte[] bytes = java.util.Base64.getDecoder().decode(part);
        blobs.add(availability.equals("Z") ? new UnavailableBlob(bytes) : new ArrayBasedBlob(bytes));
    }
    PropertyState prop = PropertyStates.createProperty(property, blobs, Type.BINARIES);
    StringBuilder result = new StringBuilder(id);
    try {
        List<?> values = (List<?>) newBinary.invoke(extractor, prop, node.getNodeState(), "/probe/" + id);
        result.append("\tok\t").append(values.size());
        for (Object v : values) {
            String s = (String) v;
            result.append('\t');
            byte[] units = new byte[s.length() * 2];
            for (int i = 0; i < s.length(); i++) { units[2 * i] = (byte) (s.charAt(i) >> 8); units[2 * i + 1] = (byte) s.charAt(i); }
            result.append(java.util.Base64.getEncoder().encodeToString(units));
        }
    } catch (java.lang.reflect.InvocationTargetException e) {
        result.append("\tthrows\t").append(e.getCause().toString().replace('\t', ' ').replace('\n', ' '));
    }
    w.write(result.append('\n').toString());
    count++;
}
w.close();
in.close();
out.println("done " + count);
%><%!
static final class UnavailableBlob extends ArrayBasedBlob {
    private final byte[] bytes;
    UnavailableBlob(byte[] bytes) { super(bytes); this.bytes = bytes; }
    @Override public InputStream getNewStream() {
        return new ByteArrayInputStream(bytes) {
            @Override public synchronized int available() { return 0; }
        };
    }
}
static String unhex(String s) {
    byte[] b = new byte[s.length() / 2];
    for (int i = 0; i < b.length; i++) b[i] = (byte) Integer.parseInt(s.substring(2 * i, 2 * i + 2), 16);
    return new String(b, StandardCharsets.UTF_8);
}
%>
