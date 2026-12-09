//! Lucene definitions in the synchronous cycle
//! (`write-index-lifecycle.md` §6.5, §6.6): the hybrid `:property-index`
//! with its uniqueness check against the persisted index, and a
//! definition without `async` rebuilt whole (question 1).

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_tests::{
    NOW, boolean, child, commit, failure, long, mirror, node, repository, set_line, text, texts,
    titled,
};

// §6.5: hybrid `:property-index`.

pub(super) fn hybrid(unique: bool) -> Node {
    let mut title = Node::typed("nt:unstructured")
        .string("name", "jcr:title")
        .boolean("propertyIndex", true)
        .boolean("sync", true);
    if unique {
        title = title.boolean("unique", true);
    }
    Node::typed("oak:QueryIndexDefinition")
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
        )
}

#[test]
fn a_hybrid_sync_property_keeps_a_property_index_mirror() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(false))],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    let index = child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap();
    assert_eq!(boolean(&index, "retainNodeInReindex"), Some(true));
    let property = child(&index, "jcr:title").unwrap();
    assert_eq!(text(&property, "head").as_deref(), Some("1"));
    assert_eq!(
        text(&property, "storageType").as_deref(),
        Some("contentMirror")
    );
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [("alpha".to_owned(), "/content/a".to_owned())]
    );
    assert_eq!(
        staged.index.on_lane,
        [("/oak:index/hybrid".to_owned(), "async".to_owned())]
    );
    // Insertions only: a changed value leaves the old entry for the lane.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""beta""#)],
    )
    .unwrap();
    let property = child(
        &child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap(),
        "jcr:title",
    )
    .unwrap();
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [
            ("alpha".to_owned(), "/content/a".to_owned()),
            ("beta".to_owned(), "/content/a".to_owned())
        ]
    );
}

#[test]
fn a_hybrid_unique_property_records_entries_and_refuses_a_second_holder() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(true))],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    let property = child(
        &child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap(),
        "jcr:title",
    )
    .unwrap();
    assert_eq!(text(&property, "storageType").as_deref(), Some("unique"));
    let key = child(&property, "alpha").unwrap();
    assert_eq!(texts(&key, "entry"), ["/content/a"]);
    let created = long(&key, "jcr:created").unwrap();
    assert_eq!(Some(created), crate::java::parse_epoch_milliseconds(NOW));
    assert!(
        staged
            .generated
            .iter()
            .any(|value| value.property == "jcr:created")
    );
    // F-10.
    let result = commit(
        &mut store,
        head,
        &[
            r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#,
        ],
    );
    assert_eq!(failure(result), "IndexUpdate constraint 30");
}

#[test]
fn a_hybrid_unique_check_ignores_paths_that_no_longer_hold_the_value() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(true))],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    // `/content/a` gives the value up in the same commit `/content/b` takes
    // it: the stale entry is filtered out against `after`.
    let result = commit(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""other""#),
            r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#,
        ],
    );
    assert_eq!(failure(result), "accepted");
}

// §6.6 and question 1: a Lucene definition without `async`.

pub(super) fn synchronous_lucene() -> Node {
    synchronous_lucene_with(crate::index::lucene::documents::rules::OAK_CODEC_NAME)
}

pub(super) fn synchronous_lucene_with(codec: &str) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string("codec", codec)
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child(
                        "title",
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:title")
                            .boolean("propertyIndex", true),
                    ),
                ),
            ),
        )
}

#[test]
fn a_synchronous_lucene_definition_is_rebuilt_whole_and_its_terms_read_back() {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene().boolean("reindex", true))],
        Node::typed("nt:unstructured")
            .child("a", titled("alpha"))
            .child("b", titled("beta")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    assert!(child(&definition, ":data").is_some());
    assert!(child(&definition, ":status").is_some());
    assert!(child(&definition, ":index-definition").is_some());
    assert_eq!(long(&definition, "reindexCount"), Some(1));
    assert!(long(&definition, "seed").is_some(), "S6 draws a seed");
    assert_eq!(staged.index.rebuilt.len(), 1);
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = |store: &MemorySegments, head| {
        let definition = node(store, head, "/oak:index/lucene");
        crate::index::lucene::term_lookup::stored_paths_for_term(
            store,
            &definition,
            &read,
            "jcr:title",
            "alpha",
            10,
        )
        .unwrap()
    };
    assert_eq!(paths(&store, head), ["/content/a"]);
    // A later commit touching content rebuilds it again.
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content/b", "jcr:title", "String", r#""alpha""#)],
    )
    .unwrap();
    assert_eq!(staged.index.rebuilt.len(), 1);
    let mut found = paths(&store, head);
    found.sort();
    assert_eq!(found, ["/content/a", "/content/b"]);
}

