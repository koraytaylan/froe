"""The classpath-resolution family: class and resource names through oak-lucene's bundle class loader.

Every name reaches ClasspathResourceLoader the way an index definition can send it: as an
analyzer `class`, a payload `encoder`, a synonym `format` (findClass), and as stop words, elision
articles, a mapping and a hyphenation grammar (openResource). Names are hand-picked edge cases
plus a fixed-seed sample of the image's own JDK and bundle entries (the port's tables under
crates/froe/src/index/lucene/analysis/custom/data), each also mutated. The vectors must come from
the OSGi-running image: gen-osgi/README.md.
"""
import os
import random

from make_cases import Case, analyzer

DATA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "src", "index", "lucene",
                    "analysis", "custom", "data")
LUCENE = "org.apache.lucene.analysis."

CLASS_NAMES = [
    "java.lang.Object", "java.lang.String", "java.lang.Runnable", "java.lang.Override", "java.lang.Thread$State",
    "java.util.Map$Entry", "java.lang.Record", "java.sql.Driver", "java.awt.Color", "java.nosuch.X", "java.Object",
    "java", "java.lang.Object.", "java.lang.Object$", "java.lang.Object.class", "java.lang.String$1",
    "java.lang.Integer[]", "[Ljava.lang.String;", "[I", "[[I", "[V", "[Z", "[L;", "[Ljava.lang.String", "[",
    "[I;", "[Lint;", "[Lorg.example.X;", "[Ljava.nosuch.X;", "[Ljava.lang.String;x", "[Lorg/apache/X;",
    "[" * 255 + "I", "[" * 256 + "I", "[Lorg.apache.lucene.queryparser.xml.builders.DuplicateFilterBuilder;",
    "[Lsun.awt.X11.XWindow;", "int", "void", "sun.misc.Unsafe", "sun.misc.Nope", "sun.Foo", "sun",
    "sun.reflect.ReflectionFactory", "sun.reflect.Reflection", "sun.reflect.GeneratedMethodAccessor1",
    "sun.reflect.GeneratedFoo", "jdk.internal.reflect.Reflection", "jdk.internal.reflect.Nope",
    "jdk.internal.reflect", "jdk.internal.reflectx.Nope", "jdk.internal.misc.Unsafe", "jdk.internal.Nope",
    "com.sun.net.httpserver.HttpServer", "com.sun.tools.javac.Main", "com.sun.nope.X", "com.sun", "com.sun.Foo",
    "com.sun.org.apache.xerces.internal.parsers.SAXParser", "javax.crypto.Cipher", "javax.xml.parsers.SAXParserFactory",
    "javax.xml.parsers.SAXParserFactory$1", "javax.xml.parsers.NoSuch", "javax.xml.transform.Nope",
    "javax.management.ObjectName", "org.w3c.dom.Node", "org.xml.sax.Parser", "org.xml.sax.helpers.DefaultHandler",
    "org.osgi.framework.Bundle", "org.osgi.framework.FrameworkUtil", "org.osgi.framework.Nope",
    "org.osgi.framework.launch.Framework", "org.apache.felix.framework.Felix", "org.slf4j.Logger", "org.slf4j.Nope",
    "org.slf4j.impl.StaticLoggerBinder", "org.apache.commons.io.IOUtils", "org.apache.commons.io.NoSuch",
    "org.apache.commons.lang3.StringUtils", "org.apache.commons.lang3.concurrent.EventCountCircuitBreaker$StateStrategy",
    "org.apache.jackrabbit.oak.api.Type", "org.apache.jackrabbit.oak.api.Nope", "org.apache.tika.parser.Parser",
    "org.apache.jackrabbit.guava.common.cache.Cache", "javax.jcr.Node", "org.apache.lucene.sandbox.queries.SlowFuzzyQuery",
    "org.apache.lucene.queryparser.xml.builders.DuplicateFilterBuilder",
    "org.apache.lucene.queryparser.xml.builders.FuzzyLikeThisQueryBuilder", "sun.awt.X11.XWindow",
    "org.apache.lucene.store.NativePosixUtil", LUCENE + "core.SimpleAnalyzer", LUCENE + "core.simpleanalyzer",
    LUCENE + "core.SimpleAnalyzer$1", LUCENE + "Analyzer", LUCENE + "util.CharArraySet", "org.apache.lucene.util.Version",
    LUCENE + "payloads.FloatEncoder", LUCENE + "payloads.PayloadEncoder", LUCENE + "payloads.AbstractEncoder",
    LUCENE + "synonym.SolrSynonymParser", LUCENE + "synonym.WordnetSynonymParser", LUCENE + "synonym.SynonymMap$Parser",
    LUCENE + "synonym.SynonymMap$Builder", "org.apache.jackrabbit.oak.plugins.index.lucene.NodeStateAnalyzerFactory",
    "org.apache.jackrabbit.oak.plugins.index.lucene.spi.IndexFieldProvider",
    "org.apache.jackrabbit.oak.plugins.index.lucene.spi.Nope", "org.apache.jackrabbit.oak.cache.CacheStats",
    "org.example.NoSuchAnalyzer", "SimpleAnalyzer", "module-info", "", ".", "..", ".a", "a.", "a..b", ";", "a;b",
    "a[b", "$", "_", "-", "a b", " a", "a ", "1abc", "é", "org.example.é", "org.example.中",
    "org.example.\U0001d400", "\u0000", "a\u0000b", "x\u0000", "a\u0000.b", "java.lang.Object/", "java/lang.Object",
    "/java.lang.Object", "org/apache/lucene/analysis/core/SimpleAnalyzer", "a" * 300, "a" * 65535, "a" * 65536,
    "a." * 20000 + "b" * 30000, "é" * 32767, "é" * 32768, "中" * 21845, "中" * 21846,
    "\U0001d400" * 10922, "\U0001d400" * 10923, "org.x." + "a" * 70000, "[L" + "a" * 65534 + ";",
]

