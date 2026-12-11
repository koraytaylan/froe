<%@page session="false" import="javax.jcr.*,javax.jcr.query.*,java.util.*,java.lang.management.*,org.osgi.framework.*,org.apache.jackrabbit.oak.api.*,org.apache.jackrabbit.oak.spi.state.*,org.apache.jackrabbit.oak.spi.commit.*,org.apache.jackrabbit.oak.plugins.memory.*"%><%@taglib prefix="sling" uri="http://sling.apache.org/taglibs/sling/1.0"%><sling:defineObjects/><%!
/*
 * Plan 0013's oracle probe (crates/froe-cli/tests/interop/query/oracle.rs):
 * the facts of the image the query specifications cannot read from a
 * store, and the Oak and JDK behaviour that only Oak's own objects reach.
 * POST `section` and its parameters; every answer line is a tag and
 * tab-separated fields escaped as the query probe escapes them.
 */
static String esc(String text) {
    if (text == null) return "\\N";
    StringBuilder out = new StringBuilder(text.length() + 8);
    for (int i = 0; i < text.length(); i++) {
        char c = text.charAt(i);
        if (c == '\\') out.append("\\\\");
        else if (c == '\t') out.append("\\t");
        else if (c == '\n') out.append("\\n");
        else if (c == '\r') out.append("\\r");
        else if (c < 0x20 || c > 0x7e) out.append(String.format("\\u%04x", (int) c));
        else out.append(c);
    }
    return out.toString();
}
static String thrown(Throwable e) {
    return "threw\t" + esc(e.getClass().getName()) + "\t" + esc(e.getMessage());
}
static void line(JspWriter out, String... fields) throws Exception {
    out.print(String.join("\t", fields) + "\n");
}
static Bundle bundle(Bundle any, String name) {
    for (Bundle b : any.getBundleContext().getBundles()) if (name.equals(b.getSymbolicName())) return b;
    return null;
}
static NodeBuilder at(NodeBuilder root, String path) {
    NodeBuilder b = root;
    for (String name : path.split("/")) if (!name.isEmpty()) b = b.getChildNode(name);
    return b;
}
%><%
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
Session s = resourceResolver.adaptTo(Session.class);
String section = request.getParameter("section");
Bundle self = FrameworkUtil.getBundle(org.apache.sling.api.SlingHttpServletRequest.class);
if ("facts".equals(section)) {
    TimeZone.getDefault();
    for (String k : new String[] {"user.language", "user.country", "user.timezone", "file.encoding", "java.runtime.version", "java.vendor"}) {
        line(out, "property", k, esc(System.getProperty(k)));
    }
    line(out, "locale", esc(Locale.getDefault().toLanguageTag()));
    line(out, "timezone", esc(TimeZone.getDefault().getID()));
    com.sun.management.HotSpotDiagnosticMXBean hs = ManagementFactory.getPlatformMXBean(com.sun.management.HotSpotDiagnosticMXBean.class);
    for (String o : new String[] {"ThreadStackSize", "MaxHeapSize", "ShowCodeDetailsInExceptionMessages"}) {
        line(out, "vmoption", o, esc(hs.getVMOption(o).getValue()), esc(hs.getVMOption(o).getOrigin().toString()));
    }
    for (String a : ManagementFactory.getRuntimeMXBean().getInputArguments()) line(out, "argument", esc(a));
    Bundle lucene = bundle(self, "org.apache.jackrabbit.oak-lucene");
    line(out, "booleanClauseLimit", String.valueOf(lucene.loadClass("org.apache.lucene.search.BooleanQuery").getMethod("getMaxClauseCount").invoke(null)));
    for (String n : new String[] {"org.apache.commons.commons-collections4", "org.apache.jackrabbit.oak-core", "org.apache.jackrabbit.oak-lucene", "org.apache.jackrabbit.jackrabbit-jcr-commons"}) {
        Bundle b = bundle(self, n);
        line(out, "bundle", n, b == null ? "\\N" : b.getVersion().toString());
    }
    Bundle core = bundle(self, "org.apache.jackrabbit.oak-core");
    Bundle wired = FrameworkUtil.getBundle(core.loadClass("org.apache.commons.collections4.multimap.ArrayListValuedHashMap"));
    line(out, "wired", "ArrayListValuedHashMap", wired.getSymbolicName(), wired.getVersion().toString());
    for (double x : new double[] {2, 10, 0.5, 1.1, 3, 12584, 30000}) line(out, "log", Double.toString(x), Double.toHexString(Math.log(x)));
    for (int k : new int[] {1, 2, 10, 50, 100, 200}) line(out, "pow1.1", Integer.toString(k), Double.toHexString(Math.pow(1.1, k)));
} else if ("getlong".equals(section)) {
    // PropertyState.getValue(Type.LONG) of segment-backed properties.
    NodeStore ns = sling.getService(NodeStore.class);
    NodeBuilder root = ns.getRoot().builder();
    NodeBuilder n = root.child("froe-oracle-getlong");
    n.setProperty(PropertyStates.createProperty("multi", Arrays.asList("1", "2"), Type.STRINGS));
    n.setProperty(PropertyStates.createProperty("emptymulti", new ArrayList<String>(), Type.STRINGS));
    n.setProperty(PropertyStates.createProperty("string", "x", Type.STRING));
    n.setProperty(PropertyStates.createProperty("empty", "", Type.STRING));
    n.setProperty(new GenericPropertyState("date", "not-a-date", Type.DATE));
    n.setProperty(new GenericPropertyState("decimal", "12.7", Type.DECIMAL));
    n.setProperty(new GenericPropertyState("name", "a:b", Type.NAME));
    n.setProperty(PropertyStates.createProperty("double", Double.NaN, Type.DOUBLE));
    n.setProperty(PropertyStates.createProperty("boolean", Boolean.TRUE, Type.BOOLEAN));
    ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
    for (PropertyState ps : ns.getRoot().getChildNode("froe-oracle-getlong").getProperties()) {
        String r;
        try { r = "returned\t" + ps.getValue(Type.LONG); } catch (Throwable e) { r = thrown(e); }
        line(out, "getlong", esc(ps.getName()), r);
    }
    root = ns.getRoot().builder();
    root.getChildNode("froe-oracle-getlong").remove();
    ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
} else if ("remove".equals(section)) {
    // Removes a property of a (hidden) node, bypassing every editor.
    NodeStore ns = sling.getService(NodeStore.class);
    NodeBuilder root = ns.getRoot().builder();
    NodeBuilder b = at(root, request.getParameter("path"));
    boolean had = b.hasProperty(request.getParameter("name"));
    b.removeProperty(request.getParameter("name"));
    ns.merge(root, EmptyHook.INSTANCE, CommitInfo.EMPTY);
    line(out, "removed", Boolean.toString(had));
} else if ("xmlchar".equals(section)) {
    // Runs of (isNameStart | isName << 1) over the BMP: Jackrabbit's XMLChar.
    int previous = -1, start = 0;
    for (int c = 0; c <= 0x10000; c++) {
        int v = c == 0x10000 ? -2 : (org.apache.jackrabbit.util.XMLChar.isNameStart(c) ? 1 : 0) | (org.apache.jackrabbit.util.XMLChar.isName(c) ? 2 : 0);
        if (v != previous) {
            if (previous >= 0) line(out, "run", Integer.toHexString(start), Integer.toHexString(c - 1), Integer.toString(previous));
            previous = v;
            start = c;
        }
    }
} else if ("escape".equals(section)) {
    // EscapeQuerySyntaxImpl.escape(text, Locale.getDefault(), type).
    Bundle lucene = bundle(self, "org.apache.jackrabbit.oak-lucene");
    Class<?> impl = lucene.loadClass("org.apache.lucene.queryparser.flexible.standard.parser.EscapeQuerySyntaxImpl");
    Class<?> type = lucene.loadClass("org.apache.lucene.queryparser.flexible.core.parser.EscapeQuerySyntax$Type");
    java.lang.reflect.Method escape = impl.getMethod("escape", CharSequence.class, Locale.class, type);
    Object escaper = impl.getConstructor().newInstance();
    for (String input : request.getParameter("inputs").split("\n")) {
        String text = new String(Base64.getDecoder().decode(input), "UTF-8");
        for (Object t : type.getEnumConstants()) {
            String r;
            try { r = "returned\t" + esc(String.valueOf(escape.invoke(escaper, text, Locale.getDefault(), t))); }
            catch (java.lang.reflect.InvocationTargetException e) { r = thrown(e.getCause()); }
            line(out, "escape", esc(text), t.toString(), r);
        }
    }
} else if ("substring".equals(section)) {
    String text = "abc";
    for (int[] c : new int[][] {{0, 4}, {4, 5}, {2, 1}, {4, -1}, {-1, -1}}) {
        String r;
        try { r = "returned\t" + (c[1] == -1 ? text.substring(c[0]) : text.substring(c[0], c[1])); } catch (Throwable e) { r = thrown(e); }
        line(out, "substring", Integer.toString(c[0]), Integer.toString(c[1]), r);
    }
} else if ("rowvalue".equals(section)) {
    // Row.getValue(column) for columns the statement need not select.
    try {
        Query q = s.getWorkspace().getQueryManager().createQuery(request.getParameter("statement"), Query.JCR_SQL2);
        RowIterator it = q.execute().getRows();
        String[] columns = request.getParameter("columns").split("\n");
        while (it.hasNext()) {
            Row row = it.nextRow();
            for (String c : columns) {
                String r;
                try { Value v = row.getValue(c); r = "returned\t" + (v == null ? "\\N" : esc(v.getString())); } catch (Throwable e) { r = thrown(e); }
                line(out, "value", esc(row.getPath()), esc(c), r);
            }
        }
        line(out, "done");
    } catch (Throwable e) {
        line(out, thrown(e));
    }
}
%>
