//! The session's values through the whole operation, on stores on disk
//! (`write-session-semantics.md` §1–§3, §6–§8, §10): what Oak generates,
//! what its editors write at commit, and what its session refuses.

use crate::content::node::{NodeState, PropertyValues};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::problem::EditProblem;
use crate::writer::content_edit::{
    EditError, EditOptions, EditOutcome, GeneratedKind, apply_edit, parse_now,
};

const NOW: &str = "2024-02-29T13:14:15.678+02:00";

fn options() -> EditOptions {
    let (now, offset) = parse_now(NOW).unwrap();
    EditOptions {
        user: "editor".to_owned(),
        now: Some(now),
        time_zone_offset_minutes: offset,
        ..EditOptions::default()
    }
}

fn fixture(name: &str) -> Scratch {
    let scratch = Scratch::new(name);
    let content = Node::typed("sling:Folder")
        .child(
            "page",
            Node::typed("nt:unstructured").string("jcr:title", "Home"),
        )
        .child("typeless", Node::default())
        .child(
            "strict",
            Node::typed("my:strict")
                .string("title", "s")
                .child("body", Node::typed("nt:folder")),
        );
    disk_store(&scratch.0, &standard_types(), vec![("content", content)]);
    scratch
}

fn run(scratch: &Scratch, lines: &[&str]) -> Result<EditOutcome, EditError> {
    apply_edit(&scratch.0, operations(lines), options())
}

fn node<'repository>(
    repository: &'repository Repository,
    at: &str,
) -> Option<NodeState<'repository>> {
    repository.node_at_path(at).unwrap()
}

fn text(scratch: &Scratch, at: &str, name: &str) -> Option<String> {
    let repository = Repository::open(&scratch.0).unwrap();
    let node = node(&repository, at)?;
    node.property(name)
        .unwrap()
        .map(|property| match property.values {
            PropertyValues::Single(value) => value_text(&value),
            PropertyValues::Multiple(values) => {
                values.iter().map(value_text).collect::<Vec<_>>().join(",")
            }
        })
}

fn session_refusal(result: Result<EditOutcome, EditError>) -> String {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => format!("{rule}: {details}"),
        Err(other) => format!("other: {other}"),
        Ok(_) => "accepted".to_owned(),
    }
}

#[test]
fn autocreated_values_come_from_the_session_clock_and_user_and_are_logged() {
    let scratch = fixture("autocreated");
    let outcome = run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","mixins":["mix:created","mix:lastModified","mix:referenceable"]}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/n", "jcr:created").as_deref(),
        Some(NOW)
    );
    assert_eq!(
        text(&scratch, "/content/n", "jcr:lastModified").as_deref(),
        Some(NOW)
    );
    assert_eq!(
        text(&scratch, "/content/n", "jcr:createdBy").as_deref(),
        Some("editor")
    );
    assert_eq!(
        text(&scratch, "/content/n", "jcr:lastModifiedBy").as_deref(),
        Some("editor")
    );
    let uuid = text(&scratch, "/content/n", "jcr:uuid").unwrap();
    assert_eq!(uuid.len(), 36);
    let logged: Vec<(&str, GeneratedKind, &str)> = outcome
        .staged
        .generated
        .iter()
        .map(|value| (value.property.as_str(), value.kind, value.value.as_str()))
        .collect();
    assert!(logged.contains(&("jcr:created", GeneratedKind::Time, NOW)));
    assert!(logged.contains(&("jcr:createdBy", GeneratedKind::User, "editor")));
    assert!(logged.contains(&("jcr:uuid", GeneratedKind::Identifier, uuid.as_str())));
}

