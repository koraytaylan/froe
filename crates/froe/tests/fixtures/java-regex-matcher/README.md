# `java.util.regex.Matcher` vectors

`java-regex-matcher.tsv` records what a reused `java.util.regex.Matcher`
answers on the pinned Sling image's JVM (Temurin 21.0.10): successive
`find()` group spans, `matches()`, `find(int)`, the named-group accessors,
`replaceAll` / `replaceFirst` with replacement strings that exercise every
`$n`, `${name}` and `\` rule and exception, and the accessors' exceptions.
`crate::regex::matcher_tests` replays it; `docs/clean-room/spec-java-regex.md` §10
is the specification it checks.

The file format is documented at the top of `MatcherVectors.java`, which
holds the patterns, inputs and replacements. To regenerate (needs podman
and the image; nothing else is mounted, and the container runs offline):

```sh
./run.sh MatcherVectors > java-regex-matcher.tsv
```
