//! The refusals of plan 0010's native reindex, one test per guard.
//!
//! Every one of these lands **before the first `:data` record**, so a
//! refused run leaves a store byte-identical to the one it found. The
//! guards table of
//! `docs/plans/0010-lucene-offline-reindex/ARCHITECTURE.md` cites these by
//! name.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use froe::writer::index::{plan_reindex, reindex};
use support::property_index_layout::{Node, Property};
use support::reindex_fixtures::{
    TestDirectory, lucene_definition, lucene_options, options, store_contents,
    store_with_a_flagged_lucene_index, write_lucene_store,
};

/// The refusal a plan reports for the one definition it looked at.
fn refusal(directory: &TestDirectory, store: &std::path::Path, policy: bool) -> String {
    let options = if policy {
        lucene_options(directory)
    } else {
        options(directory)
    };
    let plan = plan_reindex(store, &options).expect("plan");
    assert!(
        plan.actions.is_empty(),
        "the definition must be refused, not planned: {:?}",
        plan.actions
    );
    plan.warnings
        .first()
        .map(std::string::ToString::to_string)
        .expect("a refusal")
}

#[test]
fn a_lucene_definition_without_a_binary_text_policy_is_refused_by_name() {
    let directory = TestDirectory::new("guard-no-policy");
    let store = store_with_a_flagged_lucene_index(&directory);
    let before = store_contents(&store);
    let message = refusal(&directory, &store, false);
    assert!(message.contains("binary-text policy"), "{message}");
    // A refusal costs nothing: not a byte of the store changed.
    assert_eq!(store_contents(&store), before);
}

#[test]
fn a_definition_whose_codec_is_lucene46_is_planned() {
    // Lucene's default codec — and `compressingCodec` — are written now;
    // a codec is no longer a refusal.
    let directory = TestDirectory::new("guard-codec");
    // No analyzed and no nodeScopeIndex property: the rule is not
    // fulltext-enabled, so Oak's own codec verdict is `Lucene46`.
    let definition = lucene_definition(
        vec![("no-catch-all", Property::Boolean(true))],
        vec![(
            "plain",
            Node::new()
                .with(
                    "jcr:primaryType",
                    Property::Name("nt:unstructured".to_owned()),
                )
                .with("name", Property::Text("jcr:title".to_owned()))
                .with("propertyIndex", Property::Boolean(true)),
        )],
    );
    let store = write_lucene_store(&directory, definition);
    let plan = plan_reindex(&store, &lucene_options(&directory)).expect("plan");
    assert_eq!(plan.actions.len(), 1, "{:?}", plan.warnings);
}

