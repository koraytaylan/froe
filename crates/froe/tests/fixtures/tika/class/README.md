# class vectors

The corpus for `asm.ClassParser` (`application/java-vm`, ASM 9.9.1), checked by `tests/tika_misc_tests.rs` from `../class.zip`.

Class files javac 21 compiled from `gen_class.py sources <dir>` at
`--release` 8, 11, 17 and 21 (plain classes with constants of every type,
interfaces, enums, annotations and type annotations, records and sealed
types — which fail under the visitor's ASM7 API —, the default package,
generics, lambdas, a module-info), 60 classes sampled from each of the
image's `tika-core-1.28.5.jar` and `commons-io` jar, and seeded mutations
and truncations. Compile in the image with
`javac -nowarn --release <r> -d classes/<r> src/<File>.java src/Ann.java`
for each source and release (records, sealed and `Main` from 17).

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_class.py corpus <classes-dir> <jar>... <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/class` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../class.zip mut=2 real=2`; the archive thins some kinds to every n-th vector (`mut=2 real=2`) to keep the fixtures small.

## Dynamic constants and attribute cycles

`../class-asm.zip` holds `gen_asm.py`'s classes (`python3 -I gen_asm.py <out>`): `dNN`, a static field whose `ConstantValue` is constant pool entry NN (dynamic constants nested, with a null-string or non-handle bootstrap method, an index past the `BootstrapMethods`, one among its own arguments, an `Integer`, a null string); `kN`, class attributes cycling through an unknown attribute and a `Deprecated` one whose length points back (65 535, 65 534 and 3 iterations); `fN`, a field whose attributes cycle so that an even count ends on a phantom second field and an odd one past the end. The expected results come from `Probe.java`: `ClassParser` over a `ByteArrayInputStream` in the pinned image, with the four `X-Parsed-By` values the dispatch adds.
