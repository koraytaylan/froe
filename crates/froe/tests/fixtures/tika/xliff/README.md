# `xliff` vectors (application/x-xliff+xml → `xliff.XLIFF12Parser`)

297 inputs: XLIFF 1.2 (several files, headers, groups, trans-units with source/target/seg-source/mrk/g/x/bx/ex/ph/it, notes, alt-trans, xml:lang), edge cases (`e*`) and 110 fuzzed mutations.

Files (in `../xliff.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`).

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 5) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/xliff-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected` files were packed, flattened, into `../xliff.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../xliff.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
