"""Writes the port's class-path tables from the image's OSGi probe results.

usage: gen_data.py <probe dir> <custom/data dir>

Reads <probe dir>/sources.json (candidates.py), cls.all and res.all (probe.jsp over every candidate)
and the bundle jars, and writes:
  jdk/osgi-classes.txt   the JDK's classes reachable from oak-lucene (boot delegation, system packages)
  jdk/files/...          the JDK resources reachable that are not class files
  osgi/bundles.txt       the entries of oak-lucene and of the packages it imports from bundles
  osgi/files/...         the reachable non-class bundle files the port carries
  osgi/files.rs          the include_bytes! table of osgi/files
Every class's kind and every resource's presence comes from the probe; the jars only give bytes.
"""
import json
import os
import sys
import zipfile

PROBE = sys.argv[1]
OUT = sys.argv[2]
A = os.environ["SLING_ARTIFACTS"]
DELEGATED = ("java.", "sun.", "com.sun.", "jdk.internal.reflect.")


def name_of(hexname):
    return bytes.fromhex(hexname).decode("utf-16-be", "surrogatepass")


def load_results(path):
    results = {}
    for line in open(path, encoding="utf-8"):
        parts = line.rstrip("\n").split(" ", 2)
        results[name_of(parts[1])] = parts[2]
    return results


S = json.load(open(os.path.join(PROBE, "sources.json")))
CLASSES = load_results(os.path.join(PROBE, "cls.all"))
RESOURCES = load_results(os.path.join(PROBE, "res.all"))
WIRES = {package: value[0] for package, value in S["wires"].items()}


def class_mark(name):
    """'' class, 'i' interface, 'u' static initialiser fails (history-dependent), 'e:<missing>' linkage error."""
    result = CLASSES[name].split(" ;; ")[3]
    if result.startswith("ok interface "):
        return "i"
    if result.startswith("ok class "):
        return ""
    if result.startswith("ex java.lang.NoClassDefFoundError: ") and "Could not initialize" not in result:
        missing = result.split("java.lang.NoClassDefFoundError: ", 1)[1].split(" | ", 1)[0]
        return "e:" + missing
    if "ClassNotFoundException" in result and "Initializer" not in result:
        return None
    return "u"


def found(name):
    result = RESOURCES.get(name)
    return result is not None and result.startswith("ok ")


def is_delegated(package):
    return package.startswith(DELEGATED) or package == "jdk.internal.reflect"


def jdk_tree():
    loaders = {"boot": "b", "platform": "p", "app": "a"}
    lines = []
    packages = {}
    for module, package_states in S["jdk"]["packages"].items():
        for package, state in package_states.items():
            if is_delegated(package) or WIRES.get(package) == 0:
                packages[package] = (module, state)
    for package in sorted(packages):
        module, state = packages[package]
        directory = package.replace(".", "/") + "/"
        flags = loaders[S["jdk"]["modules"][module]] + ("o" if state == "open" else "")
        members = []
        for entry, size in S["jdk"]["entries"].get(module, {}).items():
            if size == -1 or not entry.startswith(directory) or "/" in entry[len(directory):]:
                continue
            simple = entry[len(directory):]
            if simple.endswith(".class") and simple != "module-info.class":
                mark = class_mark(package + "." + simple[:-6])
                if mark is None:
                    raise SystemExit("unexpected class outcome " + entry)
                members.append(simple[:-6] + ((" " + mark) if mark else ""))
            elif found(entry):
                raise SystemExit("unexpected visible JDK resource " + entry)
        lines.append("@%s %s" % (flags, directory))
        lines.extend(sorted(members))
    misc = []
    for module, entries in S["jdk"]["entries"].items():
        for entry, size in entries.items():
            if size != -1 and not entry.endswith(".class") and found(entry):
                misc.append((entry, module))
    return lines, sorted(misc)


def bundle_entries(ident, entries, keep):
    lines = []
    files = []
    by_directory = {}
    for entry in entries:
        if not keep(entry):
            continue
        stripped = entry.rstrip("/")
        directory = stripped.rsplit("/", 1)[0] + "/" if "/" in stripped else ""
        by_directory.setdefault(directory, []).append(entry)
    for directory in sorted(by_directory):
        lines.append("@ " + directory)
        for entry in sorted(by_directory[directory]):
            simple = entry[len(directory):]
            if entry.endswith("/"):
                lines.append(simple)
            elif entry.endswith(".class") and not entry.endswith("module-info.class"):
                package = directory.rstrip("/").replace("/", ".")
                class_name = (package + "." if package else "") + simple[:-6]
                mark = class_mark(class_name) if class_name in CLASSES else "?"
                if mark is None:
                    lines.append(simple + " x")
                else:
                    lines.append(simple + ((" " + mark) if mark else ""))
            else:
                lines.append(simple + " =")
                files.append(entry)
    return lines, files


def jar_bytes(path, entry):
    with zipfile.ZipFile(path) as jar:
        return jar.read(entry)


