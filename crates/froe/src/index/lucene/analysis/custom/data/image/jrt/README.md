## `jrt/`: what a `jrt:` URL reads

A `jrt:/<module>/<name>` URL the hyphenation grammar's XML names opens
through `JavaRuntimeURLConnection`: `ImageReader.findLocation(module,
name)` in the image JDK's module image (`lib/modules`), then the resource's
bytes. These files answer those reads.

### Origin

Written by `JrtFiles.java` (with `ImageFiles.java`, both in
`crates/froe/tests/fixtures/lucene-custom-analysis/`) run in the pinned
image, offline, as the Sling user:

```sh
JrtFiles <out dir>   # writes listing.txt and contents.bin
```

### `listing.txt`

One resource per line, sorted by `module/name`, front-coded against the
previous line:

```text
<shared prefix length> <suffix> <size> <carried> [!<offset>:<bits hex>]
```

28,446 resources, 790 KB. `!offset:bits` marks `UTF8Reader`'s first eager
failure past the carried bytes (a four-byte sequence beyond U+10FFFF), as
in `files/listing.txt`.

### `contents.bin`

The carried bytes, in line order, 4,184,644 bytes in all: each resource up
to where a UTF-8 scan must stop (its first malformed sequence or character
XML forbids, plus 64 bytes), past that to an eager failure the reads under
way could reach, a resource whose first bytes select another reader whole
up to 64 KiB, and nothing past 1 MiB, as `ImageFiles` carries a file. 222
resources are carried whole. A read past the carried bytes is refused.

The resources are the image's Temurin JDK's (GPLv2 with the Classpath
Exception).
