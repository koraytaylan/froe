use crate::content::node::PropertyValues;
use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, apply, node, standard_types, store};
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::tree::{ChangeScope, ContentChange};
use crate::writer::memory_segments::MemorySegments;

const A_UUID: &str = "0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21";
const OUTSIDE_UUID: &str = "7d6c5b4a-3928-4716-8a5b-4c3d2e1f0a9b";

fn content() -> (MemorySegments, RecordIdentifier) {
    let a = Node::typed("nt:unstructured")
        .mixin("mix:referenceable")
        .string("jcr:uuid", A_UUID)
        .string(":hidden", "dropped")
        .string("jcr:lockOwner", "admin")
        .string("title", "a")
        .child(
            "inner",
            Node::typed("nt:unstructured")
                .prop("ref", PropertyType::Reference, A_UUID)
                .multiple("weak", PropertyType::WeakReference, &[A_UUID, OUTSIDE_UUID])
                .prop("outside", PropertyType::Reference, OUTSIDE_UUID)
                .names(":childOrder", &[]),
        )
        .child(":hiddenchild", Node::typed("nt:unstructured"))
        .names(":childOrder", &["inner"]);
    let ordered = Node::typed("nt:unstructured")
        .child("a", a)
        .child(
            "b",
            Node::typed("nt:unstructured")
                .names(":childOrder", &[])
                .child_deep(),
        )
        .child(
            "c",
            Node::typed("nt:unstructured").names(":childOrder", &[]),
        )
        .ordered();
    let plain = Node::typed("nt:folder")
        .child(
            "x",
            Node::typed("nt:folder").child("deep", Node::typed("nt:folder")),
        )
        .child("y", Node::typed("nt:folder"));
    let unlisted = Node::typed("nt:unstructured")
        .child("p", Node::typed("nt:folder"))
        .child("q", Node::typed("nt:folder"))
        .child("r", Node::typed("nt:folder"))
        .names(":childOrder", &["p"]);
    let mixed = Node::typed("nt:folder")
        .mixin("mix:title")
        .mixin("mix:created")
        .prop(
            "jcr:created",
            PropertyType::Date,
            "2020-01-01T00:00:00.000Z",
        )
        .string("jcr:createdBy", "admin");
    store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("sling:Folder")
                .child("ordered", ordered)
                .child("plain", plain)
                .child("unlisted", unlisted)
                .child("mixed", mixed),
        )],
    )
}

trait Deep {
    fn child_deep(self) -> Self;
}

impl Deep for Node {
    /// A small subtree to check sharing by identity.
    fn child_deep(self) -> Self {
        let leaf = Node::typed("nt:folder").string("leaf", "yes");
        self.child("sub", Node::typed("nt:folder").child("leaf", leaf))
            .names(":childOrder", &["sub"])
    }
}

fn texts(
    store: &MemorySegments,
    head: RecordIdentifier,
    at: &str,
    name: &str,
) -> Option<Vec<String>> {
    let property = node(store, head, at)?.property(name).unwrap()?;
    Some(match property.values {
        PropertyValues::Single(value) => vec![value_text(&value)],
        PropertyValues::Multiple(values) => values.iter().map(value_text).collect(),
    })
}

fn order(store: &MemorySegments, head: RecordIdentifier, at: &str) -> Option<Vec<String>> {
    texts(store, head, at, ":childOrder")
}

fn record(store: &MemorySegments, head: RecordIdentifier, at: &str) -> RecordIdentifier {
    node(store, head, at).unwrap().record_identifier()
}

fn refused(lines: &[&str]) -> (Option<usize>, EditProblem) {
    let (mut store, head) = content();
    match apply(&mut store, head, lines) {
        Err(EditError::Refused { operation, problem }) => (operation, problem),
        Err(error) => panic!("store failure {error}"),
        Ok(_) => panic!("{lines:?} applied"),
    }
}

fn rule_of(problem: &EditProblem) -> &'static str {
    match problem {
        EditProblem::Refused { rule, .. } => rule,
        _ => "",
    }
}

