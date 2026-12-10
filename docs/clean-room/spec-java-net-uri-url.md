# Clean-room spec: `java.net.URI`, `java.net.URL` (file, jar, jrt, mailto, jmod and the network protocols) and `java.io.File` paths, as froe needs them

Behavioural specification for re-implementing, without reading OpenJDK
source, what froe must reproduce of the pinned image's URI/URL/file-path
handling. The image is
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10, linux/amd64); "Java" below means that JVM. The Sling
process runs as uid/gid 999 in the working directory (`user.dir`)
`/opt/sling`, with `sun.jnu.encoding` UTF-8.

The normative public documents are RFC 2396 (URI generic syntax), RFC 2732
(IPv6 literals in URLs), RFC 2373 (IPv6 text forms) and the Javadoc of
`java.net.URI` (class description: "URI syntax and components", "Escaped
octets, quotation, encoding, and decoding", the documented deviations from
RFC 2396, `resolve(URI)`, `normalize()`, `getPath()`, `toString()`),
`java.net.URL` (constructor `URL(String)`), `java.net.JarURLConnection`
(the `jar:<url>!/{entry}` syntax), `java.io.File` (pathname normalisation),
and `java.net.URISyntaxException`. Facts known only from JDK source are
restated as observable behaviour and marked **(verify by probe)**.

## 1. Scope

froe has three independent consumers of the URI parser and today carries
**three separate ports** of it (one over UTF-16 code units, two over code
points). The clean-room implementation should provide one URI parser that
serves all three, parameterised by the unit of iteration where noted.

