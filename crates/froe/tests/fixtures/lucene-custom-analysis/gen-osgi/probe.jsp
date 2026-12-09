<%@page session="false" import="java.util.*,java.io.*,java.nio.file.*,java.lang.reflect.*,java.security.MessageDigest,org.osgi.framework.*,org.osgi.framework.wiring.*"%><%!
/*
 * Probes the oak-lucene bundle's class loader inside the running Sling
 * (Felix) exactly as Oak 1.90's NodeStateAnalyzerFactory uses it: a
 * ClasspathResourceLoader (oak-lucene's embedded Lucene class) over
 * NodeStateAnalyzerFactory.class.getClassLoader(), its openResource and
 * findClass called through reflection so the calling frame is the bundle's.
 *
 * mode=env   writes /w/env.txt: framework properties, bundles, oak-lucene's wires.
 * mode=probe reads /w/<in> (lines "R|C <hex UTF-16 name>") and writes /w/<out>.
 */
static String hex(String s) {
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < s.length(); i++) b.append(String.format("%04x", (int) s.charAt(i)));
    return b.toString();
}
static String unhex(String h) {
    StringBuilder b = new StringBuilder();
    for (int i = 0; i + 4 <= h.length(); i += 4) b.append((char) Integer.parseInt(h.substring(i, i + 4), 16));
    return b.toString();
}
static String esc(String s) {
    if (s == null) return "<null>";
    StringBuilder b = new StringBuilder();
    for (int i = 0; i < s.length(); i++) {
        char c = s.charAt(i);
        if (c == '\\') b.append("\\\\");
        else if (c < 0x20 || c > 0x7e) b.append(String.format("\\u%04x", (int) c));
        else b.append(c);
    }
    return b.toString();
}
static String chain(Throwable t) {
    StringBuilder b = new StringBuilder();
    for (Throwable c = t; c != null; c = c.getCause()) {
        if (b.length() > 0) b.append(" | ");
        b.append(c.getClass().getName()).append(": ").append(esc(c.getMessage()));
        if (c.getCause() == c) break;
    }
    return b.toString();
}
static Bundle oakLucene(Bundle self) {
    for (Bundle bundle : self.getBundleContext().getBundles()) {
        if ("org.apache.jackrabbit.oak-lucene".equals(bundle.getSymbolicName())) return bundle;
    }
    return null;
}
%><%
response.setContentType("text/plain");
response.setCharacterEncoding("UTF-8");
Bundle self = FrameworkUtil.getBundle(javax.jcr.Session.class);
BundleContext context = self.getBundleContext();
Bundle lucene = oakLucene(self);
String mode = request.getParameter("mode");
if ("env".equals(mode)) {
    StringBuilder b = new StringBuilder();
    for (String key : new String[] {"org.osgi.framework.bootdelegation", "org.osgi.framework.bundle.parent",
            "felix.bootdelegation.implicit", "org.osgi.framework.system.packages", "org.osgi.framework.system.packages.extra",
            "org.osgi.framework.version", "felix.version", "org.osgi.framework.vendor", "java.version", "java.vm.version",
            "java.home", "java.class.path", "user.dir", "felix.cache.rootdir", "org.osgi.framework.storage",
            "felix.extensions.disable", "felix.native.processor.alias.list", "org.osgi.framework.library.extensions"}) {
        b.append("prop ").append(key).append('=').append(esc(context.getProperty(key))).append('\n');
    }
    b.append("system-bundle ").append(context.getBundle(0)).append(' ').append(context.getBundle(0).getVersion()).append('\n');
    for (Bundle bundle : context.getBundles()) {
        b.append("bundle ").append(bundle.getBundleId()).append(' ').append(bundle.getSymbolicName()).append(' ')
            .append(bundle.getVersion()).append(' ').append(bundle.getState()).append(' ').append(esc(bundle.getLocation()))
            .append(' ').append(esc(bundle.getHeaders("").get("Fragment-Host"))).append('\n');
    }
    BundleWiring wiring = lucene.adapt(BundleWiring.class);
    for (BundleWire wire : wiring.getRequiredWires(null)) {
        b.append("wire ").append(wire.getCapability().getNamespace()).append(' ')
            .append(wire.getCapability().getAttributes().get(wire.getCapability().getNamespace())).append(' ')
            .append(wire.getCapability().getAttributes().get("version")).append(' ')
            .append(wire.getProvider().getBundle().getBundleId()).append(' ')
            .append(wire.getProvider().getBundle().getSymbolicName()).append('\n');
    }
    for (BundleRequirement requirement : wiring.getRequirements(null)) {
        b.append("requirement ").append(requirement.getNamespace()).append(' ').append(esc(String.valueOf(requirement.getDirectives()))).append('\n');
    }
    for (BundleWire wire : wiring.getProvidedWires(null)) {
        b.append("provided ").append(wire.getCapability().getNamespace()).append(' ')
            .append(wire.getCapability().getAttributes().get(wire.getCapability().getNamespace())).append(' ')
            .append(wire.getRequirer().getBundle().getBundleId()).append('\n');
    }
    ClassLoader loader = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.lucene.NodeStateAnalyzerFactory").getClassLoader();
    b.append("loader ").append(loader.getClass().getName()).append(' ').append(esc(String.valueOf(loader))).append('\n');
    for (ClassLoader l = loader.getParent(); l != null; l = l.getParent()) b.append("parent ").append(l.getClass().getName()).append(' ').append(esc(String.valueOf(l))).append('\n');
    b.append("parent-end\n");
    for (ClassLoader l = context.getBundle(0).getClass().getClassLoader(); l != null; l = l.getParent()) {
        b.append("framework-loader ").append(l.getClass().getName()).append(' ').append(esc(String.valueOf(l.getName()))).append('\n');
        if (l instanceof java.net.URLClassLoader) for (java.net.URL u : ((java.net.URLClassLoader) l).getURLs()) b.append("  url ").append(u).append('\n');
    }
    b.append("platform ").append(ClassLoader.getPlatformClassLoader()).append('\n');
    for (String n : new String[] {"org/osgi/framework/Bundle.class", "org/osgi/framework/", "org/xml/sax/Parser.class", "javax/xml/parsers/SAXParserFactory.class"}) {
        Enumeration<java.net.URL> all = context.getBundle(0).getClass().getClassLoader().getResources(n);
        while (all.hasMoreElements()) b.append("resources ").append(n).append(' ').append(all.nextElement()).append('\n');
    }
    Files.write(Paths.get("/w/env.txt"), b.toString().getBytes("UTF-8"));
    out.println("env done");
    return;
}
if ("gen".equals(mode)) {
    // GenVectorsAll, unchanged, in a loader whose parent is oak-lucene's bundle class loader: the
    // NodeStateAnalyzerFactory it reflects on is the bundle's, resolving through the bundle's wiring.
    ClassLoader bundleLoader = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.lucene.NodeStateAnalyzerFactory").getClassLoader();
    java.net.URLClassLoader generator = new java.net.URLClassLoader(new java.net.URL[] {new File("/w/gen/").toURI().toURL()}, bundleLoader);
    String[] stems = request.getParameter("stems").split(",");
    try {
        generator.loadClass("GenVectorsAll").getMethod("main", String[].class).invoke(null, (Object) stems);
        out.println("gen done " + stems.length);
    } catch (InvocationTargetException e) {
        out.println("gen failed " + chain(e.getCause()));
    }
    return;
}
if ("list".equals(mode)) {
    // The boot layer's modules (loader, open packages, entries) and the jars behind the class path and the providers.
    StringBuilder b = new StringBuilder();
    java.nio.file.FileSystem jrt = java.nio.file.FileSystems.getFileSystem(java.net.URI.create("jrt:/"));
    for (Module module : ModuleLayer.boot().modules()) {
        ClassLoader l = module.getClassLoader();
        b.append("module ").append(module.getName()).append(' ').append(l == null ? "boot" : l.getName()).append('\n');
        for (String p : module.getPackages()) {
            b.append("package ").append(module.getName()).append(' ').append(p).append(' ').append(module.isOpen(p) ? "open" : "closed").append('\n');
        }
        Path root = jrt.getPath("/modules/" + module.getName());
        try (java.util.stream.Stream<Path> files = Files.walk(root)) {
            for (Path f : (Iterable<Path>) files::iterator) {
                String rel = root.relativize(f).toString();
                if (rel.isEmpty()) continue;
                b.append("entry ").append(module.getName()).append(' ').append(Files.isDirectory(f) ? "d" : "f").append(' ')
                    .append(Files.isDirectory(f) ? 0 : Files.size(f)).append(' ').append(esc(rel)).append('\n');
            }
        }
    }
    for (String element : System.getProperty("java.class.path").split(":")) {
        List<File> jars = new ArrayList<File>();
        if (element.endsWith("/*")) {
            File[] listed = new File(element.substring(0, element.length() - 2)).listFiles();
            if (listed != null) { Arrays.sort(listed); for (File f : listed) if (f.getName().endsWith(".jar")) jars.add(f); }
        } else {
            jars.add(new File(element));
        }
        b.append("classpath ").append(esc(element)).append('\n');
        for (File jar : jars) {
            b.append("cpjar ").append(esc(jar.getPath())).append(' ').append(jar.isDirectory() ? "dir" : "jar").append('\n');
        }
    }
    Set<Long> providers = new TreeSet<Long>();
    for (BundleWire wire : lucene.adapt(BundleWiring.class).getRequiredWires("osgi.wiring.package")) providers.add(wire.getProvider().getBundle().getBundleId());
    providers.add(lucene.getBundleId());
    for (Long id : providers) {
        Bundle bundle = context.getBundle(id);
        b.append("provider ").append(id).append(' ').append(bundle.getSymbolicName()).append(' ').append(esc(bundle.getLocation()))
            .append(' ').append(esc(bundle.getHeaders("").get("Bundle-ClassPath"))).append('\n');
        BundleWiring w = bundle.adapt(BundleWiring.class);
        if (w != null) {
            for (BundleWire wire : w.getProvidedWires("osgi.wiring.host")) b.append("fragment ").append(id).append(' ').append(wire.getRequirer().getBundle().getBundleId()).append('\n');
        }
    }
    Files.write(Paths.get("/w/list.txt"), b.toString().getBytes("UTF-8"));
    out.println("list done");
    return;
}
ClassLoader loader = lucene.loadClass("org.apache.jackrabbit.oak.plugins.index.lucene.NodeStateAnalyzerFactory").getClassLoader();
Class<?> resourceLoaderClass = lucene.loadClass("org.apache.lucene.analysis.util.ClasspathResourceLoader");
Object resourceLoader = resourceLoaderClass.getConstructor(ClassLoader.class).newInstance(loader);
Method openResource = resourceLoaderClass.getMethod("openResource", String.class);
Method findClass = resourceLoaderClass.getMethod("findClass", String.class, Class.class);
Class<?>[] expected = {
    lucene.loadClass("org.apache.lucene.analysis.Analyzer"),
    lucene.loadClass("org.apache.lucene.analysis.payloads.PayloadEncoder"),
    lucene.loadClass("org.apache.lucene.analysis.synonym.SynonymMap$Parser"),
    Object.class,
};
List<String> lines = Files.readAllLines(Paths.get("/w/" + request.getParameter("in")));
StringBuilder b = new StringBuilder();
int count = 0;
for (String line : lines) {
    if (line.length() < 2) continue;
    String name = unhex(line.substring(2));
    b.append(line.charAt(0)).append(' ').append(line.substring(2)).append(' ');
    if (line.charAt(0) == 'R') {
        try {
            InputStream stream = (InputStream) openResource.invoke(resourceLoader, name);
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[65536];
            for (int n; (n = stream.read(buffer)) > 0; ) bytes.write(buffer, 0, n);
            stream.close();
            byte[] all = bytes.toByteArray();
            StringBuilder digest = new StringBuilder();
            for (byte x : MessageDigest.getInstance("SHA-256").digest(all)) digest.append(String.format("%02x", x & 0xff));
            java.net.URL url = loader.getResource(name);
            b.append("ok ").append(all.length).append(' ').append(digest).append(' ').append(esc(String.valueOf(url)));
        } catch (InvocationTargetException e) {
            b.append("ex ").append(chain(e.getCause()));
        } catch (Throwable t) {
            b.append("ex! ").append(chain(t));
        }
    } else {
        for (Class<?> want : expected) {
            try {
                Class<?> found = (Class<?>) findClass.invoke(resourceLoader, name, want);
                b.append("ok ").append(esc(found.toString())).append(" @").append(esc(String.valueOf(found.getClassLoader())));
            } catch (InvocationTargetException e) {
                b.append("ex ").append(chain(e.getCause()));
            } catch (Throwable t) {
                b.append("ex! ").append(chain(t));
            }
            b.append(" ;; ");
        }
    }
    b.append('\n');
    count++;
}
Files.write(Paths.get("/w/" + request.getParameter("out")), b.toString().getBytes("UTF-8"));
out.println("probed " + count);
%>