#[test]
fn a_synchronous_lucene_definition_plan_0010_does_not_reproduce_stays_refused() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_with("Lucene46").boolean("reindex", true),
        )],
        Node::typed("nt:unstructured"),
    );
    let result = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    );
    assert_eq!(
        failure(result),
        "R-sync-lucene plan 0010's reindex does not reproduce this definition"
    );
}

/// Grafts `/oak:index/<from>/:data` under `/oak:index/<to>`, as the
/// persisted index a running Oak's tracker would open for `to`.
pub(super) fn graft_data(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    from: &str,
    to: &str,
) -> RecordIdentifier {
    let data = child(&node(store, head, &format!("/oak:index/{from}")), ":data")
        .unwrap()
        .record_identifier();
    let (written, segments) = {
        let mut tree = crate::writer::content_edit::tree::EditTree::new(store, head).unwrap();
        tree.graft(&["oak:index", to], ":data", data).unwrap();
        let mut writer = fixture::writer();
        let written = tree.write(&mut writer).unwrap().unwrap();
        (written, writer.finish().unwrap())
    };
    store.segments.extend(segments.segments);
    written.head
}

#[test]
fn a_hybrid_unique_check_reads_the_persisted_lucene_index() {
    // `builder` is a synchronous Lucene index over the same rule; its
    // `:data` stands in for the hybrid definition's persisted index, which
    // holds `/content/a` while `:property-index` holds nothing.
    let (mut store, head) = repository(
        vec![
            ("builder", synchronous_lucene().boolean("reindex", true)),
            ("hybrid", hybrid(true)),
        ],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let head = graft_data(&mut store, head, "builder", "hybrid");
    let add_b = r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#;
    let result = commit(&mut store, head, &[add_b]);
    let refused = match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("{:?}", other.map(|_| ())),
    };
    assert!(
        refused.contains("Indexed paths [/content/b, /content/a]"),
        "{refused}"
    );
    // The same insert, while `/content/a` gives the value up, passes the
    // check: the Lucene hit is filtered out against `after`.
    let result = commit(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""other""#),
            add_b,
        ],
    );
    assert_eq!(failure(result), "accepted");
}

// §6.6: what a definition without `async` keeps that plan 0010's reindex
// refuses.

/// A synchronous Lucene definition over `rules`, flagged for a rebuild.
fn synchronous_lucene_over(rules: Node) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string(
            "codec",
            crate::index::lucene::documents::rules::OAK_CODEC_NAME,
        )
        .boolean("reindex", true)
        .child("indexRules", rules)
}

/// One rule for `node_type` over `properties`.
fn rule_over(node_type: &str, properties: Node) -> (String, Node) {
    (
        node_type.to_owned(),
        Node::typed("nt:unstructured").child("properties", properties),
    )
}

fn rules(list: Vec<(String, Node)>) -> Node {
    list.into_iter()
        .fold(Node::typed("nt:unstructured"), |rules, (name, rule)| {
            rules.child(&name, rule)
        })
}

/// The paths the persisted `:data` of `/oak:index/lucene` holds for one
/// term of one field.
fn lucene_paths(
    store: &MemorySegments,
    head: RecordIdentifier,
    field: &str,
    term: &str,
) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let mut paths = crate::index::lucene::term_lookup::stored_paths_for_term(
        store,
        &definition,
        &read,
        field,
        term,
        10,
    )
    .unwrap();
    paths.sort();
    paths
}

fn touch(store: &mut MemorySegments, head: RecordIdentifier) -> String {
    failure(commit(
        store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    ))
}

#[test]
fn sync_and_unique_property_definitions_only_force_the_property_index_without_async() {
    // `LuceneIndexEditorProvider.getIndexEditor` creates no
    // `PropertyIndexUpdateCallback` without `nrt`/`sync`: no
    // `:property-index`, no uniqueness check — two holders of one "unique"
    // title are both indexed.
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![rule_over(
                "nt:unstructured",
                Node::typed("nt:unstructured")
                    .child(
                        "title",
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:title")
                            .boolean("unique", true),
                    )
                    .child(
                        "description",
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:description")
                            .boolean("sync", true)
                            .boolean("analyzed", true),
                    ),
            )])),
        )],
        Node::typed("nt:unstructured")
            .child("a", titled("alpha"))
            .child("b", titled("alpha")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(staged.index.rebuilt.len(), 1);
    let definition = node(&store, head, "/oak:index/lucene");
    assert!(child(&definition, ":property-index").is_none());
    assert_eq!(
        lucene_paths(&store, head, "jcr:title", "alpha"),
        ["/content/a", "/content/b"]
    );
}