#[test]
fn a_supplied_protected_value_is_refused_and_an_unprotected_one_kept() {
    let scratch = fixture("supplied");
    // jcr:created is protected under mix:created (§10.1).
    let refusal = session_refusal(run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:folder","mixins":["mix:created"],"properties":{"jcr:created":{"type":"Date","value":"2021-01-01T00:00:00.000Z"}}}"#,
        ],
    ));
    assert!(refusal.contains("is protected"), "{refusal}");
    // jcr:uuid too, on a referenceable node…
    let refusal = session_refusal(run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{"jcr:uuid":{"type":"String","value":"0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21"}}}"#,
        ],
    ));
    assert!(refusal.contains("is protected"), "{refusal}");
    // …but jcr:lastModified is not protected under mix:lastModified.
    run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:folder","mixins":["mix:lastModified"],"properties":{"jcr:lastModified":{"type":"Date","value":"2021-01-01T00:00:00.000Z"}}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/n", "jcr:lastModified").as_deref(),
        Some("2021-01-01T00:00:00.000Z")
    );
}

#[test]
fn an_atomic_counter_consolidates_each_increment_at_commit() {
    let scratch = fixture("counter");
    run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/c","primaryType":"nt:unstructured","mixins":["mix:atomicCounter"],"properties":{"oak:increment":{"type":"Long","value":5}}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/c", "oak:counter").as_deref(),
        Some("5")
    );
    assert_eq!(
        text(&scratch, "/content/c", ":oak-counter-").as_deref(),
        Some("5")
    );
    assert_eq!(text(&scratch, "/content/c", ":rev-").as_deref(), Some("1"));
    assert_eq!(text(&scratch, "/content/c", "oak:increment"), None);
    let outcome = run(
        &scratch,
        &[
            r#"{"op":"set","path":"/content/c","property":"oak:increment","value":{"type":"Long","value":-2}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/c", "oak:counter").as_deref(),
        Some("3")
    );
    assert_eq!(text(&scratch, "/content/c", ":rev-").as_deref(), Some("2"));
    assert_eq!(text(&scratch, "/content/c", "oak:increment"), None);
    assert!(
        outcome
            .staged
            .generated
            .iter()
            .any(|value| value.kind == GeneratedKind::Counter && value.value == "3")
    );
    // Not a counter: the increment is an ordinary property.
    run(
        &scratch,
        &[
            r#"{"op":"set","path":"/content/page","property":"oak:increment","value":{"type":"Long","value":1}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/page", "oak:increment").as_deref(),
        Some("1")
    );
}

#[test]
fn a_node_added_without_a_type_gets_its_parents_default() {
    let scratch = fixture("default-type");
    run(&scratch, &[r#"{"op":"add-node","path":"/content/added"}"#]).unwrap();
    assert_eq!(
        text(&scratch, "/content/added", "jcr:primaryType").as_deref(),
        Some("nt:unstructured")
    );
}

/// `TypeEditor` writes the default into its builder but validates the
/// after state the diff reported, which has no `jcr:primaryType`: a moved
/// typeless node fails code 21 (Oak 1.90.0; task 1210, interop I-8a).
#[test]
fn a_moved_typeless_node_fails_the_mandatory_primary_type() {
    let scratch = fixture("default-type-moved");
    let Err(error) = run(
        &scratch,
        &[r#"{"op":"move","from":"/content/typeless","to":"/content/typed"}"#],
    ) else {
        panic!("a moved typeless node was accepted");
    };
    let message = error.to_string();
    assert!(message.contains("constraint 21"), "{message}");
    assert!(message.contains("jcr:primaryType"), "{message}");
}

#[test]
fn a_typeless_child_of_a_node_validated_in_full_fails_constraint_one() {
    // A mixin added to /content makes TypeEditor validate it in full:
    // `checkNodeTypeConstraints` reads its children before any default is
    // written, and the typeless one fails `createEffectiveType` — "The
    // primary type null does not exist", code 1. Moving a subtree that
    // holds a typeless node does the same.
    let scratch = fixture("typeless-child");
    let refusal = session_refusal(run(
        &scratch,
        &[r#"{"op":"set-mixins","path":"/content","mixins":["mix:title"]}"#],
    ));
    assert!(
        refusal.starts_with("TypeEditor: constraint 1: the primary type null does not exist"),
        "{refusal}"
    );
}

#[test]
fn a_replaced_binary_is_refused_even_when_converted_to_a_string() {
    use super::operation_tests::{assert_changed_binary_refused, set_binary_file};

    let scratch = fixture("changed-converted-file");
    let input = Scratch::new("converted-file");
    let file = input.0.join("input.bin");
    std::fs::write(&file, b"hi").unwrap();
    let prepared = super::PreparedEdit::prepare(
        &scratch.0,
        vec![set_binary_file("/content/strict", "pattern", &file)],
        options(),
    )
    .unwrap();
    assert_eq!(prepared.plan().staged.binaries.len(), 0);
    std::fs::write(&file, b"ho").unwrap();
    assert_changed_binary_refused(prepared, &file);
}

#[test]
fn an_external_binary_converted_to_a_string_is_read_from_its_blob_store() {
    // `pattern` requires STRING: Oak reads the binary's content
    // (`Conversions.convert(Blob).toString()`). An in-memory `0x` id carries
    // it; a data-store id needs the --data-store this run does not name.
    let scratch = fixture("binary-conversion");
    run(
        &scratch,
        &[
            r#"{"op":"set","path":"/content/strict","property":"pattern","value":{"type":"Binary","value":{"external":"0x6869"}}}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/strict", "pattern").as_deref(),
        Some("hi")
    );
    let digest = "a".repeat(64);
    let line = format!(
        r#"{{"op":"set","path":"/content/strict","property":"pattern","value":{{"type":"Binary","value":{{"external":"{digest}#2"}}}}}}"#
    );
    let refusal = session_refusal(run(&scratch, &[&line]));
    assert!(refusal.starts_with("R-external-blob-store:"), "{refusal}");
}

#[test]
fn lock_and_unlock_follow_the_lock_manager() {
    let scratch = fixture("locks");
    let lock = r#"{"op":"lock","path":"/content/page","deep":true}"#;
    let unlock = r#"{"op":"unlock","path":"/content/page"}"#;
    let refusal = session_refusal(run(&scratch, &[lock]));
    assert!(refusal.contains("LockException"), "{refusal}");
    let outcome = run(
        &scratch,
        &[
            r#"{"op":"set-mixins","path":"/content/page","mixins":["mix:lockable"]}"#,
            lock,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/page", "jcr:lockIsDeep").as_deref(),
        Some("true")
    );
    assert_eq!(
        text(&scratch, "/content/page", "jcr:lockOwner").as_deref(),
        Some("editor")
    );
    assert!(
        outcome
            .staged
            .generated
            .iter()
            .any(|value| value.property == "jcr:lockOwner" && value.kind == GeneratedKind::User)
    );
    assert!(session_refusal(run(&scratch, &[lock])).contains("already locked"));
    run(&scratch, &[unlock]).unwrap();
    assert_eq!(text(&scratch, "/content/page", "jcr:lockIsDeep"), None);
    assert_eq!(text(&scratch, "/content/page", "jcr:lockOwner"), None);
    assert!(session_refusal(run(&scratch, &[unlock])).contains("not locked"));
}

#[test]
fn set_primary_type_autocreates_and_rewrites_the_child_order() {
    let scratch = fixture("primary-type");
    run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/page/a","primaryType":"nt:unstructured"}"#,
            r#"{"op":"set-primary-type","path":"/content/page","primaryType":"my:defaulted"}"#,
        ],
    )
    .unwrap();
    assert_eq!(
        text(&scratch, "/content/page", "jcr:primaryType").as_deref(),
        Some("my:defaulted")
    );
    assert_eq!(
        text(&scratch, "/content/page", "status").as_deref(),
        Some("new")
    );
    // my:defaulted is not orderable: the child order is removed.
    assert_eq!(text(&scratch, "/content/page", ":childOrder"), None);
    for (primary_type, expected) in [("my:abstract", "abstract"), ("mix:title", "mixin")] {
        let line = format!(
            r#"{{"op":"set-primary-type","path":"/content/page","primaryType":"{primary_type}"}}"#
        );
        let Err(EditError::Refused { problem, .. }) = run(&scratch, &[&line]) else {
            panic!("{line} accepted");
        };
        assert!(problem.to_string().contains(expected), "{problem}");
    }
}

#[test]
fn removing_a_mixin_removes_the_items_only_it_defined() {
    let scratch = fixture("mixin-removal");
    run(
        &scratch,
        &[
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","mixins":["mix:created","my:residualMixin"],"properties":{"anything":{"type":"String","value":"v"}}}"#,
        ],
    )
    .unwrap();
    run(
        &scratch,
        &[r#"{"op":"set-mixins","path":"/content/n","mixins":[]}"#],
    )
    .unwrap();
    // The protected definitions are gone; nt:unstructured's residual one
    // is not protected, so Oak removes what they matched.
    assert_eq!(text(&scratch, "/content/n", "jcr:created"), None);
    assert_eq!(text(&scratch, "/content/n", "jcr:createdBy"), None);
    // A residual mixin's property still matches the primary type's.
    assert_eq!(
        text(&scratch, "/content/n", "anything").as_deref(),
        Some("v")
    );
    // An empty NAMES jcr:mixinTypes stays.
    let repository = Repository::open(&scratch.0).unwrap();
    let template = node(&repository, "/content/n").unwrap().template().unwrap();
    assert!(template.has_mixin_types);
    assert_eq!(template.mixin_types, Vec::<String>::new());
}

#[test]
fn value_constraints_run_java_regular_expressions_and_ranges() {
    let scratch = fixture("constraints");
    let set = |value: &str| {
        format!(
            r#"{{"op":"set","path":"/content/strict","property":"pattern","value":{{"type":"String","value":"{value}"}}}}"#
        )
    };
    run(&scratch, &[&set("abc")]).unwrap();
    let refusal = session_refusal(run(&scratch, &[&set("ABC")]));
    assert!(refusal.starts_with("TypeEditor: constraint 5"), "{refusal}");
}

/// The apply under the lock publishes exactly the values the plan it
/// shows generated — the random `jcr:uuid` included — and a later run
/// given that log (`--generated`) on another store with another clock
/// writes them again.
#[test]
fn the_apply_publishes_the_values_its_plan_showed_and_a_replay_reuses_them() {
    let scratch = fixture("replay");
    let batch = operations(&[
        r#"{"op":"add-node","path":"/content/n","primaryType":"nt:folder","mixins":["mix:referenceable","mix:created"]}"#,
    ]);
    let prepared =
        crate::writer::content_edit::PreparedEdit::prepare(&scratch.0, batch.clone(), options())
            .unwrap();
    let shown = prepared.plan().staged.generated.clone();
    let outcome = prepared.apply().unwrap();
    assert_eq!(outcome.staged.generated, shown);
    let uuid = text(&scratch, "/content/n", "jcr:uuid").unwrap();
    assert!(
        shown
            .iter()
            .any(|value| value.kind == GeneratedKind::Identifier && value.value == uuid)
    );

    let other = fixture("replay-other");
    let replayed = apply_edit(
        &other.0,
        batch,
        EditOptions {
            generated: shown.clone(),
            ..EditOptions::default()
        },
    )
    .unwrap();
    assert_eq!(replayed.staged.generated, shown);
    assert_eq!(text(&other, "/content/n", "jcr:uuid"), Some(uuid));
    assert_eq!(
        text(&other, "/content/n", "jcr:created").as_deref(),
        Some(NOW)
    );
    assert_eq!(
        text(&other, "/content/n", "jcr:createdBy").as_deref(),
        Some("editor")
    );
}