RESOURCE_NAMES = [
    "", "/", ".", "..", "./", "org", "org/", "org/apache/lucene", "org/apache/lucene/", "META-INF", "META-INF/",
    "META-INF/MANIFEST.MF", "META-INF/MANIFEST.MF/", "META-INF/maven/", "META-INF/versions/", "OSGI-INF/",
    "org/apache/lucene/analysis/snowball/english_stop.txt", "/org/apache/lucene/analysis/snowball/english_stop.txt",
    "//org/apache/lucene/analysis/snowball/english_stop.txt", "org//apache/lucene/analysis/snowball/english_stop.txt",
    "./org/apache/lucene/analysis/snowball/english_stop.txt",
    "org/apache/lucene/analysis/../analysis/snowball/english_stop.txt",
    "org/apache/lucene/analysis/snowball/English_stop.txt", "org/apache/lucene/analysis/snowball/english_stop.txt/",
    "org\\apache\\lucene\\analysis\\snowball\\english_stop.txt", "org/apache/lucene/analysis/snowball/english_stop.txt ",
    " org/apache/lucene/analysis/snowball/english_stop.txt", "org/apache/lucene/analysis/snowball/english%5Fstop.txt",
    "org/apache/lucene/analysis/core/SimpleAnalyzer.class",
    "org/apache/jackrabbit/oak/plugins/index/lucene/tika-config.xml",
    "org/apache/lucene/analysis/compound/hyphenation/hyphenation.dtd", "org/apache/lucene/queryparser/xml/LuceneCoreQuery.dtd",
    "java/lang/Object.class", "/java/lang/Object.class", "//java/lang/Object.class", "java/lang/", "java/lang", "java/",
    "java", "java/sql/Driver.class", "java/nosuch/x.txt", "java/lang/uniName.dat", "java/lang/Object.class/",
    "sun/misc/Unsafe.class", "/sun/misc/Unsafe.class", "sun/misc/Signal.class", "sun/misc/", "sun/", "sun",
    "sun/net/www/content-types.properties", "sun/text/resources/WordBreakIteratorData",
    "com/sun/net/httpserver/HttpServer.class", "com/sun/tools/javac/Main.class", "com/sun/jndi/ldap/jndiprovider.properties",
    "com/sun/java/swing/plaf/gtk/resources/metacity/SwingFallbackTheme/metacity-1/metacity-theme-1.xml",
    "jdk/internal/misc/Unsafe.class", "jdk/internal/reflect/Reflection.class", "jdk/internal/reflect/",
    "javax/xml/parsers/SAXParserFactory.class", "/javax/xml/parsers/SAXParserFactory.class", "javax/xml/parsers/",
    "javax/xml/parsers/nosuch.txt", "javax/crypto/Cipher.class", "javax/management/", "org/xml/sax/Parser.class",
    "org/w3c/dom/Node.class", "org/w3c/dom/", "org/osgi/framework/Bundle.class", "/org/osgi/framework/Bundle.class",
    "org/osgi/framework/", "org/osgi/framework", "org/osgi/", "org/osgi/framework/launch/", "org/slf4j/Logger.class",
    "/org/slf4j/Logger.class", "org/slf4j/", "org/slf4j/Logger.class/", "org/apache/commons/io/IOUtils.class",
    "org/apache/commons/io/", "org/apache/commons/io/nosuch.txt", "org/apache/tika/mime/tika-mimetypes.xml",
    "org/apache/tika/mime/", "org/apache/jackrabbit/oak/plugins/blob/blobstore.properties",
    "org/apache/jackrabbit/oak/api/Type.class", "org/apache/jackrabbit/oak/api/",
    "org/apache/jackrabbit/oak/plugins/index/lucene/spi/", "org/apache/felix/framework/Felix.class",
    "org/apache/lucene/sandbox/queries/x.txt", "javax/jcr/Node.class", "module-info.class", "Object.class",
    "nosuch.txt", "é.txt", "a b.txt", "%20.txt", "a\u0000b", "org/apache/lucene/analysis/snowball/english_stop.txt\u0000",
    "org/apache/lucene/analysis/snowball/english_stop.txt#x", "org/apache/lucene/analysis/snowball/english_stop.txt?x",
]


