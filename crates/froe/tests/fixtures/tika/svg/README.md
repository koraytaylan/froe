# `svg` vectors (image/svg+xml → `xml.DcXMLParser`)

124 inputs: real-world-shaped SVGs (title, desc, text/tspan, CSS in CDATA, RDF/Dublin Core metadata, DOCTYPE) plus 40 fuzzed mutations.

Files (in `../svg.zip`): `NAME.bin` input, `NAME.type` Content-Type, `NAME.expected` the image's result
(see `../README.md`), `NAME.meta` the metadata names and value counts after the parse.

## How generated

    python3 -I gen_docs.py <work>/xml/docs       # writes every corpus of gen_docs.py; deterministic:
                                                 # random.Random(20261210 + 0) for this one
    # <work> = the directory the Sling container mounts at /corpus; then, per subdirectory:
    sling.sh extract xml/docs/svg-NN -1 1         # writes .expected and .meta (see ../README.md)

and the `.bin/.type/.expected/.meta` files were packed, flattened, into `../svg.zip`
with `python3 -I ../xml/zip_vectors.py <dir> ../svg.zip` (sorted names, fixed dates).
`gen_docs.py` is the same file in every directory it generated.
