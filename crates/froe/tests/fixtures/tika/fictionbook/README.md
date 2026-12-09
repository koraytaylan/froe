# `fictionbook` vectors (application/x-fictionbook+xml → `xml.FictionBookParser`)

306 inputs: FB2 documents (description/title-info, sections, poems, epigraphs, notes bodies) with base64 `<binary>` embedded documents of many types (png, jpeg, text, xml, html, rtf, unknown, missing id/content-type, empty, invalid base64), edge cases (`e*`) and 110 fuzzed mutations.

Files (in `../fictionbook.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`).

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 1) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/fictionbook-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected` files were packed, flattened, into `../fictionbook.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../fictionbook.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
