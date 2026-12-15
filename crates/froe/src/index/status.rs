//! `:status` and `:index-definition`: the two hidden children the fulltext
//! editor family maintains beside a definition, and the drift comparison
//! Oak's Lucene index-information provider performs between them.
//!
//! Only the fulltext editors write these. The property, reference and counter
//! editors write neither, so their absence beside one of those definitions is
//! not a defect. `docs/analysis/index-definitions.md` §6 records what each
//! property means, which state the stored clone is taken from, and why
//! `creationTimestamp` is absent right after a reindex or an import.

use std::collections::{BTreeSet, HashSet};

use crate::content::node::{NodeState, PropertyState};
use crate::content::property::PropertyValue;
use crate::index::{IndexError, IndexResult, strict_string, values_of};
use crate::segment::record::RecordIdentifier;

/// The name of the status child.
pub const STATUS_NODE_NAME: &str = ":status";

/// The name of the stored-definition child.
pub const STORED_DEFINITION_NODE_NAME: &str = ":index-definition";

/// The property names the drift comparison ignores on both sides, at every
/// depth, beside every hidden property name.
pub const DRIFT_IGNORED_PROPERTY_NAMES: [&str; 2] = ["reindex", "reindexCount"];

/// The `:status` node beside a fulltext definition.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct StatusNode {
    /// `uid`, time-increasing decimal epoch milliseconds in a `STRING`, read
    /// back strictly as Oak reads it.
    pub unique_identifier: Option<String>,
    /// `lastUpdated`, a `DATE` in its stored form: the cycle's
    /// `indexingCheckpointTime` commit attribute when it had one, wall-clock
    /// otherwise.
    pub last_updated: Option<String>,
    /// `indexedNodes`, a **per-cycle** counter the editor context resets on
    /// every cycle. It is not a document count, and comparing it with a
    /// Lucene document count is a category error.
    pub indexed_nodes: Option<i64>,
    /// `reindexCompletionTimestamp`, a `DATE`, written on the reindex path
    /// and removed again by the next `ReindexOperations.apply`.
    pub reindex_completion_timestamp: Option<String>,
}

impl StatusNode {
    /// Reads `:status` from a definition node, or `None` when it is absent —
    /// which is the state of every property, reference and counter
    /// definition, and of a fulltext one whose last cycle changed nothing.
    pub fn read(definition: &NodeState<'_>) -> IndexResult<Option<Self>> {
        let Some(node) = definition.child_node(STATUS_NODE_NAME)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            unique_identifier: strict_string(node.property("uid")?.as_ref()).map(str::to_owned),
            last_updated: first_text(node.property("lastUpdated")?.as_ref()),
            indexed_nodes: crate::index::converting_long(node.property("indexedNodes")?.as_ref()),
            reindex_completion_timestamp: first_text(
                node.property("reindexCompletionTimestamp")?.as_ref(),
            ),
        }))
    }
}

/// The `:index-definition` node: a visible clone of the definition, taken
/// from the builder's *base* state on a reindex and from the updated state on
/// an import.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct StoredDefinition {
    /// `creationTimestamp`, written only where `refresh` is consumed or the
    /// clone is first created. It is therefore **absent** right after a
    /// reindex or an import, which is not a defect.
    pub creation_timestamp: Option<String>,
    /// `seed`, which the editor keeps in step with the definition's.
    pub seed: Option<i64>,
}

impl StoredDefinition {
    /// Reads `:index-definition` from a definition node, or `None` when it is
    /// absent.
    pub fn read(definition: &NodeState<'_>) -> IndexResult<Option<Self>> {
        let Some(node) = definition.child_node(STORED_DEFINITION_NODE_NAME)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            creation_timestamp: first_text(node.property("creationTimestamp")?.as_ref()),
            seed: crate::index::converting_long(node.property("seed")?.as_ref()),
        }))
    }
}

/// One difference the drift comparison found, as a path relative to the
/// definition node.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct DefinitionDifference {
    /// The path of the property or child that differs, relative to the
    /// definition node and beginning with `/`.
    pub path: String,
    /// What differs there.
    pub kind: DifferenceKind,
}

