# `spreadsheetml` vectors (application/vnd.ms-spreadsheetml → `microsoft.xml.SpreadsheetMLParser`)

296 inputs: Excel 2003 XML (DocumentProperties, Worksheet ss:Name, Table, Row, Cell with ss:HRef, Data of all types, Comment, html-formatted ss:Data), edge cases (`e*`) and 110 fuzzed mutations.

Files (in `../spreadsheetml.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`).

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 4) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/spreadsheetml-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected` files were packed, flattened, into `../spreadsheetml.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../spreadsheetml.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
