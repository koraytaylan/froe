use std::collections::BTreeSet;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::index::definition::IndexDefinition;
use crate::index::path_filter::PathVerdict;
use crate::index::property::key_encoding::keys_for_property;
use crate::index::property::type_predicate::TypePredicate;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node, standard_types, store};
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::memory_segments::MemorySegments;

use super::{IndexReport, maintain};

fn definitions() -> Node {
    Node::typed("nt:unstructured")
        .child(
            "title",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:title"]),
        )
        .child(
            "typed",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["status"])
                .names("declaringNodeTypes", &["nt:folder"]),
        )
        .child(
            "uuid",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:uuid"])
                .boolean("unique", true)
                .child(":index", Node::default()),
        )
        .child(
            "filtered",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:title"])
                .multiple("excludedPaths", PropertyType::String, &["/content/skip"]),
        )
        .child(
            "reference",
            Node::typed("oak:QueryIndexDefinition").string("type", "reference"),
        )
        .child(
            "lucene",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .multiple("async", PropertyType::String, &["async"]),
        )
        .child(
            "nrt",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .multiple("async", PropertyType::String, &["async", "nrt"]),
        )
}

fn indexed_store(extra: Vec<(&str, Node)>) -> (MemorySegments, RecordIdentifier) {
    let mut content = vec![
        ("oak:index", definitions()),
        (
            "content",
            Node::typed("nt:unstructured").child("skip", Node::typed("nt:unstructured")),
        ),
    ];
    content.extend(extra);
    store(&standard_types(), content)
}

/// Applies `lines`, runs the index cycle, and writes it.
fn edit(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
) -> Result<(RecordIdentifier, IndexReport), EditError> {
    let Some(written) = fixture::apply(store, head, lines)? else {
        return Ok((head, IndexReport::default()));
    };
    let (index_written, report) = {
        let (tree, report) = maintain(store, head, written.root, &written.changes)?;
        let mut writer = fixture::writer();
        let index_written = tree.write(&mut writer)?;
        let segments = writer.finish()?;
        (
            index_written.map(|written| (written.head, segments)),
            report,
        )
    };
    match index_written {
        Some((new_head, segments)) => {
            store.segments.extend(segments.segments);
            Ok((new_head, report))
        }
        None => Ok((written.head, report)),
    }
}

fn root(store: &MemorySegments, head: RecordIdentifier) -> NodeState<'_> {
    NodeState::new(store, head)
        .child_node("root")
        .unwrap()
        .unwrap()
}

/// The `(key, path)` pairs a mirror holds, read back.
fn mirror(
    store: &MemorySegments,
    head: RecordIdentifier,
    definition: &str,
    storage: &str,
) -> BTreeSet<(String, String)> {
    let mut entries = BTreeSet::new();
    let Some(index) = root(store, head)
        .child_node("oak:index")
        .unwrap()
        .unwrap()
        .child_node(definition)
        .unwrap()
        .unwrap()
        .child_node(storage)
        .unwrap()
    else {
        return entries;
    };
    for (key, node) in index.child_node_entries().unwrap() {
        let mut pending = vec![(String::new(), node)];
        while let Some((path, node)) = pending.pop() {
            if matches!(
                node.property("match")
                    .unwrap()
                    .map(|property| property.values),
                Some(PropertyValues::Single(PropertyValue::Boolean(true)))
            ) {
                entries.insert((
                    key.clone(),
                    if path.is_empty() {
                        "/".to_owned()
                    } else {
                        path.clone()
                    },
                ));
            }
            let children = node.child_node_entries().unwrap();
            assert!(
                !children.is_empty() || node.property("match").unwrap().is_some(),
                "an empty mirror node survived pruning under {key}{path}"
            );
            for (name, child) in children {
                pending.push((format!("{path}/{name}"), child));
            }
        }
    }
    entries
}

fn unique_entries(store: &MemorySegments, head: RecordIdentifier) -> BTreeSet<(String, String)> {
    let index = root(store, head)
        .child_node("oak:index")
        .unwrap()
        .unwrap()
        .child_node("uuid")
        .unwrap()
        .unwrap()
        .child_node(":index")
        .unwrap()
        .unwrap();
    let mut entries = BTreeSet::new();
    for (key, node) in index.child_node_entries().unwrap() {
        if let Some(entry) = node.property("entry").unwrap()
            && let PropertyValues::Multiple(values) = entry.values
        {
            for value in values {
                entries.insert((key.clone(), value_text(&value)));
            }
        }
    }
    entries
}

