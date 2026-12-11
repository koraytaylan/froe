//! The `lucene_import` phase's nested half: a definition under a content
//! node's `oak:index`, imported at its own path.
//!
//! oak-run's `IndexImporter` addresses a definition by its index path, so
//! a nested one is imported where it is. The fixture has none, so this
//! half starts from a copy on which **Oak itself** installed and built
//! [`NESTED_DEFINITION`] (`lucene_nested`), and then runs the phase's two
//! directions over it: froe's own dump put back after the index is lost,
//! and an index Oak's own editors built out of band. Each must change the
//! nested definition's subtree and nothing else — no `/oak:index/<name>`
//! — and Oak must boot on the result and answer through it.

use super::*;

/// Where the boot that builds the source store listens.
const NESTED_SOURCE_PORT: u16 = 8099;

/// Statements a nested index might answer, each asked of Oak on the store
/// it built and on the imported one, and compared whole.
///
/// On the pinned image Oak's query engine answers **none** of them through
/// the nested definition, on the store Oak itself built as on the import:
/// the restricted fulltext statement goes to `/oak:index/lucene`, and each
/// statement `OPTION(INDEX NAME [froeNested])` holds to the nested index is
/// planned as a traversal (the runs of 2026-12-11). The lane maintains the
/// definition; the planner never offers it. So this comparison shows the
/// import changes no answer Oak gives, and nothing about the nested index's
/// own answers — Oak has none to compare. Its contents are held to Oak's by
/// the round trip, the out-of-band build and Oak's own checker above.
const NESTED_QUERIES: [&str; 4] = [
    "SELECT [jcr:path] FROM [nt:base] WHERE ISDESCENDANTNODE([/content/slingshot]) \
     AND CONTAINS(*, 'slingshot')",
    "SELECT [jcr:path] FROM [nt:base] WHERE ISDESCENDANTNODE([/content/slingshot]) \
     AND CONTAINS(*, 'slingshot') OPTION(INDEX NAME [froeNested])",
    "SELECT [jcr:path] FROM [nt:base] WHERE CONTAINS(*, 'slingshot') \
     OPTION(INDEX NAME [froeNested])",
    "SELECT [jcr:path] FROM [nt:base] WHERE [jcr:title] IS NOT NULL \
     OPTION(INDEX NAME [froeNested])",
];

/// The whole nested half.
pub(crate) fn import_a_nested_definition(work: &Path) {
    eprintln!("  a nested definition, imported at its own path");
    let source = work.join("nested-source");
    oak_store_with_the_nested_definition(&source, "lucene-import-nested", NESTED_SOURCE_PORT);
    round_trip(work, &source);
    let imported = out_of_band(work, &source);
    oak_answers_alike_after_the_nested_import(work, &source, &imported);
}

/// Dumps the nested definition, loses its hidden children and imports it
/// back.
fn round_trip(work: &Path, source: &Path) {
    let store = work.join("nested-round-trip");
    copy_store(source, &store);
    let dump = work.join("nested-round-trip-dump");
    froe(&[
        "index",
        "dump",
        store.to_str().expect("utf-8"),
        "--output",
        dump.to_str().expect("utf-8"),
        "--index",
        NESTED_DEFINITION,
    ]);

    let original = definition_digest(&store, NESTED_DEFINITION);
    let original_count = reindex_count(&store, NESTED_DEFINITION);
    let checkpoints_before = checkpoint_names(&store);
    let baseline = digest_store(&store);
    remove_hidden_children(
        &store,
        &[BookkeepingReset {
            name: NESTED_DEFINITION,
            reindex_count: original_count,
        }],
    );

    froe(&[
        "index",
        "import",
        store.to_str().expect("utf-8"),
        "--input",
        dump.join("index-dumps").to_str().expect("utf-8"),
        "--index",
        NESTED_DEFINITION,
        "--yes",
    ]);

    assert_the_nested_index_is_back(&store, &original, &dump, original_count + 1);
    assert_eq!(
        checkpoint_names(&store),
        checkpoints_before,
        "an import releases no checkpoint"
    );
    assert_only_the_nested_subtree_changed(&baseline, &store, "nested round trip");
    froe(&["check", store.to_str().expect("utf-8")]);
    eprintln!("    nested round trip: the index is back at {NESTED_DEFINITION}, byte for byte");
}

