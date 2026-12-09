<%@page session="false" import="java.util.*,java.io.*,java.nio.file.*,java.lang.reflect.*"%><%!
/*
 * Runs the image's Tika inside the running Sling (OSGi) exactly as oak-search
 * 1.90.0 FulltextBinaryTextExtractor.createDefaultParser builds it: the
 * Tika classes as the oak bundle holding FulltextIndexEditorContext wires
 * them, Oak's own tika-config.xml read from that bundle, the context class
 * loader set to that bundle's while the configuration and AutoDetectParser
 * are built. Then, per input, parse with a fresh ParseContext into a
 * WriteOutContentHandler, with Content-Type (and Content-Encoding) set as
 * Oak sets them, and write <name>.expected as Extract.java does.
 *
 * Request parameters: dir (a directory inside the container), limit
 * (default -1), metadata=1 to append the metadata names and value counts.
 *
 * This variant (froe's misc parsers) parses each input as Oak does: the
 * bytes are stored as a binary property under /content/froemiscblobs (so
 * the segment store writes them as it writes any binary), and the parse
 * reads new CountingInputStream(new LazyInputStream(binary stream)), the
 * stream FulltextBinaryTextExtractor builds around blob::getNewStream
 * (JCR's Binary.getStream is the blob's getNewStream, a SegmentStream).
 * The node is removed after the parse.
 *
 * reuse=1 parses as FulltextBinaryTextExtractor.newBinary does for a
 * multi-valued binary property instead: every subdirectory of dir is one
 * property; ONE Metadata gets Content-Type (group.type) and, when present,
 * Content-Encoding (group.encoding) once, then each input of the directory
 * is parsed in name order with that same Metadata (a fresh handler and
 * ParseContext each), and its .expected (and .meta, the metadata after that
 * parse) written.
 */
static boolean isInput(String name) {
    return !(name.endsWith(".type") || name.endsWith(".encoding") || name.endsWith(".expected")
        || name.contains(".limit") || name.endsWith(".md") || name.endsWith(".java") || name.endsWith(".jsp")
        || name.endsWith(".meta"));
}

