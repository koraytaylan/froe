# Clean-room spec: JDK class-name validation and platform-loader lookups, as froe's OSGi class-path model needs them

Behavioural specification for the JDK 21 parts of froe's model of
`oak-lucene`'s bundle class loader in the pinned image
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10, HotSpot, linux/amd64). The OSGi delegation rules
themselves are Apache Felix 7.0.5 (Apache-2.0) and the bundle/class tables
are recorded from the running framework (data, kept); neither is
specified here beyond what is needed to place the JDK parts.

JDK origins being replaced (headers checked on `jdk-21.0.10-ga`):
`java.base/share/native/libjava/Class.c` and `check_classname.c`
(GPLv2+CE), `hotspot/share/classfile/systemDictionary.cpp` (**GPLv2 only,
no Classpath Exception**), `jdk/internal/loader/BuiltinClassLoader.java`
(GPLv2+CE).

## 1. Scope

| Surface | froe module | Consumers |
|---|---|---|
| S1. What `Class.forName(name, true, loader)` does with the name *before* any class loader is consulted: rejection with `ClassNotFoundException(message)`, array-name handling | `crates/froe/src/index/lucene/analysis/custom/osgi/class_name.rs` | `osgi::for_name` / `find_class`, used for the `class` form of analyzers/tokenizers/filters (`custom/analyzers/mod.rs`), language filters, synonym `format`, payload encoders |
| S2. Which JDK classes and resources the **platform** class loader (the bundle loader's parent for boot-delegated packages) and the system bundle's path find | `osgi/mod.rs` (`builtin_resource`, `jdk_class`), tables `custom/data/jdk/osgi-classes.txt`, `osgi-files/` | `osgi::resource` (`ClassLoader.getResourceAsStream`, used by `custom/resources.rs` and the hyphenation reader's bundled DTD lookup) |
| S3. `Class.toString()`, `NoClassDefFoundError` shape | `osgi/mod.rs` | `find_class`'s `ClassCastException: class X` / `interface X` |

## 2. Required behaviour

### 2.1 Name checks before loading (S1)

Input: the requested name as a Java string (iterate UTF-16 code units).
Apply in this order; the first failing check gives
`java.lang.ClassNotFoundException` with the stated message:

1. **Contains `/`** → rejected; message = the name **as given**.
2. Replace every `.` by `/` (the "slashed" name). Then the slashed name must
   be a valid JVM binary name, else rejected with message = the **slashed**
   name:
   - **Not starting with `[`**: one or more identifiers separated by single
     `/`. An identifier is a non-empty run of code units other than
     `.`, `/`, `;`, `[` (JVMS §4.2.1 unqualified names). So: empty name,
     leading `/` (from a leading `.`), `//` (from `..`), `;` or `[`
     anywhere → rejected. **A trailing `/` (from a trailing `.`) is
     accepted** (`a.` is accepted and handed to the loader as `a.`).
   - **Starting with `[`**: a field descriptor (JVMS §4.3.2) that spans the
     whole name: 1–255 `[` followed by one of `Z B C S I F J D`, or by `L`,
     a binary name as above (identifiers separated by single `/`), and `;`.
     `V` is not allowed; more than 255 dimensions → rejected; anything
     after the descriptor → rejected. (`[Ljava.lang.String` → message
     `[Ljava/lang/String`; `[Lorg/apache/X;` is rejected by step 1 with the
     name as given.)
   - **NUL quirk:** a U+0000 code unit *resets* the "previous character"
     notion to "at start": `x\u0000` is rejected (looks like an empty
     identifier at the end), while `a\u0000b` is accepted. Probed
     (`names`, `nul/*`): a `/` (from `.`) may not follow a NUL (`a\0.b`
     and `\0.a` are rejected) and the name may not end at one (`x\0`,
     `a.\0`); anything else may follow it (`\0a`, `a\0\0b`). The same
     holds inside `[L…;`, whose element may also end in `/` like a plain
     name (`[La.;` asks the loader for `a.`). Every unit other than `.`,
     `/`, `;`, `[` is an identifier unit, lone surrogates and spaces
     included.
3. **Too long:** if the slashed name's length in *modified UTF-8* (JVMS
   §4.4.7: U+0001–U+007F one byte, U+0000 and U+0080–U+07FF two bytes,
   other units — surrogates individually — three bytes) exceeds 65,535,
   rejected with a message built as follows: the bytes of
   `Class name exceeds maximum length of 65535: ` followed by the slashed
   name in modified UTF-8, **cut to the first 1,023 bytes**, then turned
   back into a string by a lenient decoder: each well-formed 2-byte or
   3-byte sequence becomes its unit; any other byte becomes the character
   with that byte's value (Latin-1 style) and decoding resumes at the next
   byte, except at the cut: when the cut leaves the first two bytes of a
   three-byte sequence (`E4 B8`), the lead byte becomes its character and
   the rest is dropped, so the message ends in U+00E4 alone (probe
   `names`, `length/3/pad-2/*`, `length/3s/pad-2/*`). Example
   (pinned): 21,846 × U+4E2D gives the prefix, 326 × U+4E2D and a final
   U+00E4 (from the cut lead byte `E4`). A name of exactly 65,535 bytes is
   accepted.
4. Accepted names:
   - array of a primitive → a class loads, no loader involved;
   - array of `L…;` → the element class (the descriptor's binary name with
     **the original dots**, i.e. taken from the name as given) is loaded
     through the loader **without initialisation**; if that fails the
     failure propagates; otherwise the array class loads;
   - otherwise → the loader is asked for the name as given (dots), with
     initialisation.

### 2.2 Platform/boot loader lookups (S2)

Model of `ClassLoader.getResource`/`loadClass` on JDK 21's built-in
loaders as seen through boot delegation. Public references: the
`java.lang.ClassLoader` Javadoc ("Run-time Built-in Class Loaders":
bootstrap, platform, system), `java.lang.Module.getResourceAsStream`
Javadoc (encapsulation of non-class resources in packages that are not
open), JEP 261 (resource encapsulation). Observable rules:

- **Classes**: any class of any module in the boot layer is loadable by
  the platform loader's delegation (boot and platform modules directly;
  the recorded table lists every class with its defining loader:
  `b` boot, `p` platform, `a` application). The table is the source of
  truth (data, kept). It records only the packages `oak-lucene`'s loader
  reaches: the platform loader also finds class files of packages it
  leaves out (e.g. `javax.crypto`), none of them reachable from
  `oak-lucene` (probe `resources`).
