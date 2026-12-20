//! Every value a batch draws is in its `generated` log: the apply
//! publishes what its plan showed, and a `--generated` replay on an equal
//! store reproduces its logical digest — the approximate
//! counters' presence, values and names, and each Lucene file's
//! `uniqueKey` and `jcr:lastModified` included.

use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::{Scratch, write_edit_fixture};
use crate::writer::content_edit::session::values::GeneratedValue;
use crate::writer::content_edit::{
    EditOptions, GeneratedKind, PreparedEdit, parse_now, plan_edit, plan_replay,
};

const NOW: &str = "2024-02-29T13:14:15.678+02:00";

fn options(generated: Vec<GeneratedValue>) -> EditOptions {
    let (now, offset) = parse_now(NOW).unwrap();
    EditOptions {
        now: Some(now),
        time_zone_offset_minutes: offset,
        generated,
        ..EditOptions::default()
    }
}

/// A store whose synchronous Lucene definition and property definition
/// over `jcr:title` are both still to be built.
fn fixture(name: &str) -> Scratch {
    let scratch = Scratch::new(name);
    let lucene = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string(
            "codec",
            crate::index::lucene::documents::rules::OAK_CODEC_NAME,
        )
        .boolean("reindex", true)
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
        );
    let title = Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", &["jcr:title"])
        .boolean("reindex", true);
    let mut content = Node::typed("nt:unstructured");
    for index in 0..300 {
        content = content.child(
            &format!("n{index}"),
            Node::typed("nt:unstructured").string("jcr:title", &format!("t{index}")),
        );
    }
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured")
                    .child("lucene", lucene)
                    .child("title", title),
            ),
            ("content", content),
        ],
    );
    scratch
}

/// The second batch: incremental updates of both definitions.
fn additions() -> Vec<String> {
    (0..300)
        .map(|index| {
            format!(
                r#"{{"op":"add-node","path":"/content/m{index}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"u{index}"}}}}}}"#
            )
        })
        .collect()
}

/// The first batch: the rebuild both definitions are flagged for.
const REBUILD: &str =
    r#"{"op":"set","path":"/content","property":"x","value":{"type":"String","value":"y"}}"#;

/// Plans and applies `lines` with `generated` pinned; the plan's log.
fn apply(scratch: &Scratch, lines: &[&str], generated: Vec<GeneratedValue>) -> Vec<GeneratedValue> {
    let prepared =
        PreparedEdit::prepare(&scratch.0, operations(lines), options(generated)).unwrap();
    let shown = prepared.plan().staged.generated.clone();
    let outcome = prepared.apply().unwrap();
    assert_eq!(
        outcome.staged.generated, shown,
        "the apply drew what was shown"
    );
    shown
}

fn digest(scratch: &Scratch) -> String {
    let repository = Repository::open(&scratch.0).unwrap();
    let mut rendered = Vec::new();
    crate::tooling::digest::digest_repository(&repository, &mut rendered).unwrap();
    String::from_utf8(rendered).unwrap()
}

#[test]
fn a_replay_reproduces_the_digest_including_counters_and_index_files() {
    let added = additions();
    let added: Vec<&str> = added.iter().map(String::as_str).collect();

    let original = fixture("generated-original");
    let rebuilt = apply(&original, &[REBUILD], Vec::new());
    let updated = apply(&original, &added, Vec::new());

    let kinds =
        |log: &[GeneratedValue], kind| log.iter().filter(|value| value.kind == kind).count();
    for log in [&rebuilt, &updated] {
        assert_eq!(kinds(log, GeneratedKind::CounterSeed), 1, "{log:?}");
        assert!(kinds(log, GeneratedKind::UniqueKey) > 0, "{log:?}");
    }
    // `jcr:lastModified` is `System.currentTimeMillis()` when the file is
    // flushed: the batch's clock.
    let now = parse_now(NOW).unwrap().0.to_string();
    let stamps: Vec<&GeneratedValue> = rebuilt
        .iter()
        .filter(|value| value.property.ends_with("/jcr:lastModified"))
        .collect();
    assert_eq!(stamps.len(), kinds(&rebuilt, GeneratedKind::UniqueKey));
    assert!(
        stamps
            .iter()
            .all(|value| value.kind == GeneratedKind::Time && value.value == now)
    );
    let written = digest(&original);
    assert!(written.contains(":count_"), "600 inserts draw a counter");

    let replayed = fixture("generated-replayed");
    assert_eq!(apply(&replayed, &[REBUILD], rebuilt.clone()), rebuilt);
    assert_eq!(apply(&replayed, &added, updated.clone()), updated);
    assert_eq!(digest(&replayed), written);
}