#[test]
fn a_move_annotates_the_moved_node_and_shares_its_descendants() {
    let (mut store, head) = content();
    let old_sub = record(&store, head, "/content/ordered/b/sub");
    let old_b = record(&store, head, "/content/ordered/b");
    let written = apply(
        &mut store,
        head,
        &[r#"{"op":"move","from":"/content/ordered/b","to":"/content/plain/b"}"#],
    )
    .unwrap()
    .unwrap();
    let new = written.head;
    assert!(node(&store, new, "/content/ordered/b").is_none());
    assert_eq!(
        texts(&store, new, "/content/plain/b", ":source-path"),
        Some(vec!["/content/ordered/b".to_owned()])
    );
    assert_eq!(record(&store, new, "/content/plain/b/sub"), old_sub);
    assert_eq!(
        order(&store, new, "/content/ordered"),
        Some(vec!["a".into(), "c".into()])
    );
    assert_eq!(order(&store, new, "/content/plain"), None);
    assert_eq!(
        written.changes,
        [
            ContentChange {
                path: crate::writer::content_edit::fixture::path("/content/ordered"),
                before: Some(record(&store, head, "/content/ordered")),
                after: Some(record(&store, new, "/content/ordered")),
                scope: ChangeScope::Node,
            },
            ContentChange {
                path: crate::writer::content_edit::fixture::path("/content/ordered/b"),
                before: Some(old_b),
                after: None,
                scope: ChangeScope::Subtree,
            },
            ContentChange {
                path: crate::writer::content_edit::fixture::path("/content/plain/b"),
                before: None,
                after: Some(record(&store, new, "/content/plain/b")),
                scope: ChangeScope::Subtree,
            },
        ]
    );
}

#[test]
fn source_paths_follow_earlier_moves_and_skip_added_nodes() {
    let (mut store, head) = content();
    let written = apply(
        &mut store,
        head,
        &[
            r#"{"op":"move","from":"/content/ordered/b","to":"/content/plain/b"}"#,
            r#"{"op":"move","from":"/content/plain/b","to":"/content/plain/b2"}"#,
            r#"{"op":"move","from":"/content/plain/b2/sub","to":"/content/plain/sub"}"#,
            r#"{"op":"add-node","path":"/content/plain/fresh","primaryType":"nt:folder"}"#,
            r#"{"op":"move","from":"/content/plain/fresh","to":"/content/plain/fresh2"}"#,
        ],
    )
    .unwrap()
    .unwrap();
    let new = written.head;
    assert_eq!(
        texts(&store, new, "/content/plain/b2", ":source-path"),
        Some(vec!["/content/ordered/b".to_owned()])
    );
    assert_eq!(
        texts(&store, new, "/content/plain/sub", ":source-path"),
        Some(vec!["/content/ordered/b/sub".to_owned()])
    );
    assert_eq!(
        texts(&store, new, "/content/plain/fresh2", ":source-path"),
        None
    );
    // The sub node moved out of b2: b2's :childOrder loses it.
    assert_eq!(order(&store, new, "/content/plain/b2"), Some(Vec::new()));
}

#[test]
fn rename_keeps_the_position_on_an_orderable_parent() {
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"rename","path":"/content/ordered/a","name":"z"}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    assert_eq!(
        order(&store, new, "/content/ordered"),
        Some(vec!["z".into(), "b".into(), "c".into()])
    );
    assert_eq!(
        texts(&store, new, "/content/ordered/z", ":source-path"),
        Some(vec!["/content/ordered/a".to_owned()])
    );

    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"rename","path":"/content/ordered/c","name":"z"}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    assert_eq!(
        order(&store, new, "/content/ordered"),
        Some(vec!["a".into(), "b".into(), "z".into()])
    );
}

#[test]
fn order_before_rewrites_the_child_order() {
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"order-before","path":"/content/ordered/c","before":"a"}"#],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        order(&store, new.head, "/content/ordered"),
        Some(vec!["c".into(), "a".into(), "b".into()])
    );
    assert_eq!(new.changes.len(), 1);
    assert_eq!(new.changes[0].scope, ChangeScope::Node);

    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"order-before","path":"/content/ordered/a","before":null}"#],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        order(&store, new.head, "/content/ordered"),
        Some(vec!["b".into(), "c".into(), "a".into()])
    );

    // Already in place: nothing to do.
    let (mut store, head) = content();
    let unchanged = apply(
        &mut store,
        head,
        &[r#"{"op":"order-before","path":"/content/ordered/a","before":"b"}"#],
    )
    .unwrap();
    assert!(unchanged.is_none());
}

