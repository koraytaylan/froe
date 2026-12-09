# Lucene 4.7.2 language-analysis vectors

What the pinned image's own classes make of generated inputs, for
`tests/lucene_language/` to replay through froe's port
(`crates/froe/src/index/lucene/analysis/language/`,
`docs/analysis/lucene-language-analysis.md`).

## How they were generated

`LanguageJudge.java` (this directory) runs inside the pinned Sling image,
offline, against the image's own jars — `oak-lucene-1.90.0.jar` embeds
`lucene-core` and `lucene-analyzers-common` 4.7.2:

    podman run --rm --network none --user 0 --entrypoint /bin/sh \
      -v <work>:/work:z \
      docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
      -c 'CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":"); cd /work && \
          mkdir -p classes && javac -nowarn -cp "$CP" -d classes LanguageJudge.java && \
          java -Xss64m -cp "classes:$CP" LanguageJudge jobs.tsv'

`<work>` holds the judge, a `jobs.tsv`, the input files the jobs name, and
a `resources/` directory (this directory's `resources/`). Each group's
`gen_<group>.py` writes that group's inputs and jobs deterministically
(fixed seeds; the word lists it samples are cited in the group's
README), and the outputs are copied here under `<group>/`.

## Storage

The data files are kept compact: `compact.py pack .` bundles each
subdirectory's data files (all but `*.py`, `*.java`, `*.md`) into that
subdirectory's `data.z`, one zlib stream of `<relative path> TAB <length>
LF <bytes>` entries, and `compact.py unpack .` restores them byte for
byte. Nothing is dropped or digested: the tests
(`tests/lucene_language/inflate.rs`, also compiled into the crate's unit
tests) read a file by its path as before, from the bundle when it is not
on disk. The paths the READMEs name (`<group>/<file>.tsv`, `resources/…`)
are bundle entries. To regenerate: `unpack`, run the judges and
generators, then `pack`.

## Format

One job per file. The first line is

    job <kind> <target> <params>

where `kind` is `filter` (target: an SPI factory name, or several
joined by `>` for a chain whose params carry the factory's index,
`0.articles=…`; params: `k=v`
pairs joined by `|`, with `%7C`, `%3D`, `%25` escaping `|`, `=`, `%`;
`luceneMatchVersion=LUCENE_47` is added unless given, and the value
`<absent>` removes it) or `analyzer` (target: a class name; params:
`version=…`, optionally `stopwords=<resource>`).

Then, per case:

    in    <the input line, as the judge read it>
    token <term as UTF-16 hex, four digits a unit> <posInc> <posLen> <start> <end> <type> <keyword 0|1>
    …
    end   <final posInc> <final offset>

or `error <exception class> <message>` where Lucene threw — after the
tokens the stream gave before it, or directly after the `job` line when
building the factory threw.

A filter job's input line is one stream for the judge's preset
tokenizer: TAB-separated tokens, each `[!]text[@@type]` — `!` sets the
keyword attribute, `@@type` the type (default `word`; interned, as a
real tokenizer's literal types are, which `CJKBigramFilter` compares by
identity) — placed one
space apart from offset 0 with increment 1, and `end()` reporting the
offset after the last token. An analyzer job's input line is one text.
Text escapes: a backslash followed by `\`, `t`, `n`, `r`, or `u` and
four hex digits for one UTF-16 unit (lone surrogates allowed).

The factory chain is built once per job and reused across its cases, as
Oak reuses an analyzer's components across values.