static String mediaType(Path sidecar, String name) throws Exception {
    if (Files.exists(sidecar)) return new String(Files.readAllBytes(sidecar), "UTF-8").trim();
    if (name.endsWith(".pdf")) return "application/pdf";
    if (name.endsWith(".rtf")) return "application/rtf";
    if (name.endsWith(".xml")) return "application/xml";
    throw new IllegalArgumentException("no media type for " + name);
}
%><%
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
int limit = request.getParameter("limit") == null ? -1 : Integer.parseInt(request.getParameter("limit"));
boolean withMetadata = "1".equals(request.getParameter("metadata"));
org.osgi.framework.Bundle self = org.osgi.framework.FrameworkUtil.getBundle(javax.jcr.Session.class);
org.osgi.framework.Bundle tikaBundle = null;
Class<?> context = null;
for (org.osgi.framework.Bundle bundle : self.getBundleContext().getBundles()) {
    if (!bundle.getSymbolicName().startsWith("org.apache.jackrabbit.oak-")) continue;
    try {
        context = bundle.loadClass("org.apache.jackrabbit.oak.plugins.index.search.spi.editor.FulltextIndexEditorContext");
        tikaBundle = bundle;
        break;
    } catch (ClassNotFoundException e) { }
}
ClassLoader previous = Thread.currentThread().getContextClassLoader();
Object parser;
Class<?> configClass = tikaBundle.loadClass("org.apache.tika.config.TikaConfig");
Class<?> contextClass = tikaBundle.loadClass("org.apache.tika.parser.ParseContext");
Class<?> metadataClass = tikaBundle.loadClass("org.apache.tika.metadata.Metadata");
Class<?> handlerClass = tikaBundle.loadClass("org.apache.tika.sax.WriteOutContentHandler");
Thread.currentThread().setContextClassLoader(context.getClassLoader());
try {
    InputStream configStream = context.getResource("tika-config.xml").openStream();
    Object tikaConfig = configClass.getConstructor(InputStream.class).newInstance(configStream);
    configStream.close();
    parser = tikaBundle.loadClass("org.apache.tika.parser.AutoDetectParser").getConstructor(configClass).newInstance(tikaConfig);
} finally {
    Thread.currentThread().setContextClassLoader(previous);
}
javax.jcr.Session jcr = ((org.apache.sling.api.SlingHttpServletRequest) request).getResourceResolver().adaptTo(javax.jcr.Session.class);
if (!jcr.getNode("/content").hasNode("froemiscblobs")) { jcr.getNode("/content").addNode("froemiscblobs", "sling:Folder"); jcr.save(); }
javax.jcr.Node blobs = jcr.getNode("/content/froemiscblobs");
Class<?> lazyClass = tikaBundle.loadClass("org.apache.jackrabbit.oak.commons.io.LazyInputStream");
Class<?> countingClass = tikaBundle.loadClass("org.apache.commons.io.input.CountingInputStream");
Method parse = parser.getClass().getMethod("parse", InputStream.class, org.xml.sax.ContentHandler.class, metadataClass, contextClass);
Method set = metadataClass.getMethod("set", String.class, String.class);
Method names = metadataClass.getMethod("names");
Method getValues = metadataClass.getMethod("getValues", String.class);
Method limitReached = handlerClass.getMethod("isWriteLimitReached", Throwable.class);
boolean reuse = "1".equals(request.getParameter("reuse"));
List<Path> inputs = new ArrayList<Path>();
try (java.util.stream.Stream<Path> files = Files.walk(Paths.get(request.getParameter("dir")))) {
    files.filter(Files::isRegularFile).filter(p -> isInput(p.getFileName().toString())).sorted().forEach(inputs::add);
}
int count = 0;
Path group = null;
Object metadata = null;
for (Path input : inputs) {
    String name = input.getFileName().toString();
    String stem = name.substring(0, name.lastIndexOf('.'));
    Path directory = input.getParent();
    if (!reuse) {
        metadata = metadataClass.getConstructor().newInstance();
        set.invoke(metadata, "Content-Type", mediaType(directory.resolve(stem + ".type"), name));
        Path encoding = directory.resolve(stem + ".encoding");
        if (Files.exists(encoding)) set.invoke(metadata, "Content-Encoding", new String(Files.readAllBytes(encoding), "UTF-8").trim());
    } else if (!directory.equals(group)) {
        group = directory;
        metadata = metadataClass.getConstructor().newInstance();
        set.invoke(metadata, "Content-Type", new String(Files.readAllBytes(directory.resolve("group.type")), "UTF-8").trim());
        Path encoding = directory.resolve("group.encoding");
        if (Files.exists(encoding)) set.invoke(metadata, "Content-Encoding", new String(Files.readAllBytes(encoding), "UTF-8").trim());
    }
    Object handler = handlerClass.getConstructor(int.class).newInstance(limit);
    String status = "OK";
    try {
        javax.jcr.Node node = blobs.addNode("v" + System.nanoTime(), "nt:unstructured");
        node.setProperty("data", jcr.getValueFactory().createBinary(new ByteArrayInputStream(Files.readAllBytes(input))));
        jcr.save();
        final javax.jcr.Binary binary = node.getProperty("data").getBinary();
        java.util.function.Supplier<InputStream> blob = () -> {
            try { return binary.getStream(); } catch (javax.jcr.RepositoryException e) { throw new RuntimeException(e); }
        };
        InputStream stream = (InputStream) countingClass.getConstructor(InputStream.class)
            .newInstance(lazyClass.getConstructor(java.util.function.Supplier.class).newInstance(blob));
        try {
            parse.invoke(parser, stream, handler, metadata, contextClass.getConstructor().newInstance());
        } finally {
            stream.close();
            binary.dispose();
            node.remove();
            jcr.save();
        }
    } catch (InvocationTargetException e) {
        Throwable t = e.getCause();
        status = (Boolean) limitReached.invoke(handler, t) ? "LIMIT" : "ERROR " + t.getClass().getName();
    }
    String text = handler.toString();
    StringBuilder result = new StringBuilder(status).append('\n');
    for (int i = 0; i < text.length(); i++) {
        result.append(String.format("%04x", (int) text.charAt(i)));
        if (i % 32 == 31) result.append('\n');
    }
    result.append('\n');
    Files.write(directory.resolve(stem + (limit == -1 ? ".expected" : ".limit" + limit)), result.toString().getBytes("US-ASCII"));
    if (withMetadata) {
        StringBuilder meta = new StringBuilder();
        for (String key : new TreeSet<String>(Arrays.asList((String[]) names.invoke(metadata)))) {
            meta.append(key).append('\t').append(((String[]) getValues.invoke(metadata, key)).length).append('\n');
        }
        Files.write(directory.resolve(stem + ".meta"), meta.toString().getBytes("UTF-8"));
    }
    count++;
}
out.println("parsed " + count);
%>