/// What kind of difference the comparison found.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum DifferenceKind {
    /// The current definition has it and the stored clone does not.
    Added,
    /// The stored clone has it and the current definition does not.
    Removed,
    /// Both have it, with different values.
    Changed,
}

/// Whether the definition has drifted from its stored clone, and where.
///
/// This is `LuceneIndexInfoProvider.computeIndexDefinitionChange` composed
/// with `FilteringEqualsDiff`, stated in
/// `docs/analysis/index-definitions.md` §6.4:
///
/// * `reindex`, `reindexCount` and **every hidden property name** are
///   ignored, at every depth — the diff recurses with the same filtering
///   instance, so the ignore set is not a property of the definition node.
/// * A visible child added or removed is a difference; one present on both
///   sides is compared by the same rule, recursively.
/// * Oak clones only the current definition (hidden properties kept, hidden
///   child nodes dropped) and compares it with the stored node as it stands.
///   froe clones **both** sides, which is equivalent because every Oak-written
///   `:index-definition` is itself such a clone, and states so here rather
///   than reproducing an asymmetry that has no observable effect.
///
/// `extra_ignored_property_names` is how a caller excuses the properties an
/// oak-run out-of-band build rewrites; it is applied at every depth too.
///
/// Oak renders its diff as JSOP text. froe renders a sorted list of changed
/// paths instead: the JSOP is a debugging aid rather than a contract, and a
/// path list is what a listing row can usefully show.
pub fn definition_drift(
    definition: &NodeState<'_>,
    stored: &NodeState<'_>,
    extra_ignored_property_names: &[String],
) -> IndexResult<Vec<DefinitionDifference>> {
    let mut ignored: BTreeSet<&str> = DRIFT_IGNORED_PROPERTY_NAMES.into_iter().collect();
    ignored.extend(extra_ignored_property_names.iter().map(String::as_str));
    let mut differences = Vec::new();
    compare_nodes(stored, definition, &ignored, &mut differences)?;
    differences.sort();
    Ok(differences)
}

enum DriftFrame<'provider> {
    Visit {
        before: NodeState<'provider>,
        after: NodeState<'provider>,
        path: String,
    },
    Leave {
        before_record: RecordIdentifier,
        after_record: RecordIdentifier,
    },
}

fn compare_nodes<'provider>(
    before: &NodeState<'provider>,
    after: &NodeState<'provider>,
    ignored: &BTreeSet<&str>,
    differences: &mut Vec<DefinitionDifference>,
) -> IndexResult<()> {
    let mut before_ancestors = HashSet::new();
    let mut after_ancestors = HashSet::new();
    let mut stack = vec![DriftFrame::Visit {
        before: *before,
        after: *after,
        path: String::new(),
    }];

    while let Some(frame) = stack.pop() {
        match frame {
            DriftFrame::Leave {
                before_record,
                after_record,
            } => {
                before_ancestors.remove(&before_record);
                after_ancestors.remove(&after_record);
            }
            DriftFrame::Visit {
                before,
                after,
                path,
            } => {
                let before_record = before.record_identifier();
                if !before_ancestors.insert(before_record) {
                    return Err(cycle_error("stored", &path, before_record));
                }
                let after_record = after.record_identifier();
                if !after_ancestors.insert(after_record) {
                    return Err(cycle_error("current", &path, after_record));
                }
                stack.push(DriftFrame::Leave {
                    before_record,
                    after_record,
                });
                compare_properties(&before, &after, &path, ignored, differences)?;
                queue_child_comparisons(&before, &after, &path, differences, &mut stack)?;
            }
        }
    }
    Ok(())
}

fn cycle_error(side: &str, path: &str, record: RecordIdentifier) -> IndexError {
    let display_path = if path.is_empty() { "/" } else { path };
    IndexError::Record(crate::Error::InvalidFormat {
        details: format!(
            "definition drift comparison at {display_path} encountered a cycle in the {side} \
             subtree at node record {record}"
        ),
    })
}