- **Resources** (name given as a path; the package is the part before the
  last `/`, with `/` → `.`):
  - a resource **in a package of a named module**: found only if it is a
    `.class` file of a class that exists, or if the package is **open** to all modules (the table marks
    them: `sun.misc` and `sun.reflect` of `jdk.unsupported`; froe's model
    answers only `.class` files there; probed (`resources`, `odd/19`–`22`):
    these packages hold no other file);
    any other file in a package is **not found** (encapsulated);
  - a resource **outside every package** of the module (a "misc"
    resource, e.g. under a directory name that is not a package): found.
    Through the platform loader these include every module's
    `module-info.class`, `java.base`'s
    `META-INF/services/java.nio.file.spi.FileSystemProvider` and
    `com/sun/java/swing/plaf/gtk/resources/metacity/SwingFallbackTheme/metacity-1/metacity-theme-1.xml`
    (`java.desktop`, boot loader; bytes carried as data) (probe
    `resources`, `odd/17`). From `oak-lucene`'s loader the services file
    is unreachable (`META-INF.services` is neither boot-delegated nor
    wired to the system bundle) and the root package goes to
    `oak-lucene`'s own jar; froe answers `module-info.class` and does not
    carry the services file;
  - a **directory** name (trailing `/`, or a package directory) is never
    found;
  - the platform loader's search covers boot and platform modules only;
    the application loader's search (reached through the system bundle's
    path) adds application modules and then the class path;
  - a leading `/` is **not** stripped by these loaders: `/java/lang/Object.class`
    is not found there (Felix strips one leading `/` only for its own
    bundle-jar lookups).
