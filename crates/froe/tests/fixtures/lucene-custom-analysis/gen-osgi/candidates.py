"""Lists every class and resource name the oak-lucene bundle loader could resolve, per source.

Writes sources.json: {source: {"entries": {name: size or -1 for dirs}, ...}} and the probe lists
all-classes.list / all-resources.list (kind, space, name).
"""
import json
import os
import zipfile

D = os.environ.get("OSGI_WORK", os.path.join(os.path.dirname(os.path.abspath(__file__)), "work"))
A = os.environ["SLING_ARTIFACTS"]
DELEGATED = ("java/", "sun/", "com/sun/", "jdk/internal/reflect/")


def jar_entries(path):
    with zipfile.ZipFile(path) as jar:
        return {info.filename: (-1 if info.filename.endswith("/") else info.file_size) for info in jar.infolist()}


def main():
    wires = {}
    for line in open(os.path.join(D, "wires.txt")):
        package, ident, name = line.split()
        wires[package] = (int(ident), name)
    providers = {}
    modules = {}
    module_packages = {}
    jdk_entries = {}
    for line in open(os.path.join(D, "w", "list.txt"), encoding="utf-8"):
        parts = line.rstrip("\n").split(" ", 5)
        if parts[0] == "provider":
            providers[int(parts[1])] = (parts[2], parts[3].replace("reference:file:/opt/sling/artifacts", A))
        elif parts[0] == "module":
            modules[parts[1]] = parts[2]
        elif parts[0] == "package":
            module_packages.setdefault(parts[1], {})[parts[2]] = parts[3]
        elif parts[0] == "entry":
            module, kind, size, name = parts[1], parts[2], int(parts[3]), parts[4]
            jdk_entries.setdefault(module, {})[name + ("/" if kind == "d" else "")] = size if kind == "f" else -1
    sources = {"jdk": {"modules": modules, "packages": module_packages, "entries": jdk_entries}}
    for ident, (symbolic, location) in sorted(providers.items()):
        if ident == 0:
            continue
        sources[str(ident)] = {"symbolic": symbolic, "entries": jar_entries(location)}
    sources["felix"] = {"entries": jar_entries(A + "/org/apache/felix/org.apache.felix.framework/7.0.5/org.apache.felix.framework-7.0.5.jar")}
    classpath = {}
    for jar in sorted(os.listdir(os.path.join(D, "launcher", "lib"))):
        classpath[jar] = jar_entries(os.path.join(D, "launcher", "lib", jar))
    sources["classpath"] = classpath
    sources["wires"] = {package: list(value) for package, value in wires.items()}
    json.dump(sources, open(os.path.join(D, "sources.json"), "w"), sort_keys=True)

    resources = set()
    classes = set()

    def add(name):
        resources.add(name)
        if name.endswith(".class") and not name.endswith("module-info.class"):
            classes.add(name[:-6].replace("/", "."))
        if name.endswith("/"):
            resources.add(name[:-1])

    for module, entries in jdk_entries.items():
        for name in entries:
            package = name.rsplit("/", 1)[0].replace("/", ".") if "/" in name.rstrip("/") else ""
            if name.startswith(DELEGATED) or package in wires:
                add(name)
    for name in sources["115"]["entries"]:
        add(name)
    for key in [k for k in sources if k.isdigit() and k != "115"]:
        for name in sources[key]["entries"]:
            directory = name.rstrip("/").rsplit("/", 1)[0] if "/" in name.rstrip("/") else ""
            if directory.replace("/", ".") in wires or name.rstrip("/").replace("/", ".") in wires:
                add(name)
    for entries in [sources["felix"]["entries"]] + list(classpath.values()):
        for name in entries:
            directory = name.rstrip("/").rsplit("/", 1)[0] if "/" in name.rstrip("/") else ""
            if directory.replace("/", ".") in wires or name.startswith(DELEGATED):
                add(name)
    with open(os.path.join(D, "all-resources.list"), "w", encoding="utf-8") as out:
        for name in sorted(resources):
            out.write("R " + name + "\n")
    with open(os.path.join(D, "all-classes.list"), "w", encoding="utf-8") as out:
        for name in sorted(classes):
            out.write("C " + name + "\n")
    print(len(resources), "resources", len(classes), "classes")


main()