/// What a rebuild of `definition` over the whole content would hold.
fn rebuilt(
    store: &MemorySegments,
    head: RecordIdentifier,
    name: &str,
) -> BTreeSet<(String, String)> {
    let content_root = root(store, head);
    let node = content_root
        .child_node("oak:index")
        .unwrap()
        .unwrap()
        .child_node(name)
        .unwrap()
        .unwrap();
    let path = format!("/oak:index/{name}");
    let definition = IndexDefinition::read(&node, &path).unwrap();
    let predicate =
        TypePredicate::new(&content_root, &definition.property.declaring_node_types).unwrap();
    let mut entries = BTreeSet::new();
    let mut pending = vec![("/".to_owned(), content_root)];
    while let Some((path, node)) = pending.pop() {
        for (child_name, child) in node.child_node_entries().unwrap() {
            if child_name.starts_with(':')
                || child_name == "oak:index"
                || child_name == "jcr:system"
            {
                continue;
            }
            let child_path = if path == "/" {
                format!("/{child_name}")
            } else {
                format!("{path}/{child_name}")
            };
            pending.push((child_path, child));
        }
        if definition.path_filter.filter(&path) != PathVerdict::Include {
            continue;
        }
        if !predicate.is_empty() && !predicate.test(&node).unwrap() {
            continue;
        }
        for property_name in &definition.property.property_names {
            if let Some(property) = node.property(property_name).unwrap() {
                for key in keys_for_property(
                    &property,
                    &definition.property.value_pattern,
                    &definition.path,
                )
                .unwrap()
                {
                    entries.insert((key, path.clone()));
                }
            }
        }
    }
    entries
}

/// Every strong reference in the content, as the reference index holds it.
fn references(
    store: &MemorySegments,
    head: RecordIdentifier,
    weak: bool,
) -> BTreeSet<(String, String)> {
    let mut entries = BTreeSet::new();
    let mut pending = vec![(String::new(), root(store, head))];
    while let Some((path, node)) = pending.pop() {
        for property in node.stored_properties().unwrap() {
            let wanted = if weak {
                PropertyType::WeakReference
            } else {
                PropertyType::Reference
            };
            if property.property_type != wanted {
                continue;
            }
            let values = match &property.values {
                PropertyValues::Single(value) => vec![value_text(value)],
                PropertyValues::Multiple(values) => values.iter().map(value_text).collect(),
            };
            for value in values {
                let location = if path.is_empty() {
                    property.name.clone()
                } else {
                    format!("{path}/{}", property.name)
                };
                entries.insert((value, format!("/{location}")));
            }
        }
        for (name, child) in node.child_node_entries().unwrap() {
            if name.starts_with(':') || name == "oak:index" || name == "jcr:system" {
                continue;
            }
            let child_path = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            pending.push((child_path, child));
        }
    }
    entries
}

struct Generator(u64);