fn compare_properties(
    before: &NodeState<'_>,
    after: &NodeState<'_>,
    path: &str,
    ignored: &BTreeSet<&str>,
    differences: &mut Vec<DefinitionDifference>,
) -> IndexResult<()> {
    let before_properties = visible_properties(before, ignored)?;
    let after_properties = visible_properties(after, ignored)?;
    for property in &after_properties {
        match before_properties
            .iter()
            .find(|candidate| candidate.name == property.name)
        {
            None => differences.push(DefinitionDifference {
                path: format!("{path}/{}", property.name),
                kind: DifferenceKind::Added,
            }),
            Some(previous) if previous != property => differences.push(DefinitionDifference {
                path: format!("{path}/{}", property.name),
                kind: DifferenceKind::Changed,
            }),
            Some(_) => {}
        }
    }
    for property in &before_properties {
        if !after_properties
            .iter()
            .any(|candidate| candidate.name == property.name)
        {
            differences.push(DefinitionDifference {
                path: format!("{path}/{}", property.name),
                kind: DifferenceKind::Removed,
            });
        }
    }
    Ok(())
}

fn queue_child_comparisons<'provider>(
    before: &NodeState<'provider>,
    after: &NodeState<'provider>,
    path: &str,
    differences: &mut Vec<DefinitionDifference>,
    stack: &mut Vec<DriftFrame<'provider>>,
) -> IndexResult<()> {
    let before_children = visible_children(before)?;
    let after_children = visible_children(after)?;
    let mut matched = Vec::new();
    for (name, child) in &after_children {
        let child_path = format!("{path}/{name}");
        match before_children
            .iter()
            .find(|(candidate, _)| candidate == name)
        {
            None => differences.push(DefinitionDifference {
                path: child_path,
                kind: DifferenceKind::Added,
            }),
            Some((_, previous)) => matched.push((*previous, *child, child_path)),
        }
    }
    for (name, _) in &before_children {
        if !after_children
            .iter()
            .any(|(candidate, _)| candidate == name)
        {
            differences.push(DefinitionDifference {
                path: format!("{path}/{name}"),
                kind: DifferenceKind::Removed,
            });
        }
    }
    for (previous, child, child_path) in matched.into_iter().rev() {
        stack.push(DriftFrame::Visit {
            before: previous,
            after: child,
            path: child_path,
        });
    }
    Ok(())
}

/// The properties the comparison considers: everything but the ignored names
/// and every hidden name.
fn visible_properties(
    node: &NodeState<'_>,
    ignored: &BTreeSet<&str>,
) -> IndexResult<Vec<PropertyState>> {
    Ok(node
        .properties()?
        .into_iter()
        .filter(|property| {
            !property.name.starts_with(':') && !ignored.contains(property.name.as_str())
        })
        .collect())
}

/// The children the comparison considers, which are the visible ones — the
/// clone drops the hidden ones, so comparing them would report a difference
/// against every stored definition.
fn visible_children<'provider>(
    node: &NodeState<'provider>,
) -> IndexResult<Vec<(String, NodeState<'provider>)>> {
    Ok(node
        .child_node_entries()?
        .into_iter()
        .filter(|(name, _)| !name.starts_with(':'))
        .collect())
}

fn first_text(property: Option<&PropertyState>) -> Option<String> {
    property.and_then(|property| values_of(property).first().and_then(PropertyValue::as_text))
}

