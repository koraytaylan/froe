//! The commits Oak cannot make (`write-index-lifecycle.md` §8), each
//! refused before the head moves and named by the exception Oak throws.

use crate::content::property::PropertyType;
use crate::writer::content_edit::fixture::Node;

use super::lifecycle_lucene_tests::hybrid;
use super::lifecycle_tests::{
    child, commit, failure, mirror, node, property_definition, repository, set_line, titled,
};

fn refused_with(definition: Node, content: Node, line: &str) -> String {
    let (mut store, head) = repository(vec![("odd", definition)], content);
    failure(commit(&mut store, head, &[line]))
}

fn touch() -> String {
    set_line("/content", "x", "String", r#""y""#)
}

#[test]
fn f1_a_multi_valued_reindex_or_an_unreadable_reindex_count_fails() {
    assert_eq!(
        refused_with(
            property_definition(&["p"]).multiple("reindex", PropertyType::Boolean, &["true"]),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate IllegalStateException"
    );
    assert_eq!(
        refused_with(
            property_definition(&["p"])
                .boolean("reindex", true)
                .string("reindexCount", "many"),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate NumberFormatException"
    );
}

#[test]
fn f2_a_corrupt_value_that_is_not_a_date_fails() {
    assert_eq!(
        refused_with(
            property_definition(&["p"])
                .string("corrupt", "yesterday")
                .child(":index", Node::default()),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate IllegalArgumentException"
    );
}

#[test]
fn f3_an_async_property_without_exactly_one_lane_fails() {
    assert_eq!(
        refused_with(
            property_definition(&["p"])
                .multiple("async", PropertyType::String, &["nrt"])
                .child(":index", Node::default()),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate IllegalArgumentException"
    );
    assert_eq!(
        refused_with(
            property_definition(&["p"])
                .multiple("async", PropertyType::String, &["one", "two", "sync"])
                .child(":index", Node::default()),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate IllegalArgumentException"
    );
}

#[test]
fn f4_a_rebuild_that_reaches_a_unique_key_twice_fails() {
    assert_eq!(
        refused_with(
            property_definition(&["jcr:title"])
                .boolean("unique", true)
                .boolean("reindex", true),
            Node::typed("nt:unstructured")
                .child("a", titled("same"))
                .child("b", titled("same")),
            &touch()
        ),
        "IndexUpdate constraint 30"
    );
}

#[test]
fn f6_a_property_definition_without_property_names_fails() {
    assert_eq!(
        refused_with(
            Node::typed("oak:QueryIndexDefinition").string("type", "property"),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate NullPointerException"
    );
}

#[test]
fn f7_a_value_pattern_java_cannot_compile_fails_and_a_valid_one_filters() {
    assert_eq!(
        refused_with(
            property_definition(&["p"])
                .string("valuePattern", "[")
                .child(":index", Node::default()),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate PatternSyntaxException"
    );
    let (mut store, head) = repository(
        vec![(
            "pattern",
            property_definition(&["p"])
                .string("valuePattern", "x.*")
                .child(":index", Node::default()),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[
            r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"p":{"type":"String","value":"xray"}}}"#,
            r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"p":{"type":"String","value":"yankee"}}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        mirror(&child(&node(&store, head, "/oak:index/pattern"), ":index").unwrap()),
        [("xray".to_owned(), "/content/a".to_owned())]
    );
}

#[test]
fn f8_a_hybrid_definition_whose_owner_arrives_fails() {
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured").child(
            "site",
            Node::typed("nt:unstructured").child(
                "oak:index",
                Node::typed("nt:unstructured").child("hybrid", hybrid(false)),
            ),
        ),
    );
    let result = commit(
        &mut store,
        head,
        &[r#"{"op":"move","from":"/content/site","to":"/content/moved"}"#],
    );
    assert_eq!(failure(result), "IndexUpdate UnsupportedOperationException");
}

#[test]
fn f9_a_hybrid_definition_without_index_rules_fails() {
    assert_eq!(
        refused_with(
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .multiple("async", PropertyType::String, &["async", "sync"]),
            Node::typed("nt:unstructured"),
            &touch()
        ),
        "IndexUpdate UnsupportedOperationException"
    );
}

#[test]
fn f11_a_hybrid_mirror_without_head_fails() {
    assert_eq!(
        refused_with(
            hybrid(false).child(
                ":property-index",
                Node::default().child(
                    "jcr:title",
                    Node::default().string("storageType", "contentMirror")
                ),
            ),
            Node::typed("nt:unstructured"),
            &set_line("/content", "jcr:title", "String", r#""t""#)
        ),
        "IndexUpdate NullPointerException"
    );
}

#[test]
fn f12_a_hybrid_definition_oak_cannot_build_fails() {
    let title = Node::typed("nt:unstructured")
        .string("name", "jcr:title")
        .boolean("propertyIndex", true)
        .boolean("sync", true)
        .string("valuePattern", "(");
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .multiple("async", PropertyType::String, &["async", "nrt"])
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child("title", title),
                ),
            ),
        );
    assert_eq!(
        refused_with(definition, Node::typed("nt:unstructured"), &touch()),
        "IndexUpdate PatternSyntaxException"
    );
}

/// Oak's reindex inserts each node's keys as the diff leaves it — children
/// in stored (map record) order, each before its parent — and the
/// uniqueness failure lists the key's stored entries, the latest inserted
/// first: the message follows Oak's traversal, not byte order.
#[test]
fn f4_a_rebuild_duplicate_lists_the_paths_in_oaks_traversal_order() {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let mut content = titled("same");
    for name in names {
        content = content.child(name, titled("same"));
    }
    let (mut store, head) = repository(
        vec![(
            "odd",
            property_definition(&["jcr:title"])
                .boolean("unique", true)
                .boolean("reindex", true),
        )],
        content,
    );
    let stored: Vec<String> = {
        let root = crate::writer::content_edit::system::content_root(&store, head).unwrap();
        let content = child(&root, "content").unwrap();
        content
            .child_node_entries()
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    assert_ne!(
        stored, names,
        "the stored order must differ from byte order"
    );
    let details = match commit(&mut store, head, &[&touch()]) {
        Err(crate::writer::content_edit::problem::EditError::Refused {
            problem: crate::writer::content_edit::problem::EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    };
    let mut expected = vec!["/content".to_owned()];
    expected.extend(stored.iter().rev().map(|name| format!("/content/{name}")));
    assert_eq!(
        details,
        format!(
            "constraint 30: Uniqueness constraint violated property [jcr:title] having value \
             same: {}",
            expected.join(", ")
        )
    );
}

/// "BB" and "Aa" share a hash code (2112), so one bucket: Oak's `afterKeys`
/// (`ValuePatternUtil.read`, then `encode`, both `HashSet`s) keeps them in
/// value order, and `keysToCheckForUniqueness` with them — the image's
/// JDK iterates `[BB, Aa]` — so the reindex reports "BB", not the key that
/// sorts first.
#[test]
fn f4_a_rebuild_reports_the_first_duplicate_in_oaks_key_set_order() {
    let values = |node: Node| node.multiple("p", PropertyType::String, &["BB", "Aa"]);
    let content = Node::typed("nt:unstructured")
        .child("x", values(Node::typed("nt:unstructured")))
        .child("y", values(Node::typed("nt:unstructured")));
    let (mut store, head) = repository(
        vec![(
            "odd",
            property_definition(&["p"])
                .boolean("unique", true)
                .boolean("reindex", true),
        )],
        content,
    );
    let details = match commit(&mut store, head, &[&touch()]) {
        Err(crate::writer::content_edit::problem::EditError::Refused {
            problem: crate::writer::content_edit::problem::EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    };
    assert!(details.contains("having value BB: "), "{details}");
}

/// The refusal's details: Oak's exception and its message.
fn refusal_details(definition: Node, line: &str) -> String {
    let (mut store, head) = repository(vec![("odd", definition)], Node::typed("nt:unstructured"));
    match commit(&mut store, head, &[line]) {
        Err(crate::writer::content_edit::problem::EditError::Refused {
            problem: crate::writer::content_edit::problem::EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
}

/// F-3's message ends with `IndexUtils.getAsyncLaneName`'s
/// `", definition %s"`: the stored definition as `AbstractNodeState.toString`
/// prints it. The expected text is what 1.90.0's `getAsyncLaneName` threw
/// in the pinned image over the same definition written to a segment store
/// (`F5Probe`): template order, `Double.toString`, `BigDecimal.toString`,
/// `[]` for an empty array, `name = { ... }` for a child with children and
/// `name : {…}` for a leaf, in the child map's order.
#[test]
fn f3_names_the_definition_as_oak_prints_it() {
    let definition = |lanes: &[&str]| {
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["p"])
            .multiple("async", PropertyType::String, lanes)
            .prop("reindexCount", PropertyType::Long, "3")
            .prop("weight", PropertyType::Double, "1.0E10")
            .boolean("flag", true)
            .prop("amount", PropertyType::Decimal, "1.50")
            .prop("created", PropertyType::Date, "2026-01-01T00:00:00.000Z")
            .multiple("none", PropertyType::String, &[])
            .child(":index", Node::default().string("x", "y"))
            .child("a", Node::default().child("b", Node::default()))
            .child("c", Node::typed("nt:unstructured"))
    };
    let printed = |lanes: &str| {
        format!(
            "{{ jcr:primaryType = oak:QueryIndexDefinition, amount = 1.50, propertyNames = [p], \
             weight = 1.0E10, flag = true, none = [], type = property, async = [{lanes}], \
             created = 2026-01-01T00:00:00.000Z, reindexCount = 3, a = {{ ... }}, \
             :index : {{ x = y }}, c : {{ jcr:primaryType = nt:unstructured }} }}"
        )
    };
    assert_eq!(
        refusal_details(definition(&["nrt"]), &touch()),
        format!(
            "IllegalArgumentException: No valid async name found for index [/oak:index/odd], \
             definition {}",
            printed("nrt")
        )
    );
    assert_eq!(
        refusal_details(definition(&["one", "two", "sync"]), &touch()),
        format!(
            "IllegalArgumentException: Multiple async names found for index [/oak:index/odd], \
             definition {}",
            printed("one, two, sync")
        )
    );
}