#[test]
fn partial_overrides_allow_a_fresh_counter_seed_but_replay_requires_it() {
    let store = fixture("generated-counter-seed");
    let batch = operations(&[REBUILD]);
    let mut options = options(Vec::new());
    let plan = plan_edit(&store.0, &batch, &options).unwrap();
    options.generated = plan.staged.generated;
    plan_replay(&store.0, &batch, &options).unwrap();
    options
        .generated
        .retain(|pin| pin.kind != GeneratedKind::CounterSeed);
    let partial = plan_edit(&store.0, &batch, &options).unwrap();
    assert!(
        partial
            .staged
            .generated
            .iter()
            .any(|pin| pin.kind == GeneratedKind::CounterSeed)
    );
    let refused = plan_replay(&store.0, &batch, &options).unwrap_err();
    assert!(
        refused.to_string().contains("missing counter-seed"),
        "{refused}"
    );
}

const ADD_TRANSIENT: &str = r#"{"op":"add-node","path":"/content/transient","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;
const REMOVE_TRANSIENT: &str = r#"{"op":"remove-node","path":"/content/transient"}"#;

#[test]
fn a_net_empty_save_replays_its_generated_uuid_without_moving_the_head() {
    let scratch = Scratch::new("generated-empty-save");
    write_edit_fixture(&scratch.0);
    let batch = operations(&[ADD_TRANSIENT, REMOVE_TRANSIENT]);
    let preview = plan_edit(&scratch.0, &batch, &options(Vec::new())).unwrap();
    assert!(preview.is_empty());
    let log = preview.staged.generated;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].kind, GeneratedKind::Identifier);
    assert_eq!(log[0].path.as_str(), "/content/transient");
    let prepared = PreparedEdit::prepare_replay(&scratch.0, batch, options(log.clone())).unwrap();
    let outcome = prepared.apply().unwrap();
    assert_eq!(outcome.staged.generated, log);
    assert_eq!(outcome.head_after, outcome.head_before);
}

#[test]
fn an_empty_save_keeps_its_draw_before_the_next_save_at_the_same_path() {
    let scratch = Scratch::new("generated-between-saves");
    write_edit_fixture(&scratch.0);
    let batch = operations(&[
        ADD_TRANSIENT,
        REMOVE_TRANSIENT,
        r#"{"op":"copy","from":"/content/page","to":"/content/copied"}"#,
        ADD_TRANSIENT,
    ]);
    let preview = plan_edit(&scratch.0, &batch, &options(Vec::new())).unwrap();
    let log = preview.staged.generated;
    let identifiers: Vec<_> = log
        .iter()
        .filter(|entry| {
            entry.kind == GeneratedKind::Identifier && entry.path.as_str() == "/content/transient"
        })
        .collect();
    assert_eq!(identifiers.len(), 2);
    let prepared = PreparedEdit::prepare_replay(&scratch.0, batch, options(log.clone())).unwrap();
    let outcome = prepared.apply().unwrap();
    assert_eq!(outcome.staged.generated, log);
    let repository = Repository::open(&scratch.0).unwrap();
    let node = repository
        .node_at_path("/content/transient")
        .unwrap()
        .unwrap();
    let property = node.property("jcr:uuid").unwrap().unwrap();
    let crate::content::node::PropertyValues::Single(uuid) = property.values else {
        panic!("expected a single UUID");
    };
    assert_eq!(
        crate::writer::content_edit::node_types::value_text(&uuid),
        identifiers[1].value
    );
}
