# What `oak-lucene`'s bundle class loader reaches

Oak 1.90's `ClasspathResourceLoader` resolves class and resource names
through `NodeStateAnalyzerFactory.class.getClassLoader()`: in the pinned
Sling starter (`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`)
that is Felix 7.0.5's class loader of bundle 115,
`org.apache.jackrabbit.oak-lucene` 1.90.0. `../../osgi/mod.rs` reproduces it
from these tables.

## Files

- `bundles.txt` — the 78 non-`java.*` packages oak-lucene's imports are wired
  to (`wire <package> <bundle id>`; `0` is the system bundle), then the
  entries of every jar a lookup can reach: oak-lucene's own jar whole
  (`source 115`), each wired bundle's entries in its wired packages, the
  launcher's jars (`source launcher`: `felix-7.0.5.jar`,
  `org.apache.sling.launchpad.base` launcher) and the application class path
  (`source classpath`) in the system bundle's exported packages. Classes
  carry what `Class.forName(name, true, loader)` did with them: loaded
  (interface `i`), a failing static initialiser (`u`), or a
  `NoClassDefFoundError` for a class missing from the wiring (`e:<name>`).
- `files/<bundle id>/…` — the non-class files of other bundles a lookup
  reaches (bundle 82 `tika-core`'s `tika-mimetypes.xml`, bundle 108
  `oak-blob-plugins`' `blobstore.properties`), byte for byte; `files.rs`
  lists them. oak-lucene's own non-class files are `../classpath/`.

Class files themselves are not carried: a resource that is a class file
reads as its first four bytes, `CA FE BA BE`, which every reader of the port
already rejects (see `../../osgi/mod.rs`).

## How it was taken

`tests/fixtures/lucene-custom-analysis/gen-osgi/` runs the image offline and
installs a JSP that calls the real `ClasspathResourceLoader` (reflectively,
inside the framework) for name lists, and dumps the framework's properties,
bundle headers and wires. Candidate names were every entry of every jar in
`/opt/sling` plus every JDK module entry, with each name's variants (leading
`/`, trailing `/`, directory forms); the probe returned length and SHA-256
for every found resource and the exception chain for every miss. The rule in
`../../osgi/mod.rs` reproduces all 25,207 resource answers and all 23,015
class answers but the history-dependent `u` ones; `gen_data.py` writes these
tables from the probe and the image's jars. Every carried file's SHA-256 was
compared with the probe's.

## Licence

The entries and files come from Apache-2.0 bundles (Apache Jackrabbit Oak,
Apache Lucene 4.7 as embedded by oak-lucene, Apache Tika, Apache Felix,
Apache Sling, Apache Commons) and from the OSGi Alliance API (Apache-2.0).
JDK-derived data is in `../jdk/`.
