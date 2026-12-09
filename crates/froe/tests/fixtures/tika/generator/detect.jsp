<%@page session="false" import="java.util.*,java.io.*,java.nio.file.*,java.lang.reflect.*"%><%
/*
 * The type RTFEmbObjHandler gives a \pict's bytes inside Oak's parse, as
 * extract.jsp's parser runs it: a ParseContext holding what
 * AutoDetectParser.parse puts there (Parser = Oak's AutoDetectParser, a
 * ParsingEmbeddedDocumentExtractor), then EmbeddedDocumentUtil.getExtension
 * on a Metadata holding Content-Length only (no resource name, the case
 * where RTFEmbObjHandler.extractObj asks). Prints, per dir/*.bin: the
 * detected Content-Type, the extension, and the leaf parser Oak's parser
 * maps that type to; then the detector EmbeddedDocumentUtil uses.
 */
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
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
Class<?> parserClass = configClass.getClassLoader().loadClass("org.apache.tika.parser.Parser");
Class<?> extractorClass = configClass.getClassLoader().loadClass("org.apache.tika.extractor.EmbeddedDocumentExtractor");
Class<?> parsingExtractorClass = configClass.getClassLoader().loadClass("org.apache.tika.extractor.ParsingEmbeddedDocumentExtractor");
Class<?> utilClass = configClass.getClassLoader().loadClass("org.apache.tika.extractor.EmbeddedDocumentUtil");
Class<?> tisClass = configClass.getClassLoader().loadClass("org.apache.tika.io.TikaInputStream");
Class<?> mediaTypeClass = configClass.getClassLoader().loadClass("org.apache.tika.mime.MediaType");
Thread.currentThread().setContextClassLoader(context.getClassLoader());
try {
    InputStream configStream = context.getResource("tika-config.xml").openStream();
    Object tikaConfig = configClass.getConstructor(InputStream.class).newInstance(configStream);
    configStream.close();
    parser = tikaBundle.loadClass("org.apache.tika.parser.AutoDetectParser").getConstructor(configClass).newInstance(tikaConfig);
} finally {
    Thread.currentThread().setContextClassLoader(previous);
}
Method set = metadataClass.getMethod("set", String.class, String.class);
Method get = metadataClass.getMethod("get", String.class);
Method contextSet = contextClass.getMethod("set", Class.class, Object.class);
Method getExtension = utilClass.getMethod("getExtension", tisClass, metadataClass);
Method tisGet = tisClass.getMethod("get", byte[].class);
Method getParsers = parser.getClass().getMethod("getParsers", contextClass);
Method parseType = mediaTypeClass.getMethod("parse", String.class);
List<Path> inputs = new ArrayList<Path>();
try (java.util.stream.Stream<Path> files = Files.list(Paths.get(request.getParameter("dir")))) {
    files.filter(p -> p.toString().endsWith(".bin")).sorted().forEach(inputs::add);
}
Object util = null;
for (Path input : inputs) {
    byte[] bytes = Files.readAllBytes(input);
    Object parseContext = contextClass.getConstructor().newInstance();
    contextSet.invoke(parseContext, parserClass, parser);
    contextSet.invoke(parseContext, extractorClass, parsingExtractorClass.getConstructor(contextClass).newInstance(parseContext));
    util = utilClass.getConstructor(contextClass).newInstance(parseContext);
    Object metadata = metadataClass.getConstructor().newInstance();
    set.invoke(metadata, "Content-Length", Integer.toString(bytes.length));
    String extension = (String) getExtension.invoke(util, tisGet.invoke(null, (Object) bytes), metadata);
    String type = (String) get.invoke(metadata, "Content-Type");
    Object leaf = parser;
    while (leaf != null && type != null) {
        Method inner;
        try {
            inner = leaf.getClass().getMethod("getParsers", contextClass);
        } catch (NoSuchMethodException e) {
            break;
        }
        leaf = ((Map<?, ?>) inner.invoke(leaf, parseContext)).get(parseType.invoke(null, type));
    }
    out.println(input.getFileName() + "\t" + type + "\t" + extension + "\t" + (leaf == null ? "-" : leaf.getClass().getName()));
}
if (util != null && request.getParameter("tree") != null) {
    Object detector = utilClass.getMethod("getDetector").invoke(util);
    Deque<Object[]> stack = new ArrayDeque<Object[]>();
    stack.push(new Object[] {detector, ""});
    while (!stack.isEmpty()) {
        Object[] top = stack.pop();
        out.println("detector " + top[1] + top[0].getClass().getName());
        try {
            List<?> children = (List<?>) top[0].getClass().getMethod("getDetectors").invoke(top[0]);
            for (int i = children.size() - 1; i >= 0; i--) stack.push(new Object[] {children.get(i), top[1] + "  "});
        } catch (NoSuchMethodException e) { }
    }
}
%>