#[test]
fn add_and_remove_maintain_the_child_order_and_autocreate_what_is_determined() {
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[
            r#"{"op":"add-node","path":"/content/ordered/d","primaryType":"nt:unstructured","mixins":["mix:referenceable"],"children":{"k":{"primaryType":"my:defaulted"},"j":{"primaryType":"nt:folder"}}}"#,
            r#"{"op":"remove-node","path":"/content/ordered/a"}"#,
        ],
    )
    .unwrap()
    .unwrap()
    .head;
    assert_eq!(
        order(&store, new, "/content/ordered"),
        Some(vec!["b".into(), "c".into(), "d".into()])
    );
    assert_eq!(
        order(&store, new, "/content/ordered/d"),
        Some(vec!["k".into(), "j".into()])
    );
    let uuid = texts(&store, new, "/content/ordered/d", "jcr:uuid").unwrap();
    assert_eq!(uuid[0].len(), 36);
    assert_eq!(&uuid[0][14..15], "4");
    assert_eq!(
        texts(&store, new, "/content/ordered/d/k", "status"),
        Some(vec!["new".to_owned()])
    );
    assert_eq!(order(&store, new, "/content/ordered/d/j"), None);
}

#[test]
fn a_copy_rebuilds_identifiers_and_drops_what_workspace_copy_drops() {
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"copy","from":"/content/ordered/a","to":"/content/plain/a2"}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    let fresh = texts(&store, new, "/content/plain/a2", "jcr:uuid").unwrap();
    assert_ne!(fresh, [A_UUID.to_owned()]);
    assert_eq!(
        texts(&store, new, "/content/plain/a2/inner", "ref"),
        Some(fresh.clone())
    );
    assert_eq!(
        texts(&store, new, "/content/plain/a2/inner", "weak"),
        Some(vec![fresh[0].clone(), OUTSIDE_UUID.to_owned()])
    );
    assert_eq!(
        texts(&store, new, "/content/plain/a2/inner", "outside"),
        Some(vec![OUTSIDE_UUID.to_owned()])
    );
    assert_eq!(texts(&store, new, "/content/plain/a2", ":hidden"), None);
    assert_eq!(
        texts(&store, new, "/content/plain/a2", "jcr:lockOwner"),
        None
    );
    assert_eq!(
        texts(&store, new, "/content/plain/a2", "title"),
        Some(vec!["a".to_owned()])
    );
    let copy = node(&store, new, "/content/plain/a2").unwrap();
    assert!(copy.child_node(":hiddenchild").unwrap().is_none());
    assert_eq!(
        order(&store, new, "/content/plain/a2"),
        Some(vec!["inner".into()])
    );
    // The source is untouched.
    assert_eq!(
        record(&store, new, "/content/ordered/a"),
        record(&store, head, "/content/ordered/a")
    );

    // A subtree the copy rules leave alone is shared by identity.
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"copy","from":"/content/plain/x","to":"/content/ordered/x"}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    assert_eq!(
        record(&store, new, "/content/ordered/x"),
        record(&store, head, "/content/plain/x")
    );
    assert_eq!(
        order(&store, new, "/content/ordered"),
        Some(vec!["a".into(), "b".into(), "c".into(), "x".into()])
    );
}

