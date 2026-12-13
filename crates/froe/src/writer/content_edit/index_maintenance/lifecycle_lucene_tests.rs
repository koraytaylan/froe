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

/// Several violated keys: `UniquenessConstraintValidator.validate` throws
/// at the first entry of its `HashSetValuedHashMap`, whose values come in
/// the order of `getValueKeys`'s `HashSet`s — here `BB` before `Aa`, which
/// share a hash code and so a bucket, and before every other key. The
/// expected message is what 1.90.0's validator threw in the pinned image
/// for the same keys and entries (`F5Probe`).
#[test]
fn a_hybrid_unique_check_reports_the_first_violated_key_in_oaks_order() {
    let keys = ["only", "other", "b", "Ab", "BB", "ab", "Aa"];
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(true))],
        Node::typed("nt:unstructured"),
    );
    // One holder per key, each recorded by the callback.
    let holders: Vec<String> = keys
        .iter()
        .enumerate()
        .map(|(at, key)| {
            format!(
                r#"{{"op":"add-node","path":"/content/h{at}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{key}"}}}}}}"#
            )
        })
        .collect();
    let holders: Vec<&str> = holders.iter().map(String::as_str).collect();
    let (head, _) = commit(&mut store, head, &holders).unwrap();
    let values: Vec<String> = keys.iter().map(|key| format!("\"{key}\"")).collect();
    let add = format!(
        r#"{{"op":"add-node","path":"/content/x","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","values":[{}]}}}}}}"#,
        values.join(",")
    );
    let details = match commit(&mut store, head, &[&add]) {
        Err(EditError::Refused {
            problem: EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    };
    assert_eq!(
        details,
        "constraint 30: Uniqueness constraint violated for property [jcr:title] with value [BB] \
         for index [/oak:index/hybrid]. Indexed paths [/content/h4, /content/x]"
    );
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
fn a_synchronous_lucene_definition_is_built_then_updated_and_its_terms_read_back() {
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
    // A later commit touching content updates it incrementally, as Oak's
    // writer does: a new segment over the old, nothing rebuilt.
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content/b", "jcr:title", "String", r#""alpha""#)],
    )
    .unwrap();
    assert_eq!(staged.index.rebuilt, Vec::new());
    let mut found = paths(&store, head);
    found.sort();
    assert_eq!(found, ["/content/a", "/content/b"]);
}

/// Lucene's own default codec — a definition naming `Lucene46`, or one
/// that is not fulltext-enabled and names none — and Oak's
/// `compressingCodec` are written as Lucene writes them: `segments_1`
/// records the codec, and the compressed stored paths read back (LZ4
/// chunks, Deflate chunks).
#[test]
fn a_synchronous_definition_is_written_with_the_codec_it_names() {
    for (codec, recorded) in [
        (Some("Lucene46"), "Lucene46"),
        (None, "Lucene46"),
        (Some("compressingCodec"), "compressingCodec"),
    ] {
        let definition = match codec {
            Some(codec) => synchronous_lucene_with(codec),
            None => Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .child("indexRules", definition_rules(&synchronous_lucene())),
        };
        let (mut store, head) = repository(
            vec![("lucene", definition.boolean("reindex", true))],
            Node::typed("nt:unstructured")
                .child("a", titled("alpha"))
                .child("b", titled("beta")),
        );
        let (head, _) = commit(
            &mut store,
            head,
            &[&set_line("/content", "x", "String", r#""y""#)],
        )
        .unwrap();
        assert_eq!(
            lucene_paths(&store, head, "jcr:title", "alpha"),
            ["/content/a"],
            "{codec:?}"
        );
        let definition = node(&store, head, "/oak:index/lucene");
        let read =
            crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene")
                .unwrap();
        let directory = crate::index::lucene::directory::OakDirectory::open(
            &store,
            &definition,
            &read,
            ":data",
        )
        .unwrap()
        .unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(
            &mut directory.file("segments_1").unwrap().reader(),
            &mut bytes,
        )
        .unwrap();
        assert!(
            bytes
                .windows(recorded.len())
                .any(|window| window == recorded.as_bytes()),
            "{codec:?}"
        );
    }
}

/// No codec is a refusal: a read-only 4.x codec fails the commit as
/// Lucene's writer throws once a document reaches it — and commits an
/// index that holds none — and a name nothing registers fails
/// `Codec.forName` while Oak builds the definition.
#[test]
fn a_codec_lucene_cannot_write_with_fails_as_oak_fails() {
    let commit_with = |codec: &str, content: Node| {
        let (mut store, head) = repository(
            vec![(
                "lucene",
                synchronous_lucene_with(codec).boolean("reindex", true),
            )],
            content,
        );
        failure(commit(
            &mut store,
            head,
            &[&set_line("/content", "x", "String", r#""y""#)],
        ))
    };
    for codec in ["Lucene40", "Lucene41", "Lucene42", "Lucene45"] {
        let titled_content = Node::typed("nt:unstructured").child("a", titled("alpha"));
        assert_eq!(
            commit_with(codec, titled_content),
            "IndexUpdate UnsupportedOperationException",
            "{codec}"
        );
        assert_eq!(
            commit_with(codec, Node::typed("nt:unstructured")),
            "accepted",
            "{codec}"
        );
    }
    assert_eq!(
        commit_with("Lucene3x", Node::typed("nt:unstructured")),
        "IndexUpdate IllegalArgumentException"
    );
}

/// The `indexRules` child of a definition built by
/// [`synchronous_lucene_with`].
fn definition_rules(_definition: &Node) -> Node {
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
    )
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
    assert_eq!(
        lucene_paths(&store, head, "full:jcr:title", "beta"),
        Vec::<String>::new()
    );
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
fn an_ordered_property_two_rules_type_differently_is_accepted_and_lucene_drops_the_document() {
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
    // editor. The commit goes through, and the second document stays in
    // the segment as a deleted one.
    assert_eq!(ordered_conflict("Long", "String", both()), "accepted");
}

#[test]
fn a_document_lucene_drops_stays_in_the_segment_as_a_deleted_one() {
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
    let content = Node::typed("nt:unstructured")
        .child(
            "a",
            Node::typed("nt:unstructured").prop("count", PropertyType::Long, "1"),
        )
        .child(
            "b",
            Node::typed("nt:folder").prop("count", PropertyType::Long, "2"),
        );
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![
                rule_over("nt:unstructured", ordered("Long")),
                rule_over("nt:folder", ordered("String")),
            ])),
        )],
        content,
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .expect("Oak's editor catches the exception and commits");
    let definition = node(&store, head, "/oak:index/lucene");
    let data = child(&definition, ":data").expect("the index");
    let mut files: Vec<String> = data
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| {
            std::path::Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "del")
        })
        .collect();
    files.sort();
    assert_eq!(files, ["_0_1.del"]);
    // `/content/b` gave `:dvcount` its second type and is not live; its
    // `:path` term was never inverted either.
    assert_eq!(
        lucene_paths(&store, head, ":path", "/content/b"),
        Vec::<String>::new()
    );
    assert_eq!(
        lucene_paths(&store, head, ":path", "/content/a"),
        ["/content/a"]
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

/// What only Oak's synchronous editor builds: a `function`, a
/// `dynamicBoost` and a `similarityTags` property are indexed in the
/// commit, and a function nested past the bound is the stack-depth
/// question here too.
#[test]
fn a_synchronous_definition_builds_functions_dynamic_boost_and_similarity_tags() {
    let properties = |function: &str| {
        Node::typed("nt:unstructured")
            .child(
                "lowered",
                Node::typed("nt:unstructured")
                    .string("function", function)
                    .boolean("propertyIndex", true),
            )
            .child(
                "predicted",
                Node::typed("nt:unstructured")
                    .string("name", "predictedTags")
                    .boolean("dynamicBoost", true),
            )
            .child(
                "tags",
                Node::typed("nt:unstructured")
                    .string("name", "tags")
                    .boolean("similarityTags", true),
            )
    };
    let content = Node::typed("nt:unstructured").child(
        "page",
        Node::typed("nt:unstructured")
            .prop("jcr:title", PropertyType::String, "Hello")
            .prop("predictedTags", PropertyType::String, "x")
            .prop("tags", PropertyType::String, "red")
            .child(
                "tag",
                Node::typed("nt:unstructured")
                    .prop("name", PropertyType::String, "Animal")
                    .prop("confidence", PropertyType::Double, "0.5"),
            ),
    );
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![rule_over(
                "nt:unstructured",
                properties("lower([jcr:title])"),
            )])),
        )],
        content.clone(),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .expect("the synchronous editor builds them");
    assert_eq!(
        lucene_paths(&store, head, "function*lower*@jcr:title", "hello"),
        ["/content/page"]
    );
    assert_eq!(
        lucene_paths(&store, head, "/animal", "1"),
        ["/content/page"]
    );
    assert_eq!(
        lucene_paths(&store, head, "simtags", "red"),
        ["/content/page"]
    );

    let deep = format!("{}[jcr:title]{}", "lower(".repeat(1001), ")".repeat(1001));
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_over(rules(vec![rule_over("nt:unstructured", properties(&deep))])),
        )],
        content,
    );
    assert!(touch(&mut store, head).starts_with("R-java-stack-depth "));
}