def data_names():
    """The class and resource names of the port's tables, by source."""
    jdk_classes = []
    directory = ""
    for line in open(os.path.join(DATA, "jdk", "osgi-classes.txt"), encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("#"):
            continue
        if line.startswith("@"):
            directory = line.split(" ", 1)[1]
        else:
            jdk_classes.append(directory + line.split(" ")[0])
    bundle_entries = {}
    source = None
    for line in open(os.path.join(DATA, "osgi", "bundles.txt"), encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith(("#", "wire ")):
            continue
        if line.startswith("source "):
            source = line.split(" ")[1]
            bundle_entries[source] = []
        elif line.startswith("@ "):
            directory = line[2:]
        else:
            bundle_entries[source].append(directory + line.split(" ")[0])
    return jdk_classes, bundle_entries


def mutate(name, rng):
    """A near miss: a case flip, a dropped or doubled character, a suffix."""
    choice = rng.randrange(5)
    at = rng.randrange(len(name)) if name else 0
    if choice == 0:
        return name[:at] + name[at:at + 1].swapcase() + name[at + 1:]
    if choice == 1:
        return name[:at] + name[at + 1:]
    if choice == 2:
        return name[:at] + name[at:at + 1] * 2 + name[at + 1:]
    if choice == 3:
        return name + rng.choice(["x", "$1", ".", "/", "1"])
    return rng.choice(["", "x."]) + name


def sampled_names(seed):
    rng = random.Random(seed)
    jdk_classes, bundle_entries = data_names()
    classes = rng.sample(jdk_classes, 120)
    resources = [name + ".class" for name in rng.sample(jdk_classes, 60)]
    for source in sorted(bundle_entries):
        entries = bundle_entries[source]
        picked = rng.sample(entries, min(len(entries), 25 if source == "115" else 6))
        resources += picked
        classes += [entry[:-6].replace("/", ".") for entry in picked if entry.endswith(".class")]
    classes += [mutate(name, rng) for name in classes[:80]]
    resources += [mutate(name, rng) for name in resources[:80]]
    return classes, resources


def failing_initialisers():
    """The classes marked ` u`: their static initialisers fail, so what forName throws depends on history."""
    names = set()
    for table in (os.path.join(DATA, "jdk", "osgi-classes.txt"), os.path.join(DATA, "osgi", "bundles.txt")):
        directory = ""
        for line in open(table, encoding="utf-8"):
            line = line.rstrip("\n")
            if line.startswith("@"):
                directory = line.split(" ", 1)[1]
            elif line.endswith(" u"):
                names.add((directory + line.split(" ")[0]).replace(".class", "").replace("/", "."))
    return names


def marked(case, name):
    return case.unsupported() if name in FAILING else case


def class_cases(names, prefix):
    cases = []
    for index, name in enumerate(names):
        cases.append(marked(Case("%s-class-%d" % (prefix, index)).prop(".", "class", name).inputs(["x"]), name))
    return cases


def resource_cases(names, prefix):
    cases = []
    for index, name in enumerate(names):
        if "," in name:
            continue
        cases.append(analyzer("%s-stop-%d" % (prefix, index), "whitespace", filters=[("Stop", {"words": name}, {})],
                              inputs=["the a and de la x"]))
    return cases


def family_classpath_resolution():
    sampled_classes, sampled_resources = sampled_names(20261209)
    cases = class_cases(CLASS_NAMES, "named") + class_cases(sampled_classes, "sampled")
    for index, name in enumerate(CLASS_NAMES[:120] + sampled_classes[:40]):
        cases.append(marked(analyzer("encoder-%d" % index, "whitespace",
                                     filters=[("DelimitedPayload", {"encoder": name}, {})], inputs=["a|1"]), name))
        cases.append(marked(analyzer("format-%d" % index, "whitespace",
                                     filters=[("Synonym", {"synonyms": "s.txt", "format": name}, {"s.txt": "a => b\n"})],
                                     inputs=["a"]), name))
    cases += resource_cases(RESOURCE_NAMES, "named") + resource_cases(sampled_resources, "sampled")
    for index, name in enumerate(RESOURCE_NAMES[:60]):
        if "," in name:
            continue
        cases.append(analyzer("snowball-%d" % index, "whitespace",
                              filters=[("Stop", {"words": name, "format": "snowball"}, {})], inputs=["the a x"]))
        cases.append(analyzer("elision-%d" % index, "whitespace", filters=[("Elision", {"articles": name}, {})],
                              inputs=["l'avion qu'il x"]))
        cases.append(analyzer("mapping-%d" % index, "keyword", char_filters=[("Mapping", {"mapping": name}, {})],
                              inputs=["abc"]))
    return cases


FAILING = failing_initialisers()

FAMILIES = {"classpath-resolution": family_classpath_resolution}
