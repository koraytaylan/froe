#!/usr/bin/env python3
"""Recursion depths of the pinned image's query parsers (QL §13.5).

Puts statements of one shape at chosen depths through the query probe
(`crates/froe-cli/tests/interop/probe/query_probe.jsp`), which runs them on
a Sling request thread of the JVM's default 1 MiB stack, as task 1318 did.
Every operation but `scan` starts a fresh JVM (the container is stopped
and started again):

    ascend:SHAPE:FROM:STEP:TO   depths FROM, FROM+STEP, ... TO in order,
                                up to the first StackOverflowError
    cold:SHAPE:DEPTH            the one depth, as the JVM's first query
    bisect:SHAPE:LO:HI:RES:N    the largest depth a cold JVM answers as
                                its first query: HI is probed first and,
                                while it answers, raised to LO + 2 (HI -
                                LO); then a binary search down to RES,
                                one fresh JVM per probe; then the answer
                                confirmed on N more fresh JVMs (stepping
                                down by RES on any overflow) and the
                                overflow at the first depth past it on N
                                more (stepping up by RES while one
                                answers, so the overflow is reliable too)
    restart                     a fresh JVM
    scan:SHAPE:FROM:STEP:TO     as ascend, on the JVM as it is (warmed by
                                the operations before it)

The depth a JVM answers varies with its state: a cold JVM's first query
runs interpreted, a warmed one compiled code whose frames differ, and
either may go deeper. A bound is the largest depth every run answered,
cold (`cold`, `bisect`) and warmed (`ascend`, `scan`) alike.

Usage: python3 -I measure.py OUT.tsv OPERATION...

Each query appends `run  operation  shape  depth  outcome  ms` to OUT.tsv
(relative paths are under this directory); `outcome` is `answered`, or the
class of what the probe caught, `StackOverflowError` when it or one of
its causes is one. Leaves no container or volume behind. Needs podman,
curl and the image below, and nothing else.
"""

import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

IMAGE = "apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9"
NAME = "froe-depth-1375-f6"
VOLUME = NAME + "-volume"
PORT = int(os.environ.get("FROE_DEPTH_PORT", "8195"))
HERE = Path(__file__).resolve().parent
PROBE = HERE.parents[4] / "froe-cli/tests/interop/probe/query_probe.jsp"
FOLDER = "/apps/froe/oakquery"
RESOURCE = "/content/froe-oak-query-probe"

SQL2, XPATH, SQL1 = "JCR-SQL2", "xpath", "sql"


def nest(open_, close, inner, depth):
    return open_ * depth + inner + close * depth


def joined(template, separator, length):
    return separator.join(template.format(i=i) for i in range(length))


