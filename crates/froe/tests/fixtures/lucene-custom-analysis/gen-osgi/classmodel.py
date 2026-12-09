"""The class side of the model: where Class.forName(name, true, oak-lucene's loader) finds a class.

usage: classmodel.py <probe output>...  compares the predicted CNFE / found against the probe's
fourth result (expected type Object), skipping the static-initialiser failures.
"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import model  # noqa: E402

S = model.S


def class_entry(entries, name):
    return name.replace(".", "/") + ".class" in entries


def jdk_class(name, loaders):
    path = name.replace(".", "/") + ".class"
    package = name.rsplit(".", 1)[0] if "." in name else ""
    owner = model.PACKAGE_MODULE.get(package)
    if owner is None:
        return False
    module = owner[0]
    return model.MODULES[module] in loaders and path in model.JDK.get(module, {})


ALL = ("boot", "platform", "app")


def find(name):
    """None when found, else the ClassNotFoundException message."""
    package = name.rsplit(".", 1)[0] if "." in name else ""
    if model.boot_delegated(package):
        if jdk_class(name, ALL):
            return None
        if package.startswith("java."):
            return name
    if package in model.WIRES:
        provider = model.WIRES[package]
        if provider == 0:
            for entries in model.LAUNCHER:
                if class_entry(entries, name):
                    return None
            if jdk_class(name, ALL):
                return None
            for entries in model.CLASSPATH:
                if class_entry(entries, name):
                    return None
            return name
        if class_entry(S[str(provider)]["entries"], name):
            return None
        return "%s not found by %s [%d]" % (name, S[str(provider)]["symbolic"], provider)
    if class_entry(S["115"]["entries"], name):
        return None
    return "%s not found by org.apache.jackrabbit.oak-lucene [115]" % name


def main():
    bad = total = 0
    for path in sys.argv[1:]:
        for line in open(path, encoding="utf-8"):
            parts = line.rstrip("\n").split(" ", 2)
            if parts[0] != "C":
                continue
            name = model.name_of(parts[1])
            result = parts[2].split(" ;; ")[3]
            if "initialize" in result or "Initializer" in result or "LinkError" in result or "NoClassDefFound" in result \
                    or "AWTError" in result or "java.lang.Error" in result:
                continue
            total += 1
            predicted = find(name)
            if result.startswith("ok "):
                actual = None
            else:
                actual = result.split("java.lang.ClassNotFoundException: ", 1)[-1] if "ClassNotFoundException" in result else "?" + result
            if actual != predicted:
                bad += 1
                if bad < 40:
                    print("MISMATCH %r actual=%r predicted=%r" % (name, actual, predicted))
    print("total", total, "mismatches", bad)


if __name__ == "__main__":
    main()