#[test]
fn a_synchronous_node_type_rule_is_an_ordinary_node_type_index_without_async() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![(
                "nt:folder".to_owned(),
                Node::typed("nt:unstructured").boolean("sync", true),
            )]))
            .boolean("nodeTypeIndex", true),
        )],
        Node::typed("nt:unstructured").child("folder", Node::typed("nt:folder")),
    );
    assert_eq!(touch(&mut store, head), "accepted");
}

#[test]
fn compat_version_one_names_analyzed_fields_by_the_bare_property() {
    // `LuceneDocumentMaker.constructAnalyzedPropertyName` under V1, and
    // `ReindexOperations` writes `:version` = `compatVersion`.
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![rule_over(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "title",
                    Node::typed("nt:unstructured")
                        .string("name", "jcr:title")
                        .boolean("analyzed", true),
                ),
            )]))
            .prop("compatVersion", PropertyType::Long, "1"),
        )],
        Node::typed("nt:unstructured").child("a", titled("Alpha Beta")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(
        long(&node(&store, head, "/oak:index/lucene"), ":version"),
        Some(1)
    );
    assert_eq!(
        lucene_paths(&store, head, "jcr:title", "beta"),
        ["/content/a"]
    );
    assert!(lucene_paths(&store, head, "full:jcr:title", "beta").is_empty());
}

/// Two rules, each typing the ordered `count` its own way, over
/// `content`.
fn ordered_conflict(first: &str, second: &str, content: Node) -> String {
    let ordered = |declared: &str| {
        Node::typed("nt:unstructured").child(
            "count",
            Node::typed("nt:unstructured")
                .string("name", "count")
                .boolean("propertyIndex", true)
                .boolean("ordered", true)
                .string("type", declared),
        )
    };
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![
                rule_over("nt:unstructured", ordered(first)),
                rule_over("nt:folder", ordered(second)),
            ])),
        )],
        content,
    );
    touch(&mut store, head)
}

#[test]
fn an_ordered_property_two_rules_type_differently_is_refused_only_where_lucene_would_drop_a_document()
 {
    let both = || {
        Node::typed("nt:unstructured")
            .child(
                "a",
                Node::typed("nt:unstructured").prop("count", PropertyType::Long, "1"),
            )
            .child(
                "b",
                Node::typed("nt:folder").prop("count", PropertyType::Long, "2"),
            )
    };
    // `LONG` and `DOUBLE` are both numeric doc values: one field, one type.
    assert_eq!(ordered_conflict("Long", "Double", both()), "accepted");
    // Numeric against sorted, with no node of the second rule: nothing
    // conflicts.
    assert_eq!(
        ordered_conflict(
            "Long",
            "String",
            Node::typed("nt:unstructured").child(
                "a",
                Node::typed("nt:unstructured").prop("count", PropertyType::Long, "1"),
            ),
        ),
        "accepted"
    );
    // Both present: Lucene's `IllegalArgumentException`, caught by Oak's
    // editor, which leaves a deleted document froe does not write.
    assert_eq!(
        ordered_conflict("Long", "String", both()),
        "R-sync-lucene-dropped-document Oak's Lucene writer would refuse a document with \
         IllegalArgumentException (cannot change DocValues type), and FulltextIndexEditor.\
         addOrUpdate would drop it, leaving a deleted document froe's writer does not write"
    );
}

#[test]
fn a_function_nested_past_the_bound_is_refused_as_a_question_of_java_stack_depth() {
    // The hybrid callback reads a `function` definition's arguments through
    // `FunctionIndexProcessor`'s recursive parser; past froe's bound, only
    // the consumer JVM's thread stack decides whether it returns or throws
    // `StackOverflowError`.
    let function = format!("{}[jcr:title]{}", "lower(".repeat(1001), ")".repeat(1001));
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .multiple("async", PropertyType::String, &["async", "nrt"])
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child(
                        "lowered",
                        Node::typed("nt:unstructured")
                            .string("function", &function)
                            .boolean("propertyIndex", true),
                    ),
                ),
            ),
        );
    let (mut store, head) =
        repository(vec![("hybrid", definition)], Node::typed("nt:unstructured"));
    assert_eq!(
        touch(&mut store, head),
        "R-java-stack-depth a function nested deeper than 1000, which Java's recursive parser \
         parses or overflows its stack on depending on the consumer JVM's thread stack size"
    );
}
