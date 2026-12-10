//! Every value a batch draws is in its `generated` log: the apply
//! publishes what its plan showed, and a `--generated` replay on an equal
//! store writes an equal repository, byte for byte — the approximate
//! counters' presence, values and names, and each Lucene file's
//! `uniqueKey` and `jcr:lastModified` included.

use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::session::values::GeneratedValue;
use crate::writer::content_edit::{EditOptions, GeneratedKind, PreparedEdit, parse_now};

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
fn a_replay_writes_the_counters_and_index_files_byte_for_byte() {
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