#[cfg(test)]
mod tests {
    use super::{DifferenceKind, definition_drift};
    use crate::PropertyType;
    use crate::content::node::NodeState;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::content::template::tests::{TemplateArity, template_record};
    use crate::hashing::map_entry_hash;
    use crate::index::IndexError;
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;
    use crate::writer::content_edit::fixture;
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};

    fn small_string_record(text: &str) -> Vec<u8> {
        let mut bytes = vec![text.len() as u8];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    }

    fn identifier_bytes(record_number: u32) -> [u8; 6] {
        let mut bytes = [0u8; 6];
        bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
        bytes
    }

    fn node_record(
        own_record_number: u32,
        template_record_number: u32,
        extra_slots: &[u32],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&identifier_bytes(own_record_number));
        bytes.extend_from_slice(&identifier_bytes(template_record_number));
        for slot in extra_slots {
            bytes.extend_from_slice(&identifier_bytes(*slot));
        }
        bytes
    }

    fn leaf_map_record(entries: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut bytes = (entries.len() as u32).to_be_bytes().to_vec();
        for (name, _, _) in entries {
            bytes.extend_from_slice(&map_entry_hash(name).to_be_bytes());
        }
        for (_, key_rec, val_rec) in entries {
            bytes.extend_from_slice(&identifier_bytes(*key_rec));
            bytes.extend_from_slice(&identifier_bytes(*val_rec));
        }
        bytes
    }

    #[test]
    fn definition_drift_rejects_cyclic_subtrees_in_either_side() {
        let segment = data_segment_identifier(1);
        let records = vec![
            (1, 4, small_string_record("child")),
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::One(1), None, &[]),
            ),
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::Zero, None, &[]),
            ),
            // Cyclic: 30 -> "child" = 31 -> "child" = 30.
            (30, 7, node_record(30, 20, &[31])),
            (31, 7, node_record(31, 20, &[30])),
            // Acyclic: 32 -> "child" = 33 -> "child" = 34 (leaf).
            (32, 7, node_record(32, 20, &[33])),
            (33, 7, node_record(33, 20, &[34])),
            (34, 7, node_record(34, 21, &[])),
        ];
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));

        let cyclic = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
        let acyclic = NodeState::new(&provider, RecordIdentifier::new(segment, 32));

        let err_after = definition_drift(&cyclic, &acyclic, &[])
            .expect_err("cycle in current definition must be rejected");
        assert!(
            matches!(
                err_after,
                IndexError::Record(crate::Error::InvalidFormat { .. })
            ),
            "expected InvalidFormat, got {err_after:?}"
        );

        let err_before = definition_drift(&acyclic, &cyclic, &[])
            .expect_err("cycle in stored definition must be rejected");
        assert!(
            matches!(
                err_before,
                IndexError::Record(crate::Error::InvalidFormat { .. })
            ),
            "expected InvalidFormat, got {err_before:?}"
        );
    }

    #[test]
    fn definition_drift_allows_sibling_dag_sharing() {
        let segment = data_segment_identifier(2);
        let mut records = vec![
            (1, 4, small_string_record("k")),
            (2, 4, small_string_record("old")),
            (3, 4, small_string_record("new")),
            (4, 4, small_string_record("left")),
            (5, 4, small_string_record("right")),
            // Template with single String property `k` (property type 1) and zero children.
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(1), &[1]),
            ),
            // Leaf with k = "old" (record 30) and leaf with k = "new" (record 31).
            (30, 7, node_record(30, 20, &[2])),
            (31, 7, node_record(31, 20, &[3])),
            // Root template with Many children.
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::Many, None, &[]),
            ),
        ];
        let mut before_entries = [("left", 4, 30), ("right", 5, 30)];
        before_entries.sort_by_key(|(name, _, _)| map_entry_hash(name));
        let mut after_entries = [("left", 4, 31), ("right", 5, 30)];
        after_entries.sort_by_key(|(name, _, _)| map_entry_hash(name));
        records.push((10, 1, leaf_map_record(&before_entries)));
        records.push((11, 1, leaf_map_record(&after_entries)));
        records.push((32, 7, node_record(32, 21, &[10])));
        records.push((33, 7, node_record(33, 21, &[11])));
        records.sort_by_key(|(record_number, _, _)| *record_number);

        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));

        let stored = NodeState::new(&provider, RecordIdentifier::new(segment, 32));
        let current = NodeState::new(&provider, RecordIdentifier::new(segment, 33));

        assert_eq!(
            definition_drift(&stored, &stored, &[])
                .expect("shared DAG against itself must succeed"),
            Vec::new()
        );
        let diffs = definition_drift(&current, &stored, &[]).expect("sibling DAG must succeed");
        let summary: Vec<(String, DifferenceKind)> =
            diffs.into_iter().map(|d| (d.path, d.kind)).collect();
        assert_eq!(summary, [("/left/k".to_owned(), DifferenceKind::Changed)]);
    }

    fn build_deep_drift_chains(
        depth: usize,
    ) -> (
        crate::writer::memory_segments::MemorySegments,
        RecordIdentifier,
        RecordIdentifier,
        Vec<(String, DifferenceKind)>,
    ) {
        let mut writer = fixture::writer();
        let before_val = writer.write_string("before").unwrap();
        let after_val = writer.write_string("after").unwrap();
        let extra_val = writer.write_string("extra").unwrap();

        let mut expected_paths = Vec::new();
        let mut prefix = String::new();
        for level in 0..depth {
            use std::fmt::Write as _;
            let _ = write!(prefix, "/n{level}");
            if level == 1_000 {
                expected_paths.push((format!("{prefix}/removedProp"), DifferenceKind::Removed));
            } else if level == 1_500 {
                expected_paths.push((format!("{prefix}/addedProp"), DifferenceKind::Added));
            } else if level == depth - 1 {
                expected_paths.push((format!("{prefix}/changedProp"), DifferenceKind::Changed));
            }
        }
        expected_paths.sort();

        let mut stored_child: Option<RecordIdentifier> = None;
        let mut current_child: Option<RecordIdentifier> = None;
        for level in (0..depth).rev() {
            let child_name = format!("n{}", level + 1);
            let stored_children = stored_child.take().map_or(ChildNodesToWrite::Zero, |node| {
                ChildNodesToWrite::One {
                    name: child_name.clone(),
                    node,
                }
            });
            let current_children = current_child
                .take()
                .map_or(ChildNodesToWrite::Zero, |node| ChildNodesToWrite::One {
                    name: child_name,
                    node,
                });
            let (stored_props, current_props) =
                deep_level_properties(level, depth, before_val, after_val, extra_val);
            stored_child = Some(
                writer
                    .write_node(None, &[], &stored_children, &stored_props)
                    .unwrap(),
            );
            current_child = Some(
                writer
                    .write_node(None, &[], &current_children, &current_props)
                    .unwrap(),
            );
        }

        let stored_root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "n0".to_owned(),
                    node: stored_child.unwrap(),
                },
                &[],
            )
            .unwrap();
        let current_root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "n0".to_owned(),
                    node: current_child.unwrap(),
                },
                &[],
            )
            .unwrap();
        (
            writer.finish().unwrap(),
            stored_root,
            current_root,
            expected_paths,
        )
    }

    fn deep_level_properties(
        level: usize,
        depth: usize,
        before_val: RecordIdentifier,
        after_val: RecordIdentifier,
        extra_val: RecordIdentifier,
    ) -> (Vec<PropertyToWrite>, Vec<PropertyToWrite>) {
        let mut stored_props = Vec::new();
        let mut current_props = Vec::new();
        if level == 1_000 {
            stored_props.push(PropertyToWrite {
                name: "removedProp".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(extra_val),
            });
        }
        if level == 1_500 {
            current_props.push(PropertyToWrite {
                name: "addedProp".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(extra_val),
            });
        }
        if level == depth - 1 {
            stored_props.push(PropertyToWrite {
                name: "changedProp".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(before_val),
            });
            current_props.push(PropertyToWrite {
                name: "changedProp".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(after_val),
            });
        }
        (stored_props, current_props)
    }

    #[test]
    fn definition_drift_handles_deep_chain_on_256k_stack() {
        const DEPTH: usize = 2_048;
        let (segments, stored_root, current_root, expected_paths) = build_deep_drift_chains(DEPTH);

        let handle = std::thread::Builder::new()
            .name("deep-definition-drift-256k".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || {
                let stored = NodeState::new(&segments, stored_root);
                let current = NodeState::new(&segments, current_root);
                definition_drift(&current, &stored, &[])
            })
            .expect("spawn constrained-stack thread");

        let diffs = handle
            .join()
            .expect("deep definition_drift must not overflow 256 KiB stack")
            .expect("deep definition_drift should succeed");
        let actual: Vec<(String, DifferenceKind)> =
            diffs.into_iter().map(|d| (d.path, d.kind)).collect();
        assert_eq!(actual, expected_paths);
    }
}
