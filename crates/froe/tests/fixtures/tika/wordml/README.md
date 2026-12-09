# `wordml` vectors (application/vnd.ms-wordml → `microsoft.xml.WordMLParser`)

301 inputs: Word 2003 XML (o:DocumentProperties, w:body, paragraphs, runs, tabs, breaks, tables, hyperlinks, fields, footnotes, lists, nested w:p, w:pict/w:binData/v:imagedata embedded images, docOleData), edge cases (`e*`) and 110 fuzzed mutations.

Files (in `../wordml.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`).

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 3) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/wordml-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected` files were packed, flattened, into `../wordml.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../wordml.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