#[test]
fn set_mixins_follows_node_delegate() {
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"set-mixins","path":"/content/mixed","mixins":["mix:created"]}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    let template = node(&store, new, "/content/mixed")
        .unwrap()
        .template()
        .unwrap();
    assert_eq!(template.mixin_types, ["mix:created"]);

    // Removing mix:created would make Oak drop jcr:created: refused.
    let (_, problem) =
        refused(&[r#"{"op":"set-mixins","path":"/content/mixed","mixins":["mix:title"]}"#]);
    assert_eq!(rule_of(&problem), "R-copy");

    // Adding mix:referenceable autocreates an identifier; mix:created
    // would need a timestamp froe does not invent.
    let (mut store, head) = content();
    let new = apply(
        &mut store,
        head,
        &[r#"{"op":"set-mixins","path":"/content/plain/y","mixins":["mix:referenceable"]}"#],
    )
    .unwrap()
    .unwrap()
    .head;
    assert!(texts(&store, new, "/content/plain/y", "jcr:uuid").is_some());
    let (_, problem) =
        refused(&[r#"{"op":"set-mixins","path":"/content/plain/y","mixins":["mix:created"]}"#]);
    assert_eq!(rule_of(&problem), "R-copy");
}

#[test]
fn structural_refusals_name_their_cause() {
    let cases: Vec<(&str, &str)> = vec![
        (
            r#"{"op":"move","from":"/content/ordered","to":"/content/ordered/a/in"}"#,
            "into-itself",
        ),
        (
            r#"{"op":"move","from":"/content/ordered/a","to":"/content/plain/x"}"#,
            "exists",
        ),
        (
            r#"{"op":"move","from":"/content/ordered/a","to":"/content/absent/a"}"#,
            "not-found",
        ),
        (
            r#"{"op":"order-before","path":"/content/plain/x","before":"y"}"#,
            "not-orderable",
        ),
        (
            r#"{"op":"order-before","path":"/content/unlisted/q","before":"r"}"#,
            "R-child-order",
        ),
        (
            r#"{"op":"move","from":"/content/plain/x","to":"/content/unlisted/x"}"#,
            "R-child-order",
        ),
        (
            r#"{"op":"add-node","path":"/content/plain/n","primaryType":"my:abstract"}"#,
            "type",
        ),
        (
            r#"{"op":"add-node","path":"/content/plain/n","primaryType":"mix:title"}"#,
            "type",
        ),
        (
            r#"{"op":"add-node","path":"/content/plain/n","primaryType":"nt:folder","mixins":["mix:created"]}"#,
            "R-copy",
        ),
    ];
    for (line, expected) in cases {
        let (_, problem) = refused(&[line]);
        let kind = match &problem {
            EditProblem::IntoItself { .. } => "into-itself",
            EditProblem::NodeExists { .. } => "exists",
            EditProblem::NodeNotFound { .. } => "not-found",
            EditProblem::NotOrderable { .. } => "not-orderable",
            EditProblem::InvalidNodeType { .. } => "type",
            EditProblem::Refused { rule, .. } => rule,
            other => panic!("{other:?}"),
        };
        assert_eq!(kind, expected, "{line}: {problem}");
    }

    // Supplying the autocreated items makes the same add valid.
    let (mut store, head) = content();
    apply(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/plain/n","primaryType":"nt:folder","mixins":["mix:created"],"properties":{"jcr:created":{"type":"Date","value":"2021-01-01T00:00:00.000Z"},"jcr:createdBy":{"type":"String","value":"me"}}}"#],
    )
    .unwrap()
    .unwrap();

    // A copy after an edit of its source is refused, before it is not.
    let (operation, problem) = refused(&[
        r#"{"op":"set","path":"/content/plain/x","property":"t","value":{"type":"String","value":"v"}}"#,
        r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
    ]);
    assert_eq!((operation, rule_of(&problem)), (Some(1), "R-copy"));
    let (mut store, head) = content();
    apply(
        &mut store,
        head,
        &[
            r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
            r#"{"op":"set","path":"/content/plain/x","property":"t","value":{"type":"String","value":"v"}}"#,
        ],
    )
    .unwrap()
    .unwrap();
}

#[test]
fn a_node_copied_in_the_batch_is_not_moved_in_it() {
    // Oak's copy commits first, so a later move of the copy would carry a
    // :source-path froe cannot derive from the stored state.
    let (_, problem) = refused(&[
        r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
        r#"{"op":"move","from":"/content/plain/x2/deep","to":"/content/plain/deep"}"#,
    ]);
    assert_eq!(rule_of(&problem), "R-copy");
    let (_, problem) = refused(&[
        r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
        r#"{"op":"rename","path":"/content/plain/x2","name":"x3"}"#,
    ]);
    assert_eq!(rule_of(&problem), "R-copy");
}

#[test]
fn removing_a_mixin_whose_residual_definition_matches_a_property_is_refused() {
    let (mut store, head) = store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("nt:folder").child(
                "n",
                Node::typed("nt:unstructured")
                    .mixin("my:residualMixin")
                    .string("anything", "v"),
            ),
        )],
    );
    let Err(EditError::Refused { problem, .. }) = apply(
        &mut store,
        head,
        &[r#"{"op":"set-mixins","path":"/content/n","mixins":[]}"#],
    ) else {
        panic!("the removal was accepted");
    };
    assert_eq!(rule_of(&problem), "R-copy");
}
