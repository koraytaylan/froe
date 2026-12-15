//! The content-mirror strategy's storage: `:index/<key>/<path elements…>`
//! with `match = true` on the node the indexed path addresses.
//!
//! `docs/analysis/index-property-storage.md` §2 and §7 specify the shape and
//! the two rules a reader gets wrong:
//!
//! * **`match` lands on interior nodes.** The insert descends every path
//!   element and sets the property unconditionally, so a node carrying
//!   `match` may also have children — whenever a shorter indexed path shares
//!   the key with a longer one. The real Sling fixture has this case.
//! * **The key level is not the content level.** Every direct child of
//!   `:index` is a key whatever its name, because the empty value's key is
//!   the hidden name `:`. Hidden-name filtering belongs strictly *below* the
//!   key level, where names are content path elements and Oak's visible
//!   editor never indexed a hidden one — except the `:count_*` approximate
//!   counters, which are counted and reported rather than treated as
//!   content.
//!
//! The reference index uses this same strategy under `:references` and
//! `:weakreferences`, with the referenced identifier as the key — unencoded —
//! and the *property* path, made relative by stripping the leading `/`, as
//! the mirrored path (§8).

use std::collections::HashSet;

use crate::content::node::NodeState;
use crate::index::{IndexError, IndexResult, strict_boolean};
use crate::segment::record::RecordIdentifier;

/// The prefix Oak's approximate counter writes its randomized properties
/// under.
pub const APPROXIMATE_COUNT_PREFIX: &str = ":count_";

/// One entry of a mirror index.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct MirrorEntry {
    /// The key node's name: a URL-encoded value for a property index, an
    /// unencoded identifier for a reference index.
    pub key: String,
    /// The path the entry indexes, relative to the key node and with a
    /// leading `/`. For a property index this is the indexed node's absolute
    /// path; for a reference index it is the referencing property's path
    /// made relative, so it has no leading `/` in Oak's storage and gains
    /// one here for a uniform rendering — [`MirrorEntry::content_path`]
    /// gives the caller the form it needs.
    pub path: String,
}

impl MirrorEntry {
    /// The path as a content path: `/` for an entry on the key node itself,
    /// and the stored path otherwise.
    #[must_use]
    pub fn content_path(&self) -> &str {
        if self.path.is_empty() {
            "/"
        } else {
            &self.path
        }
    }
}

/// A mirror-strategy storage subtree, opened at its hidden child.
pub struct MirrorIndex<'provider> {
    entries_node: NodeState<'provider>,
    definition_path: String,
    child_name: String,
}

impl<'provider> MirrorIndex<'provider> {
    /// Opens the mirror subtree `child_name` under a definition node, or
    /// `None` when the child is absent.
    ///
    /// Absence is a legal state rather than a defect for a reference index:
    /// Oak creates `:references` and `:weakreferences` lazily, on the first
    /// insert, so a store with no weak references has no `:weakreferences`
    /// (§8.4). A `property` definition's `:index` is the exception — the
    /// editor creates it unconditionally — and the caller that knows which
    /// it is holds that distinction.
    pub fn open(
        definition: &NodeState<'provider>,
        definition_path: &str,
        child_name: &str,
    ) -> IndexResult<Option<Self>> {
        Ok(definition.child_node(child_name)?.map(|entries_node| Self {
            entries_node,
            definition_path: definition_path.to_owned(),
            child_name: child_name.to_owned(),
        }))
    }

    /// The hidden child this index was opened at.
    #[must_use]
    pub fn child_name(&self) -> &str {
        &self.child_name
    }

    /// Visits every `match = true` entry, streaming, in key order and then
    /// in path-element byte order within a key.
    ///
    /// The walk is depth-bounded by an exact set of the node records on the
    /// current root-to-node path, so a corrupt child pointer back into an
    /// ancestor is refused at the record that closes the cycle rather than
    /// followed forever. A legitimately shared subtree elsewhere is not a
    /// cycle and is still visited.
    pub fn for_each_entry(
        &self,
        mut visit: impl FnMut(&MirrorEntry) -> IndexResult<()>,
    ) -> IndexResult<()> {
        for (key, key_node) in sorted_children(&self.entries_node)? {
            self.walk_key(&key, &key_node, &mut visit)?;
        }
        Ok(())
    }

    /// Every entry, collected and sorted by `(key, path elements)`.
    ///
    /// The element-wise order is what plan 0007's builder requires and
    /// differs from a plain sort of whole paths whenever one indexed path is
    /// a strict prefix of another: `/a` sorts before `/a/b`, and `/a-b`
    /// sorts after both, because the comparison is per element rather than
    /// over the joined string.
    pub fn entries(&self) -> IndexResult<Vec<MirrorEntry>> {
        let mut entries = Vec::new();
        self.for_each_entry(|entry| {
            entries.push(entry.clone());
            Ok(())
        })?;
        Ok(entries)
    }

