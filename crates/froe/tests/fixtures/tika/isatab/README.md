# ISA-Tab vectors (`isatab.ISArchiveParser`)

300 inputs, `NNNN.bin` with `NNNN.type` (`application/x-isatab`), sometimes
`NNNN.encoding`, and `NNNN.expected`, the image's result (format:
`../README.md`). Written by `../mif/gen_mif_isatab.py` (see
`../mif/README.md`): tab-separated study tables, a fifth with an HTML
`<meta charset>` or a near miss, a quarter mutated; then
`sling.sh extract docs/isatab -1 1` in the running pinned image.

Every input throws `TikaException` after the heading `STUDY null` — the
`<meta charset>` ones included, since the default configuration's encoding
detector under `OSGi` finds nothing.

## Packing

The vectors are stored as `../isatab.zip` (deflated, sorted, fixed timestamps:
`python3 -I mkzip.py <dir with the vectors> ../isatab.zip`), which `tests/tika_leaf`
reads; only this README and the generators stay loose.
