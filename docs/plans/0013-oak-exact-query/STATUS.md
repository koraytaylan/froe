# Plan 0013 — Oak-Exact Query — 📝 Planned

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** 📝 Planned.
- **Goal:** `froe query` returns, for every JCR-SQL2, XPath and SQL statement, exactly what Oak 1.90.0 returns to an admin session in the pinned Sling image — rows, order, columns, scores, excerpts, `EXPLAIN`/`MEASURE` and errors — read-only, from the store's own indexes as Oak chooses them.
- **Root cause:** froe reads, rebuilds and maintains every index Oak keeps but cannot answer a query from them.
- **Approach:** three source-cited specifications (`query-languages.md`, `query-engine.md`, `query-indexes.md`); four tasks freeze the cross-track interfaces and nine layout tasks create the module trees, then tasks of at most six owned files run in parallel tracks (languages, values, engine, property family, Lucene reader and scoring, Lucene query side, auxiliary features, CLI, interop), the open questions settled against Oak early, five interop phases, guard neutralization, the full chain and a frozen review.
- **Progress:** 0/75 tasks done; 0 blocked; 0 dropped.
- **Integration:** `planned`; run —; base `develop` @ `f3b6186`; validation base —; mode —; final integration —.
- **Exceptions:**
  - **Interface notes carried to later tasks** (from 1305, `5dadaa50`):
    - `TermsEnum::term` was added.
    - `Weight::scorer` shares the leaf's lifetime.
    - The doc-values signatures were filled in from Lucene 4.7.
    - Postings skip deleted documents, because `Weight::scorer` takes no `acceptDocs`.
  - **Open, owned by the named task:**
    - No `Regexp` query variant, though both parsers accept `/regex/` (1350, 1351).
    - `getIndexedFields` for the reference constraint (1342, 1355).
    - The `Collector::set_scorer` lifetime (1348).
    - A `RowSink` I/O error has no path back through `run` (1365, 1366).
    - Which `IllegalArgumentException` subclasses QL §1.3 wraps beyond `NumberFormatException` (1318).
  - **From 1301 (`ca4c5b66`):**
    - `query::model::values::PropertyValue` is a placeholder; 1306 replaces it with `values.rs`, keeping `Debug`, `Clone` and `PartialEq`.
    - 1366 now also depends on 1306, for typed `--bind` values.
    - Refusals use the code `not-built` and display as `<rule>: <message>`.
  - **From 1302 (`6936b961`):**
    - `GenericJavaHashMap`/`Set`, `JavaLinkedHashSet` and `JavaListValuedHashMap` landed, probe-proved for Comparable and non-Comparable keys.
    - **Decision (thread-race policy, applied to identity hashes):** non-Comparable keys that tie in a tree slot are ordered by the JVM's identity hashes in Oak, which vary from run to run, so any relative order is a real Oak outcome. froe produces its one fixed order and does not refuse. The case is reachable only when nine or more keys share a slot of a table of 64 or more slots, and some share a hashCode. The sites are 1306, 1319, 1320 and the union/`IN` code; each documents this at its site.
    - 1318 confirms which commons-collections version the image bundles; `ArrayListValuedHashMap` was ported from master.
  - **From 1303 (`a73f76b0`):**
    - The planner helpers have landed: `are_all_descendants_included`, the value-pattern query reads, `longest_prefix`/`prefix_for_like` over UTF-16 units, `estimated_node_count_as_oak`, `PlannerPropertyFields` and `planner_definition_entries`.
    - `longest_prefix` takes neutral restriction types; 1336 adapts 1306's `PropertyRestriction` to them.
    - **For 1336:**
      - check `ValuePattern::compile_error()` where Oak builds `PropertyIndexPlan`;
      - reproduce Oak's lazy NullPointerException for a single non-STRING prefix value, if the planner can ever see one;
      - `approximate_count_sync` and `combined_count` treat an unconvertible value as 0 or absent where Oak's `getValue(LONG)` throws, so the query path must throw as Oak does.
    - **For 1337:** confirm that the node-type and reference planners enumerate `/oak:index` in raw stored order too.
  - **From 1343 (`c8823147`):**
    - No Oak 1.90.0 path builds a `null` boolean clause; the evidence is in QI §4.7, so the frozen `clauses` stands.
    - **Owners:**
      - 1345/1348 supply the real multi-term rewrite hook.
      - 1355/1356 never leave a `MoreLikeThis` placeholder in an EXPLAIN tree.
      - 1358 re-checks the `null`-clause argument for compatVersion 1 (`LuceneIndex`). 1343 relied on QI §3.9 calling that path refused, but the plan's scope answers it.
  - **From 1315 (`604fa456`):** the new probe is under `crates/froe-cli/tests/interop/query/`, and its smoke test passes in the image. Observations in the image, for 1318 to fold into QL and for 1338/1366 to reproduce:
    - **EXPLAIN columns:** for `EXPLAIN`, JCR `getColumnNames()` returns the explained query's columns, while `getValue("plan" | "statement")` returns the plan and statement.
    - **`jcr:path` type:** `jcr:path` reaches JCR `Row.getValues()` as a `String`.
    - **When parse errors surface:** they surface at `execute()`, not `createQuery`.
    - **Fixture builders (1316):** must post `_charset_=UTF-8`, or non-ASCII values are stored as ISO-8859-1.
  - **From 1304 (`ecdc2c1b`):**
    - `OakDirectory::open_with_data_store` is the opener the query uses.
    - With `--data-store` given and an index record missing from it, froe currently refuses with `R-query-external-blob`. Oak would raise a read error, so 1318 must settle Oak's exact failure text and 1365 must reproduce it. An external id with no `--data-store` stays refused.

_Last updated: 2026-12-10._