    /// How many entries one key holds, without materializing them.
    pub fn count_for_key(&self, key: &str) -> IndexResult<u64> {
        let Some(key_node) = self.entries_node.child_node(key)? else {
            return Ok(0);
        };
        let mut count = 0u64;
        self.walk_key(key, &key_node, &mut |_| {
            count += 1;
            Ok(())
        })?;
        Ok(count)
    }

    /// The key names, in stored order — every direct child of the hidden
    /// node, whatever its name.
    pub fn keys(&self) -> IndexResult<Vec<String>> {
        Ok(self
            .entries_node
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }

    /// How many `:count_*` approximate counters the subtree carries, on the
    /// hidden node itself and on its key nodes — the two places the mirror
    /// strategy writes them.
    ///
    /// They are randomized in name, presence and value, so no rebuild can
    /// reproduce them; counting them is what lets a report say how much a
    /// comparison excused.
    pub fn approximate_counter_count(&self) -> IndexResult<usize> {
        let mut count = approximate_counters(&self.entries_node)?.len();
        for (_, key_node) in self.entries_node.child_node_entries()? {
            count += approximate_counters(&key_node)?.len();
        }
        Ok(count)
    }

    fn walk_key(
        &self,
        key: &str,
        key_node: &NodeState<'provider>,
        visit: &mut impl FnMut(&MirrorEntry) -> IndexResult<()>,
    ) -> IndexResult<()> {
        let mut records_on_path = HashSet::new();
        let mut stack = vec![MirrorWalkFrame::Visit {
            node: *key_node,
            path: String::new(),
        }];

        while let Some(frame) = stack.pop() {
            match frame {
                MirrorWalkFrame::Leave(record) => {
                    records_on_path.remove(&record);
                }
                MirrorWalkFrame::Visit { node, path } => {
                    let record = node.record_identifier();
                    if !records_on_path.insert(record) {
                        return Err(IndexError::Record(crate::Error::InvalidFormat {
                            details: format!(
                                "the index storage of {} at {}/{key} contains node record \
                                 {record} in its own subtree; the node records form a cycle",
                                self.definition_path, self.child_name
                            ),
                        }));
                    }
                    stack.push(MirrorWalkFrame::Leave(record));
                    if strict_boolean(node.property("match")?.as_ref()) {
                        visit(&MirrorEntry {
                            key: key.to_owned(),
                            path: path.clone(),
                        })?;
                    }
                    for (name, child) in sorted_children(&node)?.into_iter().rev() {
                        // Below the key level the names are content path elements, and
                        // Oak's visible editor never indexed a hidden one.
                        if name.starts_with(':') {
                            continue;
                        }
                        stack.push(MirrorWalkFrame::Visit {
                            node: child,
                            path: format!("{path}/{name}"),
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

enum MirrorWalkFrame<'provider> {
    Visit {
        node: NodeState<'provider>,
        path: String,
    },
    Leave(RecordIdentifier),
}

/// A node's children sorted by name as byte strings, which is what makes the
/// entry order element-wise rather than a sort of joined paths.
fn sorted_children<'provider>(
    node: &NodeState<'provider>,
) -> IndexResult<Vec<(String, NodeState<'provider>)>> {
    let mut children = node.child_node_entries()?;
    children.sort_by(|first, second| first.0.as_bytes().cmp(second.0.as_bytes()));
    Ok(children)
}

/// The `:count_*` property names on a node, sorted.
pub fn approximate_counters(node: &NodeState<'_>) -> IndexResult<Vec<String>> {
    let mut names: Vec<String> = node
        .properties()?
        .into_iter()
        .map(|property| property.name)
        .filter(|name| name.starts_with(APPROXIMATE_COUNT_PREFIX))
        .collect();
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::MirrorIndex;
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
    fn for_each_entry_handles_deep_chain_on_256k_stack() {
        const DEPTH: usize = 2_048;

        let mut writer = fixture::writer();
        let true_val = writer.write_string("true").unwrap();
        let mut child: Option<RecordIdentifier> = None;
        let mut mid_path = String::new();
        let mut deep_path = String::new();
        for level in 0..DEPTH {
            use std::fmt::Write as _;
            let _ = write!(deep_path, "/n{level}");
            if level == 1_000 {
                mid_path = deep_path.clone();
            }
        }

        for level in (0..DEPTH).rev() {
            let children =
                child
                    .take()
                    .map_or(ChildNodesToWrite::Zero, |node| ChildNodesToWrite::One {
                        name: format!("n{}", level + 1),
                        node,
                    });
            let props = if level == 0 || level == 1_000 || level == DEPTH - 1 {
                vec![PropertyToWrite {
                    name: "match".to_owned(),
                    property_type: PropertyType::Boolean,
                    values: PropertyValuesToWrite::Single(true_val),
                }]
            } else {
                Vec::new()
            };
            child = Some(writer.write_node(None, &[], &children, &props).unwrap());
        }
        let key_node = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "n0".to_owned(),
                    node: child.unwrap(),
                },
                &[],
            )
            .unwrap();
        let entries_node = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "k1".to_owned(),
                    node: key_node,
                },
                &[],
            )
            .unwrap();
        let def_record = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: ":index".to_owned(),
                    node: entries_node,
                },
                &[],
            )
            .unwrap();
        let segments = writer.finish().unwrap();

        let handle = std::thread::Builder::new()
            .name("deep-mirror-walk-256k".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || {
                let def = NodeState::new(&segments, def_record);
                let index = MirrorIndex::open(&def, "/oak:index/prop", ":index")?.expect(":index");
                let mut paths = Vec::new();
                index.for_each_entry(|entry| {
                    paths.push((entry.key.clone(), entry.path.clone()));
                    Ok(())
                })?;
                Ok::<_, IndexError>(paths)
            })
            .expect("spawn constrained-stack thread");

        let paths = handle
            .join()
            .expect("deep mirror walk must not overflow 256 KiB stack")
            .expect("deep mirror walk should succeed");
        assert_eq!(
            paths,
            [
                ("k1".to_owned(), "/n0".to_owned()),
                ("k1".to_owned(), mid_path),
                ("k1".to_owned(), deep_path),
            ]
        );
    }

    #[test]
    fn for_each_entry_rejects_cycle_and_allows_sibling_dag_sharing() {
        let segment = data_segment_identifier(1);
        let mut records = vec![
            (1, 4, small_string_record(":index")),
            (2, 4, small_string_record("k")),
            (3, 4, small_string_record("match")),
            (4, 4, small_string_record("true")),
            (5, 4, small_string_record("left")),
            (6, 4, small_string_record("right")),
            (7, 4, small_string_record("a")),
            // Template with One child ":index" (record 1).
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::One(1), None, &[]),
            ),
            // Template with One child "k" (record 2).
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::One(2), None, &[]),
            ),
            // Template with One child "a" (record 7).
            (
                22,
                6,
                template_record(None, &[], &TemplateArity::One(7), None, &[]),
            ),
            // Shared leaf carrying match = true (Boolean = 6).
            (
                23,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(3), &[6]),
            ),
            // Root template with Many children.
            (
                24,
                6,
                template_record(None, &[], &TemplateArity::Many, None, &[]),
            ),
            // Cyclic: 30 -> "a" = 31 -> "a" = 30.
            (30, 7, node_record(30, 22, &[31])),
            (31, 7, node_record(31, 22, &[30])),
            (32, 7, node_record(32, 21, &[30])),
            (33, 7, node_record(33, 20, &[32])),
            // Shared leaf node (match = true).
            (40, 7, node_record(40, 23, &[4])),
        ];
        let mut dag_entries = [("left", 5, 40), ("right", 6, 40)];
        dag_entries.sort_by_key(|(name, _, _)| map_entry_hash(name));
        records.push((10, 1, leaf_map_record(&dag_entries)));
        records.push((41, 7, node_record(41, 24, &[10])));
        records.push((42, 7, node_record(42, 21, &[41])));
        records.push((43, 7, node_record(43, 20, &[42])));
        records.sort_by_key(|(record_number, _, _)| *record_number);

        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));

        let cyclic_def = NodeState::new(&provider, RecordIdentifier::new(segment, 33));
        let cyclic_index = MirrorIndex::open(&cyclic_def, "/oak:index/cyclic", ":index")
            .expect("open")
            .expect(":index");
        let err = cyclic_index
            .for_each_entry(|_| Ok(()))
            .expect_err("cyclic mirror subtree must be rejected");
        assert!(
            matches!(err, IndexError::Record(crate::Error::InvalidFormat { .. })),
            "expected InvalidFormat, got {err:?}"
        );

        let dag_def = NodeState::new(&provider, RecordIdentifier::new(segment, 43));
        let dag_index = MirrorIndex::open(&dag_def, "/oak:index/dag", ":index")
            .expect("open")
            .expect(":index");
        let entries = dag_index.entries().expect("sibling DAG must succeed");
        let paths: Vec<String> = entries.into_iter().map(|e| e.path).collect();
        assert_eq!(paths, ["/left", "/right"]);
    }
}
