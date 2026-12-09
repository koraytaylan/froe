//! The hybrid callback reached through `FulltextIndexEditor`'s aggregate
//! matchers, and the definitions `IndexingRule` synthesizes for it
//! (`write-index-lifecycle.md` §6.5.1).

use crate::content::property::PropertyType;
use crate::writer::content_edit::fixture::Node;

use super::lifecycle_tests::{child, commit, failure, mirror, node, repository, texts};

/// A hybrid definition whose one rule covers `nt:unstructured` with the
/// property definitions `properties`.
fn hybrid_with(rule: Node) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .multiple("async", PropertyType::String, &["async", "nrt"])
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child("nt:unstructured", rule),
        )
}

fn relative_title(unique: bool) -> Node {
    let mut title = Node::typed("nt:unstructured")
        .string("name", "jcr:content/jcr:title")
        .boolean("propertyIndex", true)
        .boolean("sync", true);
    if unique {
        title = title.boolean("unique", true);
    }
    hybrid_with(Node::typed("nt:unstructured").child(
        "properties",
        Node::typed("nt:unstructured").child("title", title),
    ))
}

fn add_page(path: &str, title: &str) -> [String; 2] {
    [
        format!(r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured"}}"#),
        format!(
            r#"{{"op":"add-node","path":"{path}/jcr:content","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{title}"}}}}}}"#
        ),
    ]
}

fn lines(operations: &[String]) -> Vec<&str> {
    operations.iter().map(String::as_str).collect()
}

#[test]
fn a_relative_sync_property_is_indexed_at_its_aggregate_root() {
    let (mut store, head) = repository(
        vec![("hybrid", relative_title(false))],
        Node::typed("nt:unstructured"),
    );
    let operations = add_page("/content/page", "alpha");
    let (head, _) = commit(&mut store, head, &lines(&operations)).unwrap();
    let index = child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap();
    // `HybridPropertyIndexUtil.getNodeName`: the relative path with `/`
    // turned into `_`; the entry is the rule's node, not `jcr:content`.
    let property = child(&index, "jcr:content_jcr:title").unwrap();
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [("alpha".to_owned(), "/content/page".to_owned())]
    );
}

#[test]
fn a_relative_unique_property_is_checked_and_released_through_the_matchers() {
    let (mut store, head) = repository(
        vec![("hybrid", relative_title(true))],
        Node::typed("nt:unstructured"),
    );
    let first = add_page("/content/a", "alpha");
    let (head, _) = commit(&mut store, head, &lines(&first)).unwrap();
    let second = add_page("/content/b", "alpha");
    assert_eq!(
        failure(commit(&mut store, head, &lines(&second))),
        "IndexUpdate constraint 30"
    );
    // Removing `jcr:content` keeps the page's matcher alive into the
    // removed node, whose `propertyDeleted` removes the unique key.
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-node","path":"/content/a/jcr:content"}"#],
    )
    .unwrap();
    let property = child(
        &child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap(),
        "jcr:content_jcr:title",
    )
    .unwrap();
    let holders = child(&property, "alpha").map_or_else(Vec::new, |key| texts(&key, "entry"));
    assert!(!holders.contains(&"/content/a".to_owned()), "{holders:?}");
}

#[test]
fn a_unique_value_the_key_encoding_changes_is_never_a_valid_path() {
    // `getValidPaths` compares the stored string with the encoded key, so
    // `a b` (key `a%20b`) never counts and Oak accepts the second holder.
    let (mut store, head) = repository(
        vec![("hybrid", relative_title(true))],
        Node::typed("nt:unstructured"),
    );
    let first = add_page("/content/a", "a b");
    let (head, _) = commit(&mut store, head, &lines(&first)).unwrap();
    let second = add_page("/content/b", "a b");
    assert_eq!(
        failure(commit(&mut store, head, &lines(&second))),
        "accepted"
    );
}

#[test]
fn a_synchronous_node_type_rule_indexes_the_type_properties() {
    // `nodeTypeIndex` is the **definition's** (`IndexDefinition.nodeTypeIndex`,
    // read by the inner `IndexingRule`); `sync` is the rule's.
    let add_a = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured"}"#;
    let (mut store, head) = repository(
        vec![(
            "hybrid",
            hybrid_with(Node::typed("nt:unstructured").boolean("sync", true))
                .boolean("nodeTypeIndex", true),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(&mut store, head, &[add_a]).unwrap();
    let index = child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap();
    let property = child(&index, "jcr:primaryType").unwrap();
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [("nt%3Aunstructured".to_owned(), "/content/a".to_owned())]
    );
    // On a rule, `nodeTypeIndex` is no setting at all: the rule's own
    // (absent) properties are what it indexes.
    let (mut store, head) = repository(
        vec![(
            "hybrid",
            hybrid_with(
                Node::typed("nt:unstructured")
                    .boolean("nodeTypeIndex", true)
                    .boolean("sync", true),
            ),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(&mut store, head, &[add_a]).unwrap();
    assert!(
        child(&node(&store, head, "/oak:index/hybrid"), ":property-index").is_none(),
        "a rule-level nodeTypeIndex synthesizes nothing"
    );
}

/// `PropertyDefinition.validate` throws `IllegalStateException` while
/// `getIndexEditor` builds the definition, and `IndexUpdate` catches it:
/// Oak skips the definition for the commit rather than failing it.
#[test]
fn a_definition_oak_cannot_build_is_skipped_as_oak_skips_it() {
    let rule = Node::typed("nt:unstructured").child(
        "properties",
        Node::typed("nt:unstructured")
            .child(
                "title",
                Node::typed("nt:unstructured")
                    .string("name", "jcr:title")
                    .boolean("sync", true),
            )
            .child(
                "pattern",
                Node::typed("nt:unstructured")
                    .string("name", "x.*")
                    .boolean("isRegexp", true)
                    .boolean("nullCheckEnabled", true),
            ),
    );
    let (mut store, head) = repository(
        vec![("hybrid", hybrid_with(rule))],
        Node::typed("nt:unstructured"),
    );
    let result = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured"}"#],
    );
    assert_eq!(failure(result), "accepted");
}
