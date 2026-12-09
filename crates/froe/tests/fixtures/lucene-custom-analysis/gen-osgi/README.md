# Vectors and tables from the running OSGi framework

`../GenVectors.java` normally runs on a flat class path (`../run.sh`), where
`ClasspathResourceLoader` resolves through the application class loader. In
the image, Oak resolves through `oak-lucene`'s Felix bundle class loader,
which answers differently. The families that depend on that resolution —
`classpath-resolution`, and the class and resource cases of
`analyzers-core`, `core-filters`, `case-folding`, `mapping-filters`,
`payload-filters` and `synonym-filters` — are generated here, inside the
running Sling starter. The port's tables under
`crates/froe/src/index/lucene/analysis/custom/data/{osgi,jdk}` also come from
here.

Everything runs offline in the pinned image
(`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`)
as the container `froe-osgi-lucene-probe`. Booting under emulation takes
about ten minutes. `OSGI_WORK` is a scratch directory (default `./work`), and
its `w/` is mounted at `/w`. `SLING_ARTIFACTS` is the image's artifacts
directory, as in `../run.sh`.

## Vectors

```sh
./sling.sh start                       # boot; creates /content/froeosgi
# once: create the script folder for the JSP
podman exec froe-osgi-lucene-probe curl -s -u admin:admin \
  -F jcr:primaryType=sling:Folder http://localhost:8080/apps/froe/osgiprobe
./sling.sh upload                      # installs probe.jsp
python3 ../make_cases.py .. classpath-resolution payload-filters ...
./genosgi.sh "$(cd .. && pwd)" classpath-resolution payload-filters ...
./sling.sh stop
```

`genosgi.sh` compiles the unchanged `GenVectors*.java` inside the container
and runs `GenVectorsAll` through `probe.jsp?mode=gen`. That mode uses a
`URLClassLoader` whose parent is `oak-lucene`'s bundle class loader, so the
`NodeStateAnalyzerFactory` it reflects on, and every lookup Oak makes, is the
bundle's.

## Tables

1. `probe.jsp?mode=env` writes `w/env.txt`: the framework's properties, its
   bundles, `oak-lucene`'s wires and the loader chain. `wires.txt` holds the
   `wire osgi.wiring.package` lines reduced to `<package> <bundle id>
   <symbolic name>`. `mode=list` writes `w/list.txt`: the boot layer's
   modules, packages and `jrt:/` entries, and the wired providers.
   `launcher/lib` is a copy of the image's `/opt/sling` launcher jars.
2. `candidates.py` writes `sources.json` and every candidate name.
   `batch.sh <list> <prefix> <lines>` probes the names with the real
   `ClasspathResourceLoader` (`mode=probe`, lines `R|C <UTF-16 hex>`) and
   records the bytes' length and SHA-256, or the exception chain.
3. `model.py` and `classmodel.py` replay the resolution rule over
   `sources.json` and report every probe answer they do not reproduce. The
   last run reproduced all 25,207 resource answers and all 23,015 class
   answers, apart from the classes whose static initialisers fail.
4. `gen_data.py <work dir> <data dir>` writes the tables.

`compare.py <flat vectors> <osgi vectors>` classifies how the two class paths
differ: see `docs/analysis/lucene-custom-analysis.md`.