def main():
    os.makedirs(os.path.join(OUT, "jdk"), exist_ok=True)
    os.makedirs(os.path.join(OUT, "osgi"), exist_ok=True)
    lines, misc = jdk_tree()
    with open(os.path.join(OUT, "jdk", "osgi-classes.txt"), "w", encoding="utf-8") as out:
        out.write("# The JDK 21.0.10 classes oak-lucene's bundle class loader reaches in the pinned Sling image.\n")
        out.write("# See README.md. '@<loader><o if open> <package dir>' then one class per line:\n")
        out.write("# no mark: a class; i: an interface; u: its static initialiser fails (history-dependent).\n")
        for line in lines:
            out.write(line + "\n")
    for entry, module in misc:
        print("JDK misc resource", module, entry)
    bundle_lines = []
    carried = []
    jars = {}
    for key in sorted((k for k in S if k.isdigit()), key=int):
        jars[key] = S[key]
    for key, source in sorted(jars.items(), key=lambda item: int(item[0])):
        ident = int(key)
        location = "%s/%s" % (A, "")
        if ident == 115:
            keep = lambda entry: True  # noqa: E731
        else:
            keep = lambda entry: entry.rstrip("/").rsplit("/", 1)[0].replace("/", ".") in WIRES \
                or entry.rstrip("/").replace("/", ".") in WIRES  # noqa: E731
        lines_for, files = bundle_entries(ident, source["entries"], keep)
        bundle_lines.append("source %d %s" % (ident, source["symbolic"]))
        bundle_lines.extend(lines_for)
        carried.extend((ident, entry) for entry in files)
    system_keep = lambda entry: WIRES.get(entry.rstrip("/").rsplit("/", 1)[0].replace("/", ".")) == 0 \
        or WIRES.get(entry.rstrip("/").replace("/", ".")) == 0  # noqa: E731
    launcher_entries = dict(S["classpath"]["org.apache.sling.feature.launcher-1.3.4.jar"])
    launcher_entries.update(S["felix"]["entries"])
    lines_for, files = bundle_entries(0, launcher_entries, system_keep)
    bundle_lines.append("source launcher")
    bundle_lines.extend(lines_for)
    if files:
        raise SystemExit("launcher files %r" % files)
    merged = {}
    for jar, entries in sorted(S["classpath"].items()):
        for entry, size in entries.items():
            merged.setdefault(entry, size)
    lines_for, files = bundle_entries(0, merged, system_keep)
    bundle_lines.append("source classpath")
    bundle_lines.extend(lines_for)
    if files:
        raise SystemExit("classpath files %r" % files)
    with open(os.path.join(OUT, "osgi", "bundles.txt"), "w", encoding="utf-8") as out:
        out.write("# The entries oak-lucene's bundle class loader reaches in the pinned Sling image: its own jar\n")
        out.write("# whole, and the imported packages of each bundle wired to it. See README.md.\n")
        out.write("# 'source <bundle id> <symbolic name>', '@ <directory>', then one entry per line: a directory\n")
        out.write("# (trailing /), a class (no mark, i interface, u failing initialiser, e:<missing> linkage error,\n")
        out.write("# x not loadable), or a file (=, its bytes under files/<bundle id>/). 'wire <package> <bundle id>'\n")
        out.write("# lines first: oak-lucene's resolved imports other than java.* (0 is the system bundle).\n")
        for package in sorted(WIRES):
            if not package.startswith("java."):
                out.write("wire %s %d\n" % (package, WIRES[package]))
        for line in bundle_lines:
            out.write(line + "\n")
    table = []
    own = []
    total = 0
    for ident, entry in carried:
        if not found(entry):
            raise SystemExit("carried but not found %s" % entry)
        if ident == 115:
            path = os.path.join(OUT, "classpath", entry)
        else:
            path = os.path.join(OUT, "osgi", "files", str(ident), entry)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        jar = None
        for line in open(os.path.join(PROBE, "w", "list.txt"), encoding="utf-8"):
            if line.startswith("provider %d " % ident):
                jar = line.split(" ")[3].replace("reference:file:/opt/sling/artifacts", A)
        data = jar_bytes(jar, entry)
        open(path, "wb").write(data)
        total += len(data)
        if ident == 115:
            own.append('    ("%s", include_bytes!("classpath/%s")),' % (entry, entry))
        else:
            table.append('    (%d, "%s", include_bytes!("files/%d/%s")),' % (ident, entry, ident, entry))
    with open(os.path.join(OUT, "classpath.rs"), "w", encoding="utf-8") as out:
        out.write("// Every non-class file of oak-lucene-1.90.0.jar, which a class-path lookup reaches. Generated\n")
        out.write("// by gen-osgi/gen_data.py.\n[\n")
        out.write("\n".join(own) + "\n]\n")
    with open(os.path.join(OUT, "osgi", "files.rs"), "w", encoding="utf-8") as out:
        out.write("// The non-class files of the bundles the port carries: (bundle id, entry, bytes). Generated by\n")
        out.write("// gen-osgi/gen_data.py from the image's jars.\n[\n")
        out.write("\n".join(table) + "\n]\n")
    print("carried", len(table), "files", total, "bytes")


main()