| Surface | Consumer in froe | What is needed |
|---|---|---|
| U1. `new URI(String)` accepts or throws | Oak's value factory for `URI`-typed values: CND default values and node-type templates (`crates/froe/src/writer/content_edit/system/cnd.rs`, `templates.rs`, through `crate::java::is_valid_java_uri`) | A boolean only. The parsed parts are discarded; the stored value is the input text. Input is a sequence of UTF-16 code units and may contain lone surrogates. Messages and error index are never surfaced. |
| U2. `new URI(String).getPath()` and `getScheme()` | Tika `MimeTypes.detect(stream, metadata)` with `resourceName` (`crates/froe/src/tika/mime/uri.rs`, called from `tika/mime/mod.rs`) | Whether the parse succeeds; if it does, the scheme (only "does it start with `http`") and the *decoded* path. On failure the caller uses the whole resource name. |
| U3. `URI.resolve` + `toString` | The hyphenation grammar's XML reader, fallback step of system-identifier expansion (`.../hyphenation/xml/java_uri.rs`, used by `system_id.rs`) | Parse of the identifier and of the base; `base.resolve(id).toString()`, including path normalisation, re-rendering of the authority, and the vanishing of an empty authority. |
| L1. `new URL(String)` | Same XML reader: opening the expanded system identifier of an external DTD/entity (`.../xml/url.rs`) | Parse for the JDK's built-in protocols, with exact exception classes, messages and causes. |
| L2. `URL.openConnection().getInputStream()` up to the first read | Same (`url.rs`, `jar.rs`, `jrt.rs`, `external.rs`) | `file:` (local), `jar:`, `jrt:`, `mailto:`, `jmod:` behaviour; network and non-built-in protocols are *refused* by froe (not reproduced). |
| F1. `java.io.File` path normalisation and `exists()` | `MappingCharFilterFactory` (`custom/image_files.rs`) and the `file:`/`jar:` openers (`external.rs`, `jar.rs`) | Normalisation of the path string, NUL handling, empty path, and the exception messages of opening. The file-system answers themselves come from recorded image data (`custom/image.rs`, `data/image/`), which is kept. |
| F2. `%`-decoding of URL paths (the JDK's internal URL path decoder) | `file:` paths, `jrt:` resource names, `jar:` entry names | Exact decoding and its two error messages. |

(The paths above are those of the deleted ports. Since WP12 the parser,
resolution, `URL` parsing, decoding and `File` normalisation live in
`crates/froe/src/java/net/`; `tika/mime/uri.rs` and the hyphenation
reader's `external.rs`/`jrt.rs` are thin callers of it, and `java_uri.rs`,
`url.rs` and `jar.rs` are gone.)

Not needed: `URI` constructors taking components, `relativize`,
`toASCIIString`, `parseServerAuthority`, `URI.create`, `URL` with context
(other than the `url:jar:` corner below), `openStream` for network
protocols, `URLConnection` headers, `URLEncoder`/`URLDecoder` (a separate
module, `crate::java::url_encoder`, outside this spec).

## 2. Required behaviour — `java.net.URI` parsing (U1, U2, U3)

### 2.1 Unit of iteration

- **U1** iterates UTF-16 code units: a supplementary character is two
  units, each tested on its own; a lone surrogate is a unit like any other.
- **U2 and U3** iterate code points (a supplementary character is one
  position). Every class test below gives the same answer for both
  surrogate halves of a pair and for the code point they form ("other",
  see 2.2), so acceptance agrees; only positions differ, and U2/U3 expose
  no positions.

### 2.2 Character classes

Use RFC 2396 §2 and Appendix A, with the Javadoc's additions:

- `alpha`, `digit`, `alphanum`, `hex` are ASCII only (both cases for hex).
- `mark` = `- _ . ! ~ * ' ( )`; `unreserved` = alphanum | mark.
- `reserved` = `; / ? : @ & = + $ ,` **plus `[` and `]`** (RFC 2732).
- `escaped` = `%` followed by two hex digits.
- **"other"** (Javadoc): any unit/character above U+0080 (i.e. U+0081 and
  up) that is neither a Unicode space separator (`Character.isSpaceChar`:
  categories Zs, Zl, Zp — U+00A0, U+1680, U+2000–U+200A, U+2028, U+2029,
  U+202F, U+205F, U+3000) nor an ISO control (U+0000–U+001F,
  U+007F–U+009F). Surrogate code units (paired or lone) are "other".
- `uric` = reserved | unreserved | escaped | other.
- Path characters: unreserved | escaped | other | `: @ & = + $ ,` | `;` |
  `/`. **`[` and `]` are not allowed in a path, query-free hierarchical
  part.**
- userinfo characters: unreserved | escaped | other | `; : & = + $ ,`.
- reg_name characters: userinfo characters plus `@`.
- IPv6 scope id (after `%` inside brackets): alphanum, `.`, `_`; non-empty.
- U+0000 belongs to no class.
- Where escapes are allowed, a `%` not followed by two hex digits makes the
  **whole parse fail** (it does not merely end the component).

### 2.3 Acceptance grammar

A string parses (constructor returns) iff all of the following hold:

1. **Scheme.** Look for the first `:` that occurs before any of `/ ? #`. If
   found: it must not be at position 0; the scheme (text before it) must be
   an ASCII letter followed by ASCII letters, digits, `+`, `-`, `.`.
   Otherwise there is no scheme and the whole string is a relative
   reference.
2. **Opaque URI.** If there is a scheme and the character after `:` is not
   `/` (including end of string), the scheme-specific part runs to the
   first `#`; it must be **non-empty** and consist of uric characters.
   (`mailto:` alone fails; `urn:isbn:0451450523` parses.)
3. **Hierarchical part** (no scheme, or scheme followed by `/`):
   - If it starts with `//`, the authority runs to the first `/ ? #` (or
     the end). An **empty authority is accepted only if something
     follows** it (`file:///x`, `//?q` parse; `http://` and `//` fail).
   - Then the path runs to the first `? #` and must consist of path
     characters (2.2).
   - Then an optional `?` query, running to `#`, of uric characters.
4. **Fragment.** An optional `#` and a fragment of uric characters to the
   end (a second `#` fails).
5. The empty string parses (empty relative path).

### 2.4 Authority

An authority is accepted when either:

- **Registry form:** every character is a reg_name character (escapes and
  "other" included). Such an authority is accepted *whatever* the server
  interpretation would make of it — e.g. `http://a_b/`, and
  `http://host:99999999999/` (an out-of-range port is still a valid
  registry name). For U3, a registry authority keeps its text exactly as
  written and defines no host/port/userinfo; or
- **Server form**, which must consume the authority completely:
  `[userinfo "@"] host [":" port]` where
  - userinfo runs to the first `@` and consists of userinfo characters;
  - host is one of: an **IPv6 literal** in brackets, optionally with `%`
    and a non-empty scope id before `]` (RFC 2732/2373 text forms: groups
    of 1–4 hex digits separated by `:`, at most one `::`, optionally ending
    in a dotted-quad IPv4 address; exactly 16 bytes without `::`, fewer
    than 16 with it); a **dotted-quad IPv4 address** (four decimal parts
    0–255 separated by `.`, followed by the end of the authority or `:`); or
    a **hostname** (RFC 2396 `hostname`: labels of alphanumerics with
    interior `-`, a label may not end with `-`, separated by `.`, optional
    trailing `.`; when there is more than one label the last label must
    start with a letter);
  - a digit/dot string that is not a valid dotted quad is tried as a
    hostname instead (and then usually fails on the last-label rule);
  - port: after `:`, zero or more ASCII digits up to the end of the
    authority (an empty port is allowed). A port that overflows a signed
    32-bit integer fails the server form.

Any authority that is neither (e.g. it contains a space, `[` without a
valid literal, an unclosed `[`) fails the parse.

**IPv6 literal errors (probed, `uri-ipv6.tsv.gz`, `uri-ipv6-fuzz-*`).**
Inside brackets the address runs to the first `%`. Faults are reported
in reading order; the byte count is judged only once every piece is good.

- A group of more than four hex digits is `IPv6 hexadecimal digit
  sequence too long` at the group, whatever its value (`0000f::`; unlike
  `URL`, §3).
- The first piece (when the address does not start with `::`): no hex
  digit, or hex digits followed by `.`, is `Malformed IPv6 address` at
  the address start (`[1.2.3.4]`). A dotted quad is never read there.
- A dotted quad is read wherever a piece's hex digits are followed by
  `.`, except first; right after `::` also when the piece starts with `.`
  (`[::.1.2.3.4]` → `Malformed IPv4 address` at the first part). It runs
  to the end of the address, and this check comes before the group-length
  check. When the rest of the address is not only digits and dots, the
  error is `Expected IPv4 address` (after groups without `::`) or
  `Expected hex digits or IPv4 address` (after `::`) at the quad's start;
  otherwise a missing part or separator, or a part over 255, is
  `Malformed IPv4 address` there.
- No hex digit after a `:`: right after `::`, or where a second `::`
  starts, `Expected hex digits or IPv4 address` at that unit (`[1::2::3]`
  → the second `::`'s second `:`); anywhere else (the end, a `.`, a
  letter) `Expected digits for an IPv6 address`.
- Units left after a group other than `:` (`[1:1g:3aa]`) are `Malformed
  IPv6 address` at the address start.
- Byte count (2 per group, 4 per quad): over 16 is `IPv6 address too
  long` (with or without `::`); exactly 16 with `::` is `Malformed IPv6
  address`; under 16 without `::` is `IPv6 address too short`; all at the
  address start.
- An empty address (`[%x]`) is `Malformed IPv6 address`; an empty scope
  (`[::1%]`) is `scope id expected` with no index.

(Inventory R35b, the clean-room rewrite of this reader, is done; see
provenance.md, "WP12 follow-up — IPv6 literal parser rewrite".)

**No NumberFormatException (probed, WP12).** A dotted-quad *inside an IPv6
literal* whose part has more digits than fit a signed 32-bit integer
(`//[::99999999999.1.1.1]/a`) fails like any part over 255:
`URISyntaxException: Malformed IPv4 address at index 5` (`uri.tsv.gz`,
`uri/hand/65`, `66`). Both froe consumers treat it as "does not parse"
(U1: Oak's `ValueFormatException`; U2: the pinned result is "whole name"),
so their behaviour is unchanged. A part ≤ int range but > 255
(`[::256.1.1.1]`) is the same ordinary `URISyntaxException`. The same digit run *outside* brackets never
throws (it simply is not an IPv4 address).

### 2.5 Components and decoding (U2)

- `getScheme()`: the scheme text as written. U2 only asks whether it starts
  with the four characters `http` (case-sensitive as written).
- `getPath()`: for a hierarchical URI, the path component **decoded**: every
  maximal run of consecutive `%HH` escapes is turned into bytes and decoded
  as UTF-8 with **replacement** (each malformed sequence becomes one
  U+FFFD, following the JDK UTF-8 decoder's replacement granularity —
  e.g. `a%E2%82b` → `a\uFFFDb`, `%ED%A0%80` → one U+FFFD, `%C3%28` →
  `\uFFFD(`) **(verify by probe for further granularity cases)**.
  Characters outside escapes are copied unchanged. For an opaque URI the
  path is undefined (`null`); an empty path is the empty string.
- U2 then takes the text after the last `/` of the decoded path; if that is
  empty (or the path is undefined) no name is produced. This last step is
  Tika's logic (Apache-2.0), stated here only for completeness.

### 2.6 Resolution and rendering (U3)

Follow the `URI.resolve(URI)` Javadoc (RFC 2396 §5.2 with the documented
deviations):

1. If the given URI is opaque or has a scheme, or the base is opaque, the
   result is the given URI unchanged (its original text).
2. If the given URI has only a fragment (no scheme, no authority, empty
   path, no query, fragment defined): if the base already has an equal
   fragment the result is the base's original text; otherwise the base's
   scheme, authority, path and query with the given fragment.
3. Otherwise the result has the base's scheme and the given query and
   fragment. If the given URI has an authority, take its authority and
   path. Else take the base's authority, and: if the given path starts with
   `/` use it unchanged; otherwise merge — the base path up to and
   including its last `/`, followed by the given path — and normalise.
   When the base path has no `/`: an empty given path gives an empty path;
   with a base that has a scheme, `/` + given path; otherwise the given
   path **(verify by probe)**.
4. **Normalisation** (Javadoc of `normalize()`): remove `.` segments;
   remove each `..` segment together with a preceding segment that is not
   `..`; a leading `..` that cannot be removed stays (`file:///../a.dtd`
   arises from Xerces' own resolver, not this one); **empty segments
   (repeated `/`) are removed** (observed: `x/../é//./y` against
   `file:///work/dir/hyph.xml` yields `file:/work/dir/é/y`); if the result
   is relative and its first segment contains `:`, prefix `./`. A trailing
   `/` is kept when the last kept segment was followed by one.
5. **Rendering** (`toString` of a constructed URI): `scheme:` if any;
   `//authority` only when the authority is defined and non-empty —
   **an empty authority disappears** (`file:///a` as base gives `file:/…`);
   then path, `?query`, `#fragment`. A server authority is re-rendered from
   its parts: `userinfo@` if any, the host (an IPv6 host is written in
   brackets), `:port` only when a port number was given (an empty port
   after `:` disappears). A registry authority is copied as written.
   A URI that was parsed and not constructed renders as its original
   text.

### 2.7 Messages

No consumer surfaces `URISyntaxException` messages or indexes, but WP12
built them exactly, and the probe corpora pin them (`uri*.tsv.gz`; the
reasons and indexes are listed in `questions/wp12.md`, "Points settled by
probe"). Keep them exact: the vectors compare them. One exception is
history-dependent: `toASCIIString` of a string with a lone surrogate
throws `NullPointerException` with a message until HotSpot compiles the
path, then without one (JVM history; no consumer calls it; froe always
gives the message and the tests accept either recorded form).

## 3. Required behaviour — `java.net.URL` (L1)

Input: the expanded system identifier (a Java string; iterate UTF-16
units). Behaviour of `new URL(spec)` with no context:

1. Trim leading and trailing characters ≤ U+0020 (but see `jar:` below:
   whether a spec is a jar URL is decided on the spec as given, and a
   `jar:` reference keeps its trailing blanks).
2. Skip a leading `url:` (ASCII case-insensitive).
3. Unless the remaining spec starts with `#`, find the protocol: scan up to
   the first `/`; if a `:` comes first, the text before it, lower-cased, is
   the protocol (lower-cased first, then checked: `İ:x` has none, as
   `İ` lower-cases to `i̇`) if its first character is a letter (`Character.isLetter`,
   Unicode) and the rest are letters or digits (`isLetterOrDigit`) or
   `+ - .`. If there is no valid protocol: `MalformedURLException` with
   message `no protocol: <original spec>` (the untrimmed input).
4. The JDK 21 built-in protocols are `file`, `ftp`, `http`, `https`,
   `jar`, `jmod`, `jrt`, `mailto`. Any other protocol is, in the Sling
   process, served by Felix's `URLHandlers` from bundle-registered
   services: **froe refuses** (decided, deployment-dependent). (A plain JVM
   would say `unknown protocol: <p>`; not needed.)
5. The reference is everything after the first `#` (after the protocol);
   the rest of the parse sees the text before it.
6. Exceptions thrown by a protocol handler's parsing surface as
   `MalformedURLException` whose message equals the handler exception's
   message, with the handler exception attached as the cause (`initCause`).
   froe prints this chain as `java.net.MalformedURLException: M | <cause
   class>: M`.

**Hierarchical protocols** (`file`, `http`, `https`, `ftp`, `jrt`, `jmod`)
— generic URL-handler parsing:

- The query is everything after the **first `?`** in the spec part (before
  the reference); the remaining parsing sees the text before it. (`mailto:`
  and `jar:` split at the **last** `?`: probed, `url/fuzz/1289`, `1938`.)
- Authority: if the spec part (after the protocol) starts with `//` but not
  with `////`, the authority runs to the next `/` (else to the next `?`, else
  the end).
  - With one `@`, the host part is after it; with two or more `@`, host and
    userinfo are null and no host/port checks are made (the path still
    opens, e.g. `file://u@h@k/opt/...` opens `/opt/...`).
  - Host beginning with `[`: there must be a `]` at index > 2, else
    `IllegalArgumentException: Invalid authority field: <authority>`. The
    bracket content must be an IPv6 literal by the JDK's numeric-literal
    test (groups of hex digits whose value is ≤ 0xFFFF — a group's digit
    count is not limited, so `[7::09F4e]` is valid, probed `url/fuzz/4161` —
    one `::`, an
    optional trailing dotted quad of exactly three dots, a `%scope` that is
    not empty) else `IllegalArgumentException: Invalid host: [<content>]`.
    After `]` only `:` may follow (else `Invalid authority field`), then an
    optional port.
  - Otherwise a `:` splits host and port; a non-empty port is parsed by
    `Integer.parseInt` (Unicode decimal digits accepted, a leading `+`/`-`
    accepted); failure is `NumberFormatException` with message
    `Error at index <i> in: "<port text>"`; a port < -1 is
    `IllegalArgumentException: Invalid port number :<port>`.
  - A non-empty authority makes the path at least empty-rooted.
  - Character checks after the handler's parse (probed, WP12 `url-sweep-*`,
    `url-fuzz-*`): a non-literal host may not hold a control
    (U+0000–U+001F, U+007F), a space or any of ``" < > [ \ ] ^ ` { | }``,
    nor U+2047–2049, U+2100, 2101, 2105, 2106, U+2A74, U+FE55, FE56, FE5F,
    FE6B, U+FF03, FF0F, FF1A, FF1F, FF20; the user information may not hold
    a control, `[`, `\` or `]`; an authority with two or more `@` may not
    hold a control or `\`; an IPv6 scope may not hold a control, `[` or `\`.
    The host is checked before the user information. The failure is
    `IllegalArgumentException: Illegal character found in <host | user-info
    | authority | IPv6 scoped address>: <c>` (`<c>` is `'x'`, `CR`, `LF` or
    `control char (code=N)`), wrapped in `MalformedURLException`. `Invalid
    host` of an IPv6 literal comes before the port is parsed; a unit after
    the port digits is `Illegal character in port number` even when the
    digits overflow.
- Path: the rest up to the query; when an authority is present and the
  rest does not start with `/`, a `/` is prefixed.
- `file:////x` (four slashes, UNC form) is not an authority: the path is
  `////x`.

**`mailto:`**: the part between protocol and reference is the address;
if it is empty or all whitespace (`Character.isWhitespace`):
`MalformedURLException: No email address` caused by
`RuntimeException: No email address`.

**`jar:`** (JarURLConnection Javadoc syntax `jar:<url>!/{entry}`):

- If the spec part itself starts with `jar:` (nested):
  `MalformedURLException`/`NullPointerException`:
  `Nested JAR URLs are not supported`.
- If the spec *as given* did not start with `jar:` (through the `url:jar:`
  prefix, or leading units ≤ U+0020 before `jar:`, probed `url/fuzz/72`,
  `136`, `2522`): with a spec part that is only a reference, the URL is
  created with a null file and *opening* it later throws
  `NullPointerException: Cannot invoke "String.indexOf(String)" because "spec" is null`;
  otherwise parsing throws (wrapped as above, cause `NullPointerException`)
  `Cannot invoke "String.length()" because "spec" is null` when the part
  starts with `/`, else
  `Cannot invoke "String.lastIndexOf(int)" because "ctxFile" is null`
  **(verify by probe)**.
- The spec part must contain `!/` (the **last** occurrence is used for the
  validity check), else `no !/ in spec` (cause `NullPointerException`).
- The text before that `!/` must itself parse as a URL; a
  `MalformedURLException` there becomes
  `invalid url: <spec part> (java.net.MalformedURLException: <inner message>)`
  (cause `NullPointerException`); other exceptions propagate unchanged.

`URL.toExternalForm()`: `protocol:` + `//authority` (only if non-empty) +
path + `?query` + `#ref`.

## 4. Required behaviour — opening (L2)

Everything below happens at `openConnection()` / `connect()` /
`getInputStream()` before the first byte is read.

- **`mailto:`** → `java.net.UnknownServiceException: protocol doesn't support input`.
- **`jmod:`** → if the external form contains `!/`:
  `java.io.IOException: Can't connect to jmod URL`; otherwise
  `MalformedURLException: no !/ found in url spec:<external form>`.
- **`http:`, `https:`, `ftp:`** and **`file:` with a host** other than
  empty, `~` or `localhost` (ASCII case-insensitive) → network access:
  **froe refuses** (decided).
- **local `file:`** → the `java.io.File` path is the URL path, `%`-decoded
  (§5). The query is not part of the path (`file:/a?x/y` opens `/a`).
  Then, on that path (§6):
  - contains NUL → `java.io.FileNotFoundException: Invalid file path`;
  - empty → `java.io.FileNotFoundException:  (No such file or directory)`
    (message is a space then the parenthesis);
  - a directory (following links) → its listing: entry names sorted by the
    default-locale (`en_US`) `Collator`, stable, each followed by `\n`,
    encoded UTF-8; an unreadable directory →
    `FileNotFoundException: <path> exists, but is not accessible`. froe
    refuses a listing in which two names have equal collation keys (order
    left to the file system);
  - a regular file → its bytes; failures →
    `FileNotFoundException: <path> (<strerror>)` with strerror one of
    `No such file or directory`, `Permission denied`, `Not a directory`,
    `Too many levels of symbolic links`.
- **`jrt:`** (module image of the image's JDK): the URL path must start
  with `/`, else `MalformedURLException: <external form> missing path or /`.
  The first segment after `/` is the module; the rest after the next `/`,
  `%`-decoded (§5), is the resource name. No resource name (`jrt:/`,
  `jrt:/java.base`) → `IOException: cannot connect to jrt:/<module>`. The
  pair is looked up exactly (no normalisation) in the module image; a miss
  → `IOException: <module>/<name> not found`. The bytes come from recorded
  data (`data/image/jrt/`, kept).
- **`jar:`** → the URL's file part is split at its **first** `!/` into the
  jar file's URL and the `%`-decoded entry name (§5). The jar-file URL is
  opened as a `JarFile`:
  - a local `file:` URL (as above, with the query appended to the path)
    opens `new JarFile(new File(decoded path))`. Missing path →
    `java.nio.file.NoSuchFileException: <path>`; permission denied during
    the walk → `java.nio.file.AccessDeniedException: <path>`; a link loop →
    `java.nio.file.FileSystemException: <path>: Too many levels of symbolic links or unable to access attributes of symbolic link`;
    a non-directory on the way → `FileSystemException: <path>: Not a directory`;
    a directory → `FileNotFoundException: <path> (Is a directory)`; an
    existing but unreadable file → `FileNotFoundException: <path> (Permission denied)`;
    a file that is not a zip → the zip exception recorded per file in
    `data/image/jar/opens.txt` (e.g.
    `java.util.zip.ZipException: zip END header not found`);
  - an archive that opens, with no entry name →
    `IOException: no entry name specified` **(verify by probe)**; with an
    entry name → froe refuses (the deployment's archives are not carried);
  - any other jar-file URL (copied to a temp file in Java) → refused.

## 5. Required behaviour — `%`-decoding of URL paths (F2)

- No `%` → unchanged.
- Each maximal run of `%XX` escapes is converted to bytes and decoded as
  **strict** UTF-8. The two characters after `%` are parsed by
  `Integer.parseInt(text, 16)`, so a sign is accepted (`%+4` = 0x04,
  `%-1` = -1 → byte 0xFF); fewer than two characters left, or an
  unparsable pair → `IllegalArgumentException: Malformed escape pair: <whole input>`.
- Bytes that are not well-formed UTF-8 (truncated, overlong, surrogate,
  0xFF …) → `IllegalArgumentException: Error decoding percent encoded characters`.
- Examples (pinned): `%zz` → malformed pair; `%C3` and `%-1` → error
  decoding; `%+41` → U+0004 followed by `1`; `rel%65ase` → `release`.

## 6. Required behaviour — `java.io.File` paths (F1)

- Path strings are encoded with `sun.jnu.encoding` = UTF-8; an unpaired
  surrogate becomes `?`.
- A path containing NUL is invalid: `exists()` is false; opening throws
  `FileNotFoundException: Invalid file path`.
- Normalisation (Javadoc: redundant separators are removed): repeated `/`
  collapse to one; a trailing `/` is removed unless the path is `/`.
  `.` and `..` are **not** resolved by `File`; they are resolved by the
  kernel walk (physical `..`), which is the recorded-image model
  (`custom/image.rs`, kept).
- The empty path: `exists()` is false.
- Relative paths resolve against `/opt/sling`.

## 7. Public references

- RFC 2396 (§2 characters, §3 components, §5.2 resolution, Appendix A
  grammar); RFC 2732; RFC 2373 §2.2.
- Javadoc, Java SE 21: `java.net.URI` (class description incl.
  "Character categories", "Deviations from RFC 2396"; `resolve`,
  `normalize`, `getPath`, `getRawPath`, `toString`), `java.net.URL`
  (`URL(String)`, `toExternalForm`), `java.net.JarURLConnection`,
  `java.net.UnknownServiceException`, `java.io.File` (class description:
  pathname normalisation), `java.lang.Integer.parseInt(CharSequence,int,int,int)`,
  `java.lang.Character.isSpaceChar`, `isISOControl`, `isLetter`,
  `isLetterOrDigit`, `isWhitespace`, `java.text.Collator`.
- POSIX `strerror` texts for glibc (ENOENT, EACCES, ENOTDIR, ELOOP).

## 8. Black-box probe plan

All probes run in the pinned image:
`timeout 300 podman run --rm --pull=never --entrypoint sh apache/sling@sha256:8722cd66… -c 'cd /w && java Probe.java …'`
with a bind-mounted work directory; run network-free (`--network none`).

1. **URI acceptance corpus (U1).** Regenerate
   `tests/fixtures/java-uri-verdicts.tsv`: for each input (UTF-16 units in
   hex), print `true` if `new URI(s)` returns, `false` on
   `URISyntaxException` **or** `NumberFormatException` (also print which,
   to confirm the NFE cases). Extend the corpus with: every single
   BMP code unit alone and after `a:`/`//h/`/`?`/`#`; lone surrogates;
   every ASCII punctuation in each component; ports 0, 2147483647,
   2147483648 with and without other non-registry characters in the
   authority; IPv6 forms (all `::` placements, 7/8/9 groups, embedded IPv4
   with 0–255/256/huge parts, scopes empty/valid/invalid); hostname
   label rules (`a-.b`, `1.2.3`, `a.1b`, trailing dot).
2. **getPath decoding (U2).** For random `%HH` sequences (valid UTF-8, all
   truncations, overlongs, surrogates, 5/6-byte forms, mixed with ASCII),
   print `getPath()` as UTF-16 hex; also print `getScheme()`. Compare
   whole-string with the implementation.
3. **resolve/normalize (U3).** Bases: `file:///work/dir/hyph.xml`,
   `file:/opt/sling/`, `http://u@[::1]:8080/a/b`, `x:/a`, `a/b`, `a`,
   registry authorities, empty port `http://h:/a`. Children: the
   identifiers in `system_id.rs` tests plus `..` chains, `//` runs, `.`
   tails, colon-first relative segments, fragment-only with equal/unequal
   fragments, query-only. Print `base.resolve(child).toString()`.
4. **new URL (L1).** For each spec in the `url.rs` tests and a generated set
   (protocol case/Unicode letters, `url:` prefix, whitespace trims, `#`
   positions, `@` counts, bracket hosts, ports with Unicode digits/signs/
   overflow, `jar:` nesting and `!/` placement, `mailto:` blanks), print
   the exception chain (`class: message | cause class: message`) or
   `getProtocol/getAuthority/getHost/getPort/getPath/getQuery/getRef` and
   `toExternalForm`.
5. **openConnection (L2).** As the Sling user (uid 999) in `/opt/sling`,
   for local `file:`, `jrt:`, `jar:file:`, `mailto:`, `jmod:` URLs, print
   the exception chain or the first 64 bytes; for directories print the
   whole listing. Include `jar:file:<zip>` without an entry.
6. **ParseUtil decoding (F2)** through `file:` URLs: every `%` pair over
   `[0-9A-Fa-f+-]` and non-hex, every invalid UTF-8 class.
7. **File (F1).** Existing fixture `image-file-exists.txt`
   (`ImageFiles.java`/`FileExists`): 659 names; extend with NUL, lone
   surrogates, repeated/trailing slashes.

## 9. Existing froe tests and fixtures that must keep passing

- `crates/froe/src/java/net/tests.rs` (`uri_values_meet_oaks_verdicts`),
  fixture `crates/froe/tests/fixtures/java-uri-verdicts.tsv` (1,505 JDK
  verdict lines, 1,520 lines with comments), and the WP12 probe corpora in
  the same tests.
- `crates/froe/src/tika/mime/uri.rs` test
  `names_come_from_the_decoded_path_or_the_whole_text`;
  `crates/froe/tests/tika_mime_tests.rs` and the `mime`/`detect`
  fixture packs (`tests/fixtures/tika/mime.zip`, `detect.pack.zip`).
- `.../hyphenation/xml/system_id.rs` tests (three groups of expansions).
- the URL cases of `java/net/tests.rs` (every pinned message above; the
  R38 port `.../hyphenation/xml/url.rs` and its tests were deleted in WP12).
- `.../hyphenation/xml/image_cases.rs`, `vector_cases.rs`, `sweep.rs`,
  fixtures `tests/fixtures/lucene-custom-analysis/hyphenation-xml.inputs.txt`,
  `hyphenation-xml.expected.txt`, `hyphenation-xml-image-files.expected.txt`.
- `crates/froe/src/index/lucene/analysis/custom/image.rs` tests,
  `image_files.rs` via `mapping-image-files.*` and `image-file-exists.txt`.
- CND/template URI validation tests under `crates/froe/src/writer/content_edit/system/`.

## 10. Acceptance criteria

1. One URI parser module, written from this spec and the public documents,
   replaces `java/uri.rs`, `tika/mime/uri.rs` and `hyphenation/xml/java_uri.rs`
   (or three thin adapters over it), with no JDK-derived mask tables.
2. All tests in §9 pass unchanged.
3. The regenerated, extended corpora of probes 1–6 (each ≥ 5,000 inputs,
   with their generator and the image's outputs committed as fixtures)
   match exactly.
4. Network and non-built-in protocols remain refusals, never attempted.
