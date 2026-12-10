# The pinned image's file system

Facts about the file system the Sling process sees in the pinned image,
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`.
One model, `custom/image.rs`, answers from them both for the hyphenation
grammar's XML reader (`image::open_url_file`, a `file:` URL's
`FileURLConnection`) and for `MappingCharFilterFactory`
(`image::exists`, through `image_files::file_exists`: `new File(name).exists()`).

## The Sling process

- **Working directory (`user.dir`):** `/opt/sling`.
- **User:** uid 999, gid 999, supplementary groups 999.
- **Encodings:** `sun.jnu.encoding` is UTF-8 (`LANG`/`LC_ALL=en_US.UTF-8`).
- **Mounts:**
  - the image's overlay root;
  - the `/opt/sling/launcher` volume;
  - and, from the host or the container runtime, `/proc`, `/sys`,
    `/dev` (and the mounts below them), `/run/secrets`, `/etc/hosts`,
    `/etc/hostname` and `/run/.containerenv`.

These were recorded from a freshly started container, run offline with the
image's own entry point (the Sling feature launcher with `oak_tar`, after
`/.json` first answered): `crates/froe/tests/fixtures/lucene-custom-analysis/gen-image-fs/`
(`start.sh`, `dump.sh`).

## The listing

Only the trees the image ships with Oak are carried: the JDK
(`/opt/java/openjdk`) and the bundles (`/opt/sling/artifacts`), with the
directories above them (`/`, `/opt`, `/opt/java`, `/opt/sling`).
`files/listing.txt` lists every entry of those trees with its type, mode,
owner, size and link target, and `files/contents.bin` carries the bytes of
each file the Sling user may read; `files/README.md` describes both. The
walk over them is the kernel's: search permission for uid 999 / gid 999
(owner class first) on each directory, symbolic links followed (40 at
most), `..` taken physically, `/opt/sling` for a relative name.

Two more readers of the image's JDK and bundles answer from data here, for
the hyphenation grammar's XML: `jrt/` (the JDK's module image, as a `jrt:`
URL reads it) and `jar/` (what opening each shipped file as a jar file
gives); each directory's README describes it.

Every other path is the deployment's file system: its mounts and volumes,
what the running instance writes, what its operators install. Whether a
file there exists and what it holds depend on the deployment, not on Oak,
so a walk that reaches one is refused, naming the path. The directories
above the two trees may be walked through, not read.

## Checks

`File.exists` was asked of the Sling process's user, in its working
directory, for 659 names (`FileExists.java`, fixture
`image-file-exists.txt`). The model answers 108 of them as the JVM did;
the other 551 reach the deployment's file system and are refused.