impl Generator {
    fn next(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

/// One operation over the generated tree under `/content`.
fn generated_operation(
    generator: &mut Generator,
    live: &mut Vec<String>,
    counter: &mut usize,
    uuids: &[String],
) -> String {
    let titles = ["alpha", "beta", "gamma", "two words", "x/y", ""];
    let pick =
        |generator: &mut Generator, live: &Vec<String>| live[generator.next(live.len())].clone();
    match generator.next(8) {
        0 | 1 => {
            *counter += 1;
            let parent = pick(generator, live);
            let path = format!("{parent}/n{counter}");
            let primary = if generator.next(2) == 0 {
                "nt:folder"
            } else {
                "nt:unstructured"
            };
            let mixins = if generator.next(3) == 0 {
                r#","mixins":["mix:referenceable"]"#
            } else {
                ""
            };
            let title = titles[generator.next(titles.len())];
            live.push(path.clone());
            format!(
                r#"{{"op":"add-node","path":"{path}","primaryType":"{primary}"{mixins},"properties":{{"jcr:title":{{"type":"String","value":"{title}"}},"status":{{"type":"String","values":["s{}","t"]}}}}}}"#,
                generator.next(3)
            )
        }
        2 => {
            let path = pick(generator, live);
            let title = titles[generator.next(titles.len())];
            format!(
                r#"{{"op":"set","path":"{path}","property":"jcr:title","value":{{"type":"String","value":"{title}"}}}}"#
            )
        }
        3 if !uuids.is_empty() => {
            let path = pick(generator, live);
            let target = &uuids[generator.next(uuids.len())];
            let kind = if generator.next(2) == 0 {
                "Reference"
            } else {
                "WeakReference"
            };
            format!(
                r#"{{"op":"set","path":"{path}","property":"ref","value":{{"type":"{kind}","value":"{target}"}}}}"#
            )
        }
        4 => {
            let path = pick(generator, live);
            format!(
                // Multi-valued, as the added nodes carry it: Oak refuses a
                // single value over an array (`ValueFormatException`).
                r#"{{"op":"set","path":"{path}","property":"status","value":{{"type":"String","values":["s{}"]}}}}"#,
                generator.next(3)
            )
        }
        5 if live.len() > 2 => {
            *counter += 1;
            let from = pick(generator, live);
            let parent = pick(generator, live);
            if parent.starts_with(&from) {
                return format!(r#"{{"op":"test","path":"{from}","exists":true}}"#);
            }
            let to = format!("{parent}/m{counter}");
            for entry in live.iter_mut() {
                if *entry == from || entry.starts_with(&format!("{from}/")) {
                    *entry = format!("{to}{}", &entry[from.len()..]);
                }
            }
            format!(r#"{{"op":"move","from":"{from}","to":"{to}"}}"#)
        }
        _ => {
            let path = pick(generator, live);
            format!(r#"{{"op":"remove-property","path":"{path}","property":"jcr:title"}}"#)
        }
    }
}

fn all_uuids(store: &MemorySegments, head: RecordIdentifier) -> Vec<String> {
    unique_entries(store, head)
        .into_iter()
        .map(|(key, _)| key)
        .collect()
}

#[test]
fn incremental_maintenance_equals_a_rebuild_over_generated_batches() {
    let (mut store, mut head) = indexed_store(Vec::new());
    let mut generator = Generator(0x9E37_79B9_7F4A_7C15);
    let mut live = vec!["/content".to_owned(), "/content/skip".to_owned()];
    let mut counter = 0;
    let mut applied = 0;
    for _batch in 0..40 {
        let uuids = all_uuids(&store, head);
        let mut lines = Vec::new();
        for _ in 0..=generator.next(6) {
            lines.push(generated_operation(
                &mut generator,
                &mut live,
                &mut counter,
                &uuids,
            ));
        }
        // Oak's `ReferenceEditor` does not index a strong reference added in
        // a commit that moves (removes and re-adds) its target — a quirk
        // froe reproduces and a rebuild does not have. Keep the two apart so
        // the comparison with a rebuild stays meaningful.
        if lines.iter().any(|line| line.contains(r#""op":"move""#)) {
            lines.retain(|line| !line.contains(r#""type":"Reference""#));
        }
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        match edit(&mut store, head, &lines) {
            Ok((new_head, report)) => {
                applied += 1;
                head = new_head;
                assert_eq!(
                    report.on_lane,
                    [
                        ("/oak:index/lucene".to_owned(), "async".to_owned()),
                        ("/oak:index/nrt".to_owned(), "async".to_owned())
                    ]
                );
            }
            // A remove-property of an absent title, or a move onto a
            // generated name already taken: the batch is refused whole and
            // the generator's view is resynchronised from the store.
            Err(EditError::Refused { .. }) => {
                live = live_nodes(&store, head);
            }
            Err(other) => panic!("{other}"),
        }
        for name in ["title", "typed", "filtered"] {
            assert_eq!(
                mirror(&store, head, name, ":index"),
                rebuilt(&store, head, name),
                "{name} after {lines:?}"
            );
        }
        assert_eq!(unique_entries(&store, head), rebuilt(&store, head, "uuid"));
        assert_eq!(
            mirror(&store, head, "reference", ":references"),
            references(&store, head, false),
            "{lines:?}"
        );
        assert_eq!(
            mirror(&store, head, "reference", ":weakreferences"),
            references(&store, head, true)
        );
    }
    assert!(counter > 20, "the generator added too little");
    assert!(applied >= 25, "only {applied} of 40 batches applied");
}

fn live_nodes(store: &MemorySegments, head: RecordIdentifier) -> Vec<String> {
    let mut live = Vec::new();
    let content = root(store, head).child_node("content").unwrap().unwrap();
    let mut pending = vec![("/content".to_owned(), content)];
    while let Some((path, node)) = pending.pop() {
        for (name, child) in node.child_node_entries().unwrap() {
            pending.push((format!("{path}/{name}"), child));
        }
        live.push(path);
    }
    live
}

fn rule(result: Result<(RecordIdentifier, IndexReport), EditError>) -> String {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => format!("{rule} {}", details.split(':').next().unwrap_or("")),
        Err(other) => format!("other {other}"),
        Ok(_) => "accepted".to_owned(),
    }
}

#[test]
fn a_duplicate_unique_key_and_a_dangling_reference_are_refused() {
    let (mut store, head) = indexed_store(Vec::new());
    let (head, _) = edit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/target","primaryType":"nt:unstructured","properties":{"jcr:uuid":{"type":"String","value":"0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21"}}}"#],
    )
    .unwrap();
    assert_eq!(
        rule(edit(
            &mut store,
            head,
            &[
                r#"{"op":"add-node","path":"/content/dup","primaryType":"nt:unstructured","properties":{"jcr:uuid":{"type":"String","value":"0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21"}}}"#
            ]
        )),
        "IndexUpdate constraint 30"
    );
    let (head, _) = edit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/referrer","primaryType":"nt:unstructured","properties":{"ref":{"type":"Reference","value":"0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21"}}}"#],
    )
    .unwrap();
    assert_eq!(
        rule(edit(
            &mut store,
            head,
            &[r#"{"op":"remove-node","path":"/content/target"}"#]
        )),
        "ReferenceEditor constraint integrity 1"
    );
    // Removing the referrer in the same batch frees the target.
    assert_eq!(
        rule(edit(
            &mut store,
            head,
            &[
                r#"{"op":"remove-node","path":"/content/referrer"}"#,
                r#"{"op":"remove-node","path":"/content/target"}"#
            ]
        )),
        "accepted"
    );
}

#[test]
fn index_states_oak_would_act_on_are_refused() {
    for (definition, expected) in [
        (
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["p"])
                .boolean("reindex", true),
            "R-reindex",
        ),
        (
            Node::typed("oak:QueryIndexDefinition").string("type", "mystery"),
            "R-reindex",
        ),
        (
            Node::typed("oak:QueryIndexDefinition").string("type", "counter"),
            "R-sync-counter",
        ),
        (
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .multiple("async", PropertyType::String, &["async", "sync"]),
            "R-hybrid",
        ),
        (
            Node::typed("oak:QueryIndexDefinition").string("type", "property"),
            "R-no-property-names",
        ),
    ] {
        let (mut store, head) = store(
            &standard_types(),
            vec![
                (
                    "oak:index",
                    Node::typed("nt:unstructured").child("odd", definition),
                ),
                ("content", Node::typed("nt:unstructured")),
            ],
        );
        let result = edit(
            &mut store,
            head,
            &[
                r#"{"op":"set","path":"/content","property":"p","value":{"type":"String","value":"v"}}"#,
            ],
        );
        assert_eq!(rule(result).split(' ').next(), Some(expected));
    }
}

#[test]
fn every_selected_property_definition_gets_an_index_node() {
    let (mut store, head) = indexed_store(Vec::new());
    let (head, report) = edit(
        &mut store,
        head,
        &[r#"{"op":"set","path":"/content","property":"unindexed","value":{"type":"String","value":"v"}}"#],
    )
    .unwrap();
    let index = root(&store, head).child_node("oak:index").unwrap().unwrap();
    for name in ["title", "typed", "uuid", "filtered"] {
        let definition = index.child_node(name).unwrap().unwrap();
        let storage = definition.child_node(":index").unwrap().unwrap();
        assert!(storage.child_node_entries().unwrap().is_empty(), "{name}");
    }
    assert!(
        report
            .maintained
            .iter()
            .all(|delta| delta.added.is_empty() && delta.removed.is_empty())
    );
}

#[test]
fn a_node_removed_and_re_added_with_its_identifier_keeps_new_references_indexed() {
    // Oak's diff sees one changed node with the same jcr:uuid, so the
    // identifier never leaves and a reference added to it is indexed.
    let uuid = "0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21";
    let target = format!(
        r#"{{"op":"add-node","path":"/content/target","primaryType":"nt:unstructured","properties":{{"jcr:uuid":{{"type":"String","value":"{uuid}"}}}}}}"#
    );
    let (mut store, head) = indexed_store(Vec::new());
    let (head, _) = edit(&mut store, head, &[&target]).unwrap();
    let reference = format!(
        r#"{{"op":"set","path":"/content","property":"link","value":{{"type":"Reference","value":"{uuid}"}}}}"#
    );
    let (head, _) = edit(
        &mut store,
        head,
        &[
            r#"{"op":"remove-node","path":"/content/target"}"#,
            &target,
            &reference,
        ],
    )
    .unwrap();
    assert_eq!(
        mirror(&store, head, "reference", ":references"),
        BTreeSet::from([(uuid.to_owned(), "/content/link".to_owned())])
    );
}
