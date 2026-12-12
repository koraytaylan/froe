# Scope — Plan 0013

> `froe query REPO STATEMENT` returns exactly what `QueryManager.createQuery(statement, language).execute()` returns to an admin session of Oak 1.90.0 inside the pinned `apache/sling:14` image over the same store: rows, row order, column names and values, `jcr:score`, excerpts, facets, spellcheck and suggest rows, `EXPLAIN` and `MEASURE` text, and — when Oak refuses — the exception class and message the JCR caller sees. It never writes and never takes the lock.

## Why this plan

froe reads every index Oak keeps and, since plans 0007 to 0012, rebuilds and maintains them; nothing yet *answers a query* from them. Oak's answer is a function of the store and the JDK, not of the running JVM (the specifications list the few exceptions), so it can be reproduced offline. Three specifications, written against the `jackrabbit-oak-1.90.0` tag and Lucene 4.7.2, settle the behaviour:

| Area | Specification | Cited as |
| --- | --- | --- |
| Languages: SQL-2 and SQL-1 tokenizer and grammar, XPath → SQL-2, full-text grammar, AST texts, normalisation, columns, limits, error texts | [`query-languages.md`](../../analysis/query-languages.md) | QL §n |
| Engine: candidates and selection, filters, node-type sets, index choice, traversal, ordering, distinct, unions, joins, `EXPLAIN`/`MEASURE` | [`query-engine.md`](../../analysis/query-engine.md) | QE §n |
| Indexes: property, unique, node type, reference, counter estimates; Lucene planning, query construction, the `StandardQueryParser` slice, Lucene 4.7.2 scoring, collectors and paging; excerpts, facets, spellcheck, suggest, similarity, native | [`query-indexes.md`](../../analysis/query-indexes.md) | QI §n |

## In scope

- **Languages.** `JCR-SQL2`, `sql` (JCR 1.0) and `xpath`, each with the `-noLiterals` variant; Oak's tokenizers, grammars and every `ParseException`/`InvalidQueryException` text (QL §3–§7, §13); `ISO9075`; the XPath statement optimisation with the image's settings (QL §7.8); bind variables; `OPTION(…)`.
- **Values.** `ValueConverter`, `PropertyValue.compareTo`, `BigDecimal` literals, ISO-8601 dates, `LIKE`, the full-text expression grammar and its no-index evaluation (QL §8, §11).
- **Engine.** `simplify`, OR → UNION alternatives and their selection, push-down, node-type sets, filters and their string forms, index selection with Oak's tie rules, `OPTION(INDEX NAME|TAG)`, traversal, joins (inner and outer, greedy order), the in-memory comparator, distinct, offset and limit, explicit and alternative unions, the read and memory limits at the same row as Oak, `EXPLAIN`, `EXPLAIN MEASURE`, `MEASURE`, the query validator (QE §2–§12).
- **Property family.** `PropertyIndex` (mirror and unique), `NodeTypeIndex`, `ReferenceIndex` and counter-based estimates, with Java hash-set order and map-record child order replayed (QI §2).
- **Lucene.** Definition discovery and the `FulltextIndexPlanner` gates and cost, the non-full-text request, the full-text request through a port of the `lucene-queryparser` 4.7.2 standard parser, sorting, paging in Oak's batches, path transformation, the hybrid `:property-index`, compatVersion 1 through `AggregateIndex(LuceneIndex)` (QI §3–§4); a Lucene 4.7.2 search reader (postings, positions, offsets, norms, doc values, stored fields, live docs, several segments) and `DefaultSimilarity` scoring bit-exact with Java `float`/`double` evaluation, both collectors, `searchAfter` and `oak:scoreExplanation` (QI §5).
- **Auxiliary results.** Excerpts (postings highlighter, fallback highlighter, `SimpleExcerptProvider`), facets (with union merging), spellcheck, suggest, `rep:similar` (MoreLikeThis and feature vectors), `native('lucene', …)` through the classic parser (QI §6).
- **Interface.** `froe::query` library API; `froe query` with text and JSON output under the [output contract](../../cli-output.md); a user guide.
- **Proof.** The interop query probe extended to every language, multi-column rows and exceptions; the specifications' open questions settled against the image; every interop case of QL §14, QE §14 and QI §8 compared row for row; the phases joined to `interop_full`; guard neutralization; a frozen review.

## Decisions taken

- **The session is admin, without namespace remappings** (QE §12). No option selects another principal.
- **The JVM is the image's, restarted on the store** (QE §13, QI §7): no NRT or hybrid in-memory documents, no bad-index marks, no mid-query searcher swap, every `FT_OAK-*` toggle off, every `oak.*` system property at its default, `booleanClauseLimit` 1024, and the image's default locale and time zone (pinned once by task 1349 and recorded in the specifications). The query validator uses the patterns in the store now (QL §13.3).
- **Command-line shape.** `froe query [--language sql2|sql|xpath] [--no-literals] [--limit N] [--offset N] [--bind NAME=VALUE | --bind NAME=TYPE:VALUE] [--format text|json] [--data-store DIR] REPO STATEMENT`. Standard output is data only: the column names, then one line per row; text output tab-separates values, escapes `\t`, `\n` and `\\`, prints a null as `\N` and joins multi-valued values with a space as `Row.getValues` does (QL §12.9); JSON output is one object per line with typed values and real nulls. An Oak exception goes to standard error as the JCR caller would print it (`<class>: <message>`, QL §1.3) with a distinct exit code; rows already produced stay on standard output, because Oak raises the read limit after the rows before it (QL §13.1).
- **Deviation, documented at its site:** a Lucene search is never abandoned after three minutes (`oak.lucene.loadDocsStop`, QE §13.5).
- **Refused, by name, because Oak's own outcome depends on its JVM rather than the store:** `R-query-stack-depth` — a statement, full-text expression or Lucene query nested past a fixed depth below the image JVM's observed overflow (Oak's answer is a `StackOverflowError` whose depth is the thread stack's); `R-query-heap` — a statement whose conversion or evaluation needs more memory than the image JVM's heap, at a fixed bound below the image's observed failure (Oak's answer is an `OutOfMemoryError` whose point depends on the heap size), such as a chain of XPath path unions that multiplies the converted statement, or a property index's `:index` whose node records form a cycle (a corrupt store) that the mirror walk follows lap after lap — keeping a longer path per lap until the image's heap runs out, or reaching no `match` on a lap that pruning can no longer cut, which the image walks without end (`tests/fixtures/query-review-1375-3/out/cycle-*.tsv`); a cycle whose laps reach the read limit first fails as Oak does; `R-query-external-blob` — index files or properties held in an S3 or Azure blob store (a FileDataStore is read through `--data-store`); `R-query-file-persistence` — a Lucene definition with `persistence=file`, no `:data` and a non-empty `path`, which Oak opens only if that path exists on its own JVM's file system (a deployment fact the store does not hold). Every other input is answered.
- **No partial features.** Until `wire-the-query-api` lands, `froe::query::run` returns `QueryError::not_built`, which the command prints as a refusal; when the plan closes nothing returns it, and no feature answers with a guess.

## Out of scope

- Writing anything: `froe query` takes no lock and creates no file.
- Non-admin sessions, session-local namespace mappings, `getSize()` (the JCR API's count), the JCR-JQOM object model, Elasticsearch indexes (not in the image), and Oak instances configured differently from the pinned image.