/// The root half's `assert_the_index_is_back`, with one comparison moved.
///
/// The source's `:index-definition` is the clone Oak's lane took when it
/// first built the definition the boot had just created — `reindex` still
/// raised, no `reindexCount`, no `:version` — while an import writes, as
/// Oak's importer does, a visible clone of the definition it leaves
/// (`docs/index.md` §7.5). The fixture's root definition was rebuilt after
/// it was created, so there the two coincide and the root half compares
/// them whole; here the clone is instead held to the definition it must
/// copy, property for property and child for child.
fn assert_the_nested_index_is_back(store: &Path, original: &str, dump: &Path, count: i64) {
    froe(&["index", "check", store.to_str().expect("utf-8")]);
    let clone = format!("{NESTED_DEFINITION}/:index-definition");
    let outside_the_clone = |digest: &str| -> String {
        digest
            .lines()
            .filter(|line| {
                !(line.starts_with(&format!("{clone}\t")) || line.starts_with(&format!("{clone}/")))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let imported = definition_digest(store, NESTED_DEFINITION);
    assert_eq!(
        normalized_definition(&outside_the_clone(&imported), NESTED_DEFINITION),
        normalized_definition(&outside_the_clone(original), NESTED_DEFINITION),
        "the imported nested definition must render as the original did"
    );
    let visible: Vec<String> = imported
        .lines()
        .filter(|line| {
            let rest = &line[NESTED_DEFINITION.len()..];
            !rest.starts_with("/:")
        })
        .map(str::to_owned)
        .collect();
    let cloned: Vec<String> = imported
        .lines()
        .filter_map(|line| line.strip_prefix(&clone))
        .filter(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('\t'))
        .map(|rest| format!("{NESTED_DEFINITION}{rest}"))
        .collect();
    assert_eq!(
        cloned, visible,
        "the import's :index-definition must be a visible clone of the definition it leaves"
    );
    assert_eq!(
        reindex_count(store, NESTED_DEFINITION),
        count,
        "reindexCount must be the file's value plus one"
    );
    assert_the_files_read_back(store, NESTED_DEFINITION, dump);
    assert_the_status_is_what_the_importer_leaves(store, NESTED_DEFINITION);
}

/// Oak's own editors build the nested index out of band at the lane's
/// checkpoint, and froe imports it. Returns the imported store.
fn out_of_band(work: &Path, source: &Path) -> PathBuf {
    let judge = Judge::compile();
    let store = work.join("nested-out-of-band");
    copy_store(source, &store);
    let original_count = reindex_count(&store, NESTED_DEFINITION);
    let checkpoint = lane_checkpoint(&store);
    edit_definitions(
        &store,
        &[BookkeepingReset {
            name: NESTED_DEFINITION,
            reindex_count: original_count,
        }],
        DefinitionEdit {
            flag_corrupt: true,
            ..DefinitionEdit::default()
        },
    );

    let built = work.join("nested-out-of-band-build");
    std::fs::create_dir_all(&built).expect("create the build directory");
    judge.run(
        "OutOfBandBuild",
        &["/store", NESTED_DEFINITION, &checkpoint, "/out"],
        vec![
            Mount::read_only(&store, "/store"),
            Mount::writable(&built, "/out"),
        ],
    );

    let baseline = digest_store(&store);
    let checkpoints_before = checkpoint_names(&store);
    froe(&[
        "index",
        "import",
        store.to_str().expect("utf-8"),
        "--input",
        built.join("index-dumps").to_str().expect("utf-8"),
        "--index",
        NESTED_DEFINITION,
        "--yes",
    ]);

    assert_eq!(
        reindex_count(&store, NESTED_DEFINITION),
        original_count + 2,
        "an oak-run-shaped build's file carries the copy's count, and the import adds one"
    );
    let after = definition_digest(&store, NESTED_DEFINITION);
    assert!(
        !after.contains("corrupt="),
        "the import must clear the corrupt flag: {after}"
    );
    assert_eq!(
        checkpoint_names(&store),
        checkpoints_before,
        "an import releases no checkpoint"
    );
    assert_only_the_nested_subtree_changed(&baseline, &store, "nested out-of-band");
    froe(&["check", store.to_str().expect("utf-8")]);
    froe(&["index", "check", store.to_str().expect("utf-8")]);

    eprintln!("    judge: consistency level 2 over the imported nested index");
    let checker_work = work.join("nested-out-of-band-consistency");
    std::fs::create_dir_all(&checker_work).expect("create the checker's work directory");
    let output = judge.run(
        "Consistency",
        &["/store", NESTED_DEFINITION, FULL_CONSISTENCY_LEVEL, "/work"],
        vec![
            Mount::read_only(&store, "/store"),
            Mount::writable(&checker_work, "/work"),
        ],
    );
    assert!(
        output.contains("clean=true") && output.contains("indexCheckStatus=clean"),
        "Oak's own checker must pass at its full level over the imported nested index:\n{output}"
    );
    eprintln!(
        "    nested out-of-band: imported at {NESTED_DEFINITION}, reindexCount {} -> {}",
        original_count,
        original_count + 2
    );
    store
}

/// The delta is the nested definition's subtree and nothing else — in
/// particular no `/oak:index/<name>`, which is where the import once put
/// a nested definition's index.
fn assert_only_the_nested_subtree_changed(baseline: &str, store: &Path, label: &str) {
    let after = digest_store(store);
    let name = NESTED_DEFINITION
        .rsplit_once('/')
        .expect("a definition path")
        .1;
    assert!(
        !after
            .lines()
            .any(|line| line.starts_with(&format!("/oak:index/{name}"))),
        "{label}: the import installed something at /oak:index/{name}"
    );
    assert_digest_delta(
        baseline,
        &after,
        ExpectedDigestDelta::Subtrees(&[NESTED_DEFINITION]),
        label,
    );
}

/// Oak boots on the imported store, rebuilds nothing, logs no index
/// failure, and answers every [`NESTED_QUERIES`] statement with the rows
/// and the plan it answers from the store it built. Some statement must
/// answer rows, or the comparison would compare nothing; how many Oak
/// plans through the nested index is printed for the run record.
fn oak_answers_alike_after_the_nested_import(work: &Path, source: &Path, imported: &Path) {
    let pristine = work.join("nested-oak-pristine");
    copy_store(source, &pristine);
    let expected = ask_oak_each(
        &pristine,
        "lucene-nested-pristine",
        "lucene_import nested pristine",
        &NESTED_QUERIES,
    );
    let answers = ask_oak_each(
        imported,
        "lucene-nested-imported",
        "lucene_import nested imported",
        &NESTED_QUERIES,
    );
    let mut through_the_nested_index = 0;
    let mut answering = 0;
    for ((statement, (expected_rows, expected_plan)), (rows, plan)) in
        NESTED_QUERIES.iter().zip(&expected).zip(&answers)
    {
        let nested = expected_plan.iter().any(|line| line.contains("froeNested"));
        eprintln!(
            "    {} rows, {}: {statement}\n      plan: {}",
            expected_rows.len(),
            if nested {
                "through froeNested"
            } else {
                "not through froeNested"
            },
            expected_plan.join(" ")
        );
        assert_eq!(
            rows, expected_rows,
            "Oak answers different rows from the imported nested index: {statement}"
        );
        // `estimatedEntries` is the chosen index's live document count, and
        // a boot's own writes move `/oak:index/lucene`'s by a few before the
        // statements are asked (8366 against 8370 on two boots, 2026-12-11);
        // the import does not touch that index. Everything else in the plan
        // — which index, which query — must agree.
        assert_eq!(
            without_estimates(plan),
            without_estimates(expected_plan),
            "Oak plans differently over the imported nested index: {statement}"
        );
        through_the_nested_index += usize::from(nested);
        answering += usize::from(!expected_rows.is_empty());
    }
    assert!(
        answering > 0,
        "Oak answered no statement with rows on its own store, so the comparison compares nothing"
    );
    eprintln!(
        "    Oak answers all {} statements alike on its store and on the import; {answering} \
         with rows, {through_the_nested_index} planned through froeNested",
        NESTED_QUERIES.len()
    );
}

/// A plan without its `estimatedEntries` lines.
fn without_estimates(plan: &[String]) -> Vec<&str> {
    plan.iter()
        .map(String::as_str)
        .filter(|line| !line.trim_start().starts_with("estimatedEntries:"))
        .collect()
}
