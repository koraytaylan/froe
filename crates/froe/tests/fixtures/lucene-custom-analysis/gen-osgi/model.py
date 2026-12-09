"""The resolution model of oak-lucene's bundle class loader, checked against probe results.

usage: model.py <probe output>...   prints every disagreement.
"""
import json
import os
import sys

D = os.environ.get("OSGI_WORK", os.path.join(os.path.dirname(os.path.abspath(__file__)), "work"))
S = json.load(open(os.path.join(D, "sources.json")))
WIRES = {package: value[0] for package, value in S["wires"].items()}
MODULES = S["jdk"]["modules"]
PACKAGES = S["jdk"]["packages"]
JDK = S["jdk"]["entries"]
PACKAGE_MODULE = {}
for module, packages in PACKAGES.items():
    for package, state in packages.items():
        PACKAGE_MODULE[package] = (module, state)
LAUNCHER = [S["felix"]["entries"], S["classpath"]["org.apache.sling.feature.launcher-1.3.4.jar"]]
CLASSPATH = [entries for jar, entries in sorted(S["classpath"].items())]
BOOT = ("sun.", "com.sun.")


def boot_delegated(package):
    return package.startswith(("java.",) + BOOT) or package == "jdk.internal.reflect" or package.startswith("jdk.internal.reflect.")


def resource_package(name):
    if name.startswith("/"):
        name = name[1:]
    at = name.rfind("/")
    return name[:at].replace("/", ".") if at > 0 else ""


def zip_get(entries, name):
    """ZipFile.getEntry: the name, else the name with a slash appended."""
    if name in entries:
        return name, entries[name]
    if name + "/" in entries:
        return name + "/", entries[name + "/"]
    return None


def builtin(name, loaders):
    """BuiltinClassLoader.findResource over the modules defined to these loaders."""
    at = name.rfind("/")
    package = name[:at].replace("/", ".") if at >= 0 else ""
    owner = PACKAGE_MODULE.get(package)
    if owner is not None:
        module, state = owner
        if MODULES[module] not in loaders:
            return None
        size = JDK.get(module, {}).get(name)
        if size is None or size == -1:
            return None
        if name.endswith(".class") or state == "open":
            return ("jrt:" + module, size)
        return None
    for module, loader in sorted(MODULES.items()):
        if loader in loaders:
            size = JDK.get(module, {}).get(name)
            if size is not None and size != -1:
                return ("jrt-misc:" + module, size)
    return None


def platform_resource(name):
    return builtin(name, ("boot",)) or builtin(name, ("platform",))


def app_resource(name):
    found = platform_resource(name) or builtin(name, ("app",))
    if found:
        return found
    for entries in CLASSPATH:
        hit = zip_get(entries, name)
        if hit:
            return ("classpath", max(hit[1], 0))
    return None


def system_resource(name):
    for entries in LAUNCHER:
        hit = zip_get(entries, name)
        if hit:
            return ("launcher", max(hit[1], 0))
    return app_resource(name)


def resource(name):
    package = resource_package(name)
    if boot_delegated(package):
        found = platform_resource(name)
        if found or package.startswith("java."):
            return found
    local = name[1:] if name.startswith("/") else name
    if package in WIRES:
        provider = WIRES[package]
        if provider == 0:
            return system_resource(name)
        hit = zip_get(S[str(provider)]["entries"], local) if local else None
        return ("bundle:%d" % provider, max(hit[1], 0)) if hit else None
    hit = zip_get(S["115"]["entries"], local) if local else None
    return ("bundle:115", max(hit[1], 0)) if hit else None


def name_of(hexname):
    return bytes.fromhex(hexname).decode("utf-16-be", "surrogatepass")


def main():
    bad = 0
    total = 0
    for path in sys.argv[1:]:
        for line in open(path, encoding="utf-8"):
            parts = line.rstrip("\n").split(" ")
            if parts[0] != "R":
                continue
            name = name_of(parts[1])
            total += 1
            found = resource(name)
            actual = int(parts[3]) if parts[2] == "ok" else None
            predicted = found[1] if found else None
            if actual != predicted:
                bad += 1
                if bad <= 40:
                    print("MISMATCH %r actual=%s predicted=%s %s" % (name, actual, found, " ".join(parts[4:])[:160]))
    print("total", total, "mismatches", bad)


if __name__ == "__main__":
    main()
