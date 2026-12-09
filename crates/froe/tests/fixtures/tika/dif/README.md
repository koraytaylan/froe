# `dif` vectors (application/dif+xml → `dif.DIFParser`)

304 inputs: DIF records (pretty-printed and compact; Entry_ID/Entry_Title, Data_Set_Citation, Parameters, Keyword, Spatial_Coverage with the four bounding coordinates and altitudes, Summary/Abstract), edge cases (`e*`, e.g. containers without character data, which make the parse throw) and 110 fuzzed mutations.

Files (in `../dif.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`).

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 2) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/dif-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected` files were packed, flattened, into `../dif.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../dif.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