#[test]
fn a_codec_nothing_registers_is_refused_naming_oak_s_exception() {
    let directory = TestDirectory::new("guard-codec-unregistered");
    let definition = lucene_definition(
        vec![("codec", Property::Text("noSuchCodec".to_owned()))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(
        message.contains("IllegalArgumentException") && message.contains("'noSuchCodec'"),
        "{message}"
    );
}

#[test]
fn a_definition_level_value_regex_is_evaluated_and_planned() {
    // `valueRegex` gates the per-property fulltext loop, and froe now
    // evaluates it as `java.util.regex` does.
    let directory = TestDirectory::new("guard-value-regex");
    let definition = lucene_definition(
        vec![("valueRegex", Property::Text("^keep.*$".to_owned()))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let plan = plan_reindex(&store, &lucene_options(&directory)).expect("plan");
    assert_eq!(plan.actions.len(), 1, "{:?}", plan.warnings);
}

#[test]
fn a_value_regex_java_cannot_compile_is_refused_naming_the_exception() {
    let directory = TestDirectory::new("guard-value-regex-invalid");
    let definition = lucene_definition(
        vec![("valueRegex", Property::Text("(".to_owned()))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(message.contains("fails as Java's would"), "{message}");
}

#[test]
fn a_definition_using_an_unported_feature_is_refused_by_name() {
    let directory = TestDirectory::new("guard-feature");
    let definition = lucene_definition(
        Vec::new(),
        vec![(
            "dynamic",
            Node::new()
                .with(
                    "jcr:primaryType",
                    Property::Name("nt:unstructured".to_owned()),
                )
                .with("name", Property::Text("jcr:title".to_owned()))
                .with("dynamicBoost", Property::Boolean(true)),
        )],
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(message.contains("dynamicBoost"), "{message}");
}

#[test]
fn a_setting_oak_cannot_convert_is_refused_as_oaks_reindex_fails() {
    // `LuceneIndexDefinition` converts `costPerEntry` with
    // `ConfigUtil.getOptionalValue(defn, name, double)`; the reindex builds
    // it first, so `Double.parseDouble` fails Oak's reindex.
    let directory = TestDirectory::new("guard-unconvertible-double");
    let definition = lucene_definition(
        vec![("costPerEntry", Property::Text("cheap".to_owned()))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let before = store_contents(&store);
    let message = refusal(&directory, &store, true);
    assert!(
        message.contains("throws NumberFormatException (For input string: \"cheap\")"),
        "{message}"
    );
    assert_eq!(store_contents(&store), before);
}

#[test]
fn a_multi_valued_property_setting_is_refused_with_oaks_wrapped_exception() {
    // `PropertyDefinition`: `getOptionalValue(defn, "weight", int)` of a
    // multi-valued property, rethrown by `IndexDefinition`'s constructor and
    // caught by `IndexUpdate`, which skips the definition.
    let directory = TestDirectory::new("guard-multi-valued-weight");
    let definition = lucene_definition(
        Vec::new(),
        vec![(
            "title",
            Node::new()
                .with(
                    "jcr:primaryType",
                    Property::Name("nt:unstructured".to_owned()),
                )
                .with("name", Property::Text("jcr:title".to_owned()))
                .with(
                    "weight",
                    Property::Texts(vec!["1".to_owned(), "2".to_owned()]),
                ),
        )],
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(
        message.contains(
            "throws IllegalStateException (java.lang.IllegalStateException: Multiple values \
             provided for property weight in index definition . Single value was expected)"
        ) && message.contains("skips it and leaves its reindex flag set"),
        "{message}"
    );
}

#[test]
fn an_int_setting_past_int_is_refused_naming_the_overflow() {
    let directory = TestDirectory::new("guard-int-overflow");
    let definition = lucene_definition(
        vec![("maxFieldLength", Property::Long(3_000_000_000))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(
        message.contains("throws ArithmeticException (integer overflow)"),
        "{message}"
    );
}

#[test]
fn a_hybrid_definition_is_refused_by_name() {
    let directory = TestDirectory::new("guard-hybrid");
    let definition = lucene_definition(
        vec![(
            "async",
            Property::Texts(vec!["async".to_owned(), "sync".to_owned()]),
        )],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(message.contains("hybrid"), "{message}");
}

#[test]
fn a_definition_parked_on_the_reindex_lane_is_refused_by_name() {
    // A property family's definition parked there is rebuilt from the
    // head: its lane's later replay leaves `match` and `entry` unchanged.
    // A Lucene definition's replay *appends*, and froe does not remove
    // `async`, so a rebuild would leave an index on a lane no ordinary
    // cycle maintains and the lane's own next cycle would double it.
    let directory = TestDirectory::new("guard-parked");
    let definition = lucene_definition(
        vec![("async", Property::Text("async-reindex".to_owned()))],
        Vec::new(),
    );
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(
        message.contains("parked on the async-reindex lane"),
        "{message}"
    );
}

#[test]
fn a_definition_without_async_is_refused_by_name() {
    let directory = TestDirectory::new("guard-synchronous");
    let definition = lucene_definition(vec![("no-async", Property::Boolean(true))], Vec::new());
    let store = write_lucene_store(&directory, definition);
    let message = refusal(&directory, &store, true);
    assert!(message.contains("async"), "{message}");
}

/// A refused run writes nothing at all, which is the claim every refusal
/// above rests on.
#[test]
fn a_refused_run_leaves_the_store_byte_identical() {
    let directory = TestDirectory::new("guard-untouched");
    let store = store_with_a_flagged_lucene_index(&directory);
    let before = store_contents(&store);
    let outcome = reindex(&store, options(&directory)).expect("a run with nothing to do");
    assert!(!outcome.moved_the_head(), "nothing was rebuilt");
    assert_eq!(store_contents(&store), before);
}