SHAPES = {
    # parser recursion
    "sql2-parens": (SQL2, lambda d: "SELECT * FROM [nt:unstructured] AS s WHERE "
                    "ISCHILDNODE(s, '/froe-none') AND " + nest("(", ")", "s.[x] = 1", d)),
    "sql2-functions": (SQL2, lambda d: "SELECT * FROM [nt:unstructured] AS s WHERE "
                       "ISCHILDNODE(s, '/froe-none') AND " + nest("LOWER(", ")", "NAME(s)", d) + " = 'a'"),
    "xpath-parens": (XPATH, lambda d: "/jcr:root/froe-none/*[" + nest("(", ")", "@x = 1", d) + "]"),
    "xpath-not": (XPATH, lambda d: "/jcr:root/froe-none/*[" + nest("not(", ")", "@x = 1", d) + "]"),
    "xpath-functions": (XPATH, lambda d: "/jcr:root/froe-none/*["
                        + nest("fn:lower-case(", ")", "@x", d) + " = 'a']"),
    "fulltext-parens": (SQL2, lambda d: "SELECT * FROM [nt:unstructured] AS s WHERE "
                        "ISDESCENDANTNODE(s, '/content') AND CONTAINS(s.*, '" + nest("(", ")", "alpha", d) + "')"),
    "sql1-parens": (SQL1, lambda d: "SELECT * FROM nt:unstructured WHERE jcr:path LIKE '/froe-none/%' AND "
                    + nest("(", ")", "x = 1", d)),
    "sql2-not": (SQL2, lambda d: "SELECT * FROM [nt:unstructured] AS s WHERE "
                 "ISCHILDNODE(s, '/froe-none') AND " + "NOT " * d + "s.[x] = 1"),
    "inference-json": (SQL2, lambda d: "SELECT * FROM [nt:unstructured] AS s WHERE "
                       "ISDESCENDANTNODE(s, '/content') AND CONTAINS(s.*, '?{\"a\":"
                       + nest("[", "]", "", d) + "}?alpha')"),
    "native-parens": (SQL2, lambda d: "SELECT * FROM [nt:base] AS s WHERE NATIVE(s, 'lucene', '"
                      + nest("(", ")", "alpha", d) + "')"),
    # trees (length in terms or statements)
    "xpath-and": (XPATH, lambda n: "/jcr:root/froe-none/*[" + joined("@x = 1", " and ", n) + "]"),
    "xpath-or": (XPATH, lambda n: "/jcr:root/froe-none/*[" + joined("@p{i} = 1", " or ", n) + "]"),
    "xpath-list": (XPATH, lambda n: "/jcr:root/froe-none/(" + joined("a{i}", "|", n) + ")"),
    # n statements, n even: a list of n/2 under a pair
    "xpath-nested": (XPATH, lambda n: "/jcr:root/froe-none/(b|c)/(" + joined("a{i}", "|", n // 2) + ")"),
    # 2^k statements
    "xpath-binary": (XPATH, lambda k: "/jcr:root/froe-none" + "/(a|b)" * k),
    # the OR -> UNION split of an `and` over an `or` chain (`pullOrRight`):
    # n statements
    "xpath-split": (XPATH, lambda n: "/jcr:root/froe-none/*[@x = 1 and ("
                    + joined("@p{i} = 1", " or ", n) + ")]"),
    # mixed: a path union over an `or` chain, n statements (n even)
    "xpath-mixed": (XPATH, lambda n: "/jcr:root/froe-none/(b|c)/*["
                    + joined("@p{i} = 1", " or ", n // 2) + "]"),
    # mixed: an `or` chain of `and` pairs, n terms: n statements
    "xpath-andor": (XPATH, lambda n: "/jcr:root/froe-none/*["
                    + joined("@p{i} = 1 and @q{i} = 1", " or ", n) + "]"),
    "sql2-union": (SQL2, lambda n: " UNION ".join(
        "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE ISCHILDNODE(s, '/froe-none%d')" % i
        for i in range(n))),
    # node-type index isIndexed: path elements
    "nodetype-path": (SQL2, lambda n: "SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, ["
                      + "/a" * n + "])"),
}


def run(*arguments, deadline=120, check=True):
    result = subprocess.run(["timeout", str(deadline), *arguments], capture_output=True, text=True)
    if check and result.returncode != 0:
        raise RuntimeError(f"{arguments}: {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result


def curl(*arguments, deadline=900):
    return run("curl", "-s", "-m", str(deadline), "-u", "admin:admin", *arguments,
               deadline=deadline + 30, check=False).stdout


def ready():
    if curl("-o", "/dev/null", "-w", "%{http_code}", f"http://localhost:{PORT}/.json", deadline=20) != "200":
        return False
    bundles = curl(f"http://localhost:{PORT}/system/console/bundles.json", deadline=20)
    key = '"s":['
    at = bundles.find(key)
    if at < 0:
        return False
    counts = bundles[at + len(key):bundles.find("]", at)].split(",")
    return len(counts) > 3 and counts[3].strip() == "0"


def wait_ready():
    deadline = time.time() + 300
    while time.time() < deadline:
        if ready():
            return
        time.sleep(3)
    raise RuntimeError("Sling did not come up")


def post(path, *fields):
    arguments = []
    for field in fields:
        arguments += ["-F", field]
    out = curl("-w", "\nHTTP %{http_code}", *arguments, f"http://localhost:{PORT}{path}", deadline=120)
    if "\nHTTP 2" not in out:
        raise RuntimeError(f"POST {path}: {out[-2000:]}")


def first_boot():
    run("podman", "rm", "-f", NAME, check=False)
    run("podman", "volume", "rm", VOLUME, check=False)
    run("podman", "volume", "create", VOLUME)
    run("podman", "run", "--pull=never", "-d", "--name", NAME, "-p", f"{PORT}:8080",
        "-v", f"{VOLUME}:/opt/sling/launcher", IMAGE)
    wait_ready()
    post(FOLDER, "jcr:primaryType=sling:Folder")
    post(FOLDER, f"POST.jsp=@{PROBE}")
    post(RESOURCE, "jcr:primaryType=nt:unstructured", "sling:resourceType=froe/oakquery")


def fresh_jvm():
    run("podman", "stop", "-t", "60", NAME, deadline=120)
    run("podman", "start", NAME)
    wait_ready()


def cleanup():
    run("podman", "stop", "-t", "60", NAME, deadline=120, check=False)
    run("podman", "rm", "-f", NAME, check=False)
    run("podman", "volume", "rm", VOLUME, check=False)


def query(shape, depth):
    language, build = SHAPES[shape]
    with tempfile.TemporaryDirectory() as directory:
        statement = Path(directory) / "statement"
        statement.write_text(build(depth), encoding="utf-8")
        start = time.time()
        body = curl("-w", "\nHTTP %{http_code}",
                    "--data-urlencode", "_charset_=UTF-8",
                    "--data-urlencode", f"statement@{statement}",
                    "--data-urlencode", f"language={language}",
                    "--data-urlencode", "mode=rows",
                    "--data-urlencode", "bind=",
                    f"http://localhost:{PORT}{RESOURCE}.html")
        elapsed = int((time.time() - start) * 1000)
    if "\nHTTP 200" not in body:
        return f"probe-failed:{body[-200:]!r}", elapsed
    lines = body.split("\n")
    if any(line.startswith("done\t") for line in lines):
        return "answered", elapsed
    thrown = [line.split("\t") for line in lines if line.startswith(("exception\t", "cause\t"))]
    classes = [fields[2] if fields[0] == "exception" else fields[1] for fields in thrown]
    if "java.lang.StackOverflowError" in classes:
        return "StackOverflowError", elapsed
    return ("exception:" + "/".join(classes))[:300], elapsed


def main():
    out = Path(sys.argv[1])
    if not out.is_absolute():
        out = HERE / out
    operations = sys.argv[2:]
    stamp = time.strftime("%Y%m%dT%H%M%S")
    # the JVM's number, and whether it has run a query yet
    jvm = [0, False]

    def restart():
        if jvm[1]:
            fresh_jvm()
            jvm[0] += 1
            jvm[1] = False

    def probe(operation, shape, depth, fresh):
        if fresh:
            restart()
        jvm[1] = True
        outcome, elapsed = query(shape, depth)
        record = f"{stamp}-{jvm[0]}\t{operation}\t{shape}\t{depth}\t{outcome}\t{elapsed}\n"
        with out.open("a", encoding="utf-8") as file:
            file.write(record)
        print(record, end="", flush=True)
        return outcome != "StackOverflowError"

    try:
        first_boot()
        for operation in operations:
            kind, *rest = operation.split(":")
            shape, numbers = (rest[0], rest[1:]) if rest else (None, [])
            numbers = [int(n) for n in numbers]
            if kind == "restart":
                restart()
            elif kind == "scan":
                for depth in range(numbers[0], numbers[2] + 1, numbers[1]):
                    if not probe(operation, shape, depth, False):
                        break
            elif kind in ("ascend", "cold"):
                depths = range(numbers[0], numbers[2] + 1, numbers[1]) if kind == "ascend" else numbers[:1]
                for index, depth in enumerate(depths):
                    if not probe(operation, shape, depth, index == 0):
                        break
            elif kind == "bisect":
                lo, hi, resolution, repeats = numbers
                while probe(operation, shape, hi, True):
                    lo, hi = hi, hi + 2 * (hi - lo)
                while True:
                    while hi - lo > resolution:
                        mid = lo + (hi - lo) // 2 // resolution * resolution or lo + resolution
                        if probe(operation, shape, mid, True):
                            lo = mid
                        else:
                            hi = mid
                    if all(probe(operation, shape, lo, True) for _ in range(repeats)):
                        break
                    hi, lo = lo, lo - resolution
                # the overflow above it, as reliable
                over = lo + resolution
                while any(probe(operation, shape, over, True) for _ in range(repeats)):
                    over += resolution
                print(f"# {shape}: answered cold at {lo}, overflowed at {over}", flush=True)
                with out.open("a", encoding="utf-8") as file:
                    file.write(f"# {stamp}\t{operation}\t{shape}\treliable {lo}\treliable overflow {over}\n")
            else:
                raise ValueError(operation)
    finally:
        cleanup()


if __name__ == "__main__":
    main()
