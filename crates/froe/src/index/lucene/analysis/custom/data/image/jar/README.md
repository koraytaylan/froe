## `jar/`: what opening a file as a jar gives

A `jar:file:<path>!/<entry>` URL the hyphenation grammar's XML names opens
`<path>` as `JarURLConnection` does (`URLJarFile`: `new JarFile(file, true,
OPEN_READ, version)`). `opens.txt` records, for each path the walk of the
shipped trees lists (links not followed) that names a regular file (links
followed), what that gives in the image: `zip` when it opens, otherwise the
exception as `class: message`. 712 paths: 310 open as zip files, the other
402 fail with `java.util.zip.ZipException: zip END header not found`.

The archives' entries are not carried: an entry of an archive that opens is
refused (`R-hyphenation-xml`).

### Origin

Written by `JarFiles.java` (in
`crates/froe/tests/fixtures/lucene-custom-analysis/`) run in the pinned image,
offline, as the Sling user:

```sh
JarFiles opens.txt /opt/java/openjdk /opt/sling/artifacts
```

One line per path, sorted: `<path, spaces as \s> <outcome>`.