- What a found `.class` resource reads as matters only for its first four
  bytes `CA FE BA BE`.

### 2.3 Strings (S3)

- `Class.toString()`: `interface <binary name>` for interfaces (and
  annotation types), otherwise `class <binary name>` (Javadoc of
  `Class.toString`). Array and primitive forms are not needed.
- `NoClassDefFoundError` for a class whose linking needs a missing class:
  message = the missing class's **internal** (slashed) name; cause = the
  `ClassNotFoundException` that loading that class gave.

## 3. Public references

- JVMS (Java SE 21) §4.2.1 (binary class and interface names), §4.3.2
  (field descriptors, 255-dimension limit in §4.4.1/§4.10), §4.4.7
  (modified UTF-8), §4.11 (constant-pool `u2` length → 65,535).
- Javadoc: `java.lang.Class.forName(String, boolean, ClassLoader)`,
  `Class.toString`, `java.lang.ClassLoader` (built-in loaders, delegation,
  `getResource`), `java.lang.Module.getResourceAsStream`, JEP 261.
- OSGi Core R7 §3.9.3 (boot delegation), Felix 7.0.5 source (Apache-2.0;
  the delegation order is Felix's and may be read freely).

## 4. Black-box probe plan

Run in the pinned image (`--rm --network none`).

1. **Name checks** (plain `java Probe.java`, application loader — the
   pre-loader checks do not depend on the loader): for each name print
   `Class.forName(name, false, loader)` outcome: loaded/array or the
   exception class and message as UTF-16 hex. Corpus: all single code
   units in a template `a<U>b`, `<U>`, `a<U>`, `<U>a` (BMP incl. NUL,
   `.`, `/`, `;`, `[`, surrogates); `..`, leading/trailing dots; array
   descriptors with every letter A–Z, 0/1/254/255/256 dimensions, `L`
   forms with/without `;`, with dots or slashes, trailing junk; lengths
   around 65,535 bytes built from 1-, 2- and 3-byte units, and cut points
   landing inside every sequence position (to pin the 1,023-byte cut and
   the lenient decoding).
2. **Platform resources**: from a class loaded by a loader whose parent is
   the platform loader (an `URLClassLoader(new URL[0], ClassLoader.getPlatformClassLoader())`),
   `getResource` for: every `.class` in `osgi-classes.txt`, each module's
   non-class files (from `jrt:/` listing), directory names, misc
   resources, names with leading `/`, the empty name. Compare with the
   recorded table (`gen-osgi/`).
3. The full OSGi probe (`tests/fixtures/lucene-custom-analysis/gen-osgi/`,
   `probe.jsp` inside the running Sling) remains the end-to-end oracle.

## 5. Existing froe tests and fixtures that must keep passing

- `crates/froe/src/index/lucene/analysis/custom/osgi/class_name.rs` tests
  (`names_the_image_rejected_before_its_loader`,
  `a_name_too_long_for_a_symbol_has_hotspots_cut_message`).
- `crates/froe/src/index/lucene/analysis/custom/osgi/tests.rs`.
- `crates/froe/tests/lucene_analysis_tests.rs` families using
  `tests/fixtures/lucene-custom-analysis/classpath-resolution.inputs.txt`
  / `.expected.txt` (1,377 cases from the OSGi run) and every family
  resolving `class` names.

## 6. Acceptance criteria

1. `osgi/class_name.rs` is re-implemented from §2.1 (no JDK/HotSpot
   structure: no "skip over field name/signature" routines mirrored, no
   HotSpot UTF-8 routine transliterated) and the JDK resource rules of §2.2
   are expressed over the recorded tables.
2. All tests in §5 pass unchanged.
3. Probe corpus 1 (≥ 3,000 names, generator and outputs committed) and
   probe 2 match exactly.
