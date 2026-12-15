//! The counter index: the `:cnt` map Oak's approximate descendant-node
//! counter maintains, and the estimated node count read back from it.
//!
//! `docs/analysis/index-property-storage.md` §9 specifies the editor and §10
//! the estimate, with the constants each actually uses. [`sip_hash`] holds
//! the hash that makes the map deterministic given a `seed`.
//!
//! Two things a reader gets wrong by assuming they are simpler than they are:
//!
//! * **`:cnt` counts descendants, not the node.** The hit test runs on an
//!   added child's own hash and the increment lands on every *strict*
//!   ancestor, so `:index/<p>/:cnt` is a count of what is below `p`.
//! * **A mirror node with no `:cnt` is legal.** `leaveNew` removes the
//!   property when a count reaches zero but never the node — the branch that
//!   would remove the node is unreachable, because `getChildNodeCount` never
//!   returns a negative number — so an incrementally maintained index
//!   accumulates such nodes after deletions. They are reported with an
//!   *absent* count rather than a zero, so a rebuild's oracle can find them.
//!
//! The definition's `resolution` plays no part in the estimate at any step;
//! the only resolution the estimate uses is the approximate counter's own
//! constant of 100.

pub mod sip_hash;

use std::collections::HashSet;

use crate::content::node::NodeState;
use crate::index::definition::{DEFAULT_COUNTER_RESOLUTION, IndexDefinition};
use crate::index::property::mirror::APPROXIMATE_COUNT_PREFIX;
use crate::index::{IndexError, IndexResult, converting_long, values_of};
use crate::segment::record::RecordIdentifier;

pub use sip_hash::{SipHash, hash_for_path, narrowed_seed};

/// The property the hashed counter writes.
pub const COUNT_HASH_PROPERTY_NAME: &str = ":cnt";

/// The property the *old* counter wrote. A store an older Oak maintained can
/// hold both, and the estimate adds them, which is why the reader does too.
pub const COUNT_PROPERTY_NAME: &str = ":count";

/// The approximate counter's own resolution, which is the only resolution the
/// estimate uses — never the definition's.
pub const APPROXIMATE_COUNT_RESOLUTION: i64 = 100;

/// Which bound the caller wants, which is Oak's `max` flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CountBound {
    /// The expected count.
    Expected,
    /// The maximum expected count: the stored value plus the approximate
    /// counter's resolution.
    Maximum,
}

impl CountBound {
    /// What the bound adds to a stored count.
    const fn addend(self) -> i64 {
        match self {
            CountBound::Expected => 0,
            CountBound::Maximum => APPROXIMATE_COUNT_RESOLUTION,
        }
    }
}

/// What the estimate answered.
///
/// Oak returns `-1` for "unknown" and a placeholder number — `0` or `2000` —
/// for "the sampling counter never recorded this path". Neither placeholder
/// counts anything, so froe returns the verdict instead of the number and
/// lets the caller decide; `froe index check` needs to tell `Fallback` from a
/// real count of zero, because only one of them makes a derived budget
/// meaningless.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeCountEstimate {
    /// No counter index, or one with no data node: Oak's `-1`.
    Unknown,
    /// The counter has data, but nothing recorded for this path. Oak answers
    /// `2000` under the maximum bound and `0` otherwise; neither is a count.
    Fallback,
    /// A real estimate.
    Count(u64),
}

/// One node of the counter's mirror map.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct CounterEntry {
    /// The content path this node counts the descendants of.
    pub path: String,
    /// The combined `:cnt` and `:count`, or `None` when the node carries
    /// neither — which is a legal state after deletions, not a zero.
    pub count: Option<i64>,
}

/// A counter definition's storage, opened at its data child.
pub struct CounterIndex<'provider> {
    definition_node: NodeState<'provider>,
    definition_path: String,
    resolution: i64,
    seed: i64,
}

impl<'provider> CounterIndex<'provider> {
    /// Opens the counter storage of `definition`.
    ///
    /// `resolution` and `seed` are read from the model, which read them
    /// **converting** to `LONG` as `NodeCounterEditorProvider` does, so a
    /// `STRING` `"500"` counts. The seed is narrowed here rather than by the
    /// caller, because every use of it after the creating run is narrowed and
    /// a caller holding the raw value would be holding a trap.
    #[must_use]
    pub fn open(definition_node: NodeState<'provider>, definition: &IndexDefinition) -> Self {
        Self {
            definition_node,
            definition_path: definition.path.clone(),
            resolution: definition.resolution.unwrap_or(DEFAULT_COUNTER_RESOLUTION),
            seed: narrowed_seed(definition.seed.unwrap_or(0)),
        }
    }

    /// The definition's `resolution`, defaulting to 1000.
    #[must_use]
    pub const fn resolution(&self) -> i64 {
        self.resolution
    }

    /// The seed as every run after the creating one uses it.
    #[must_use]
    pub const fn seed(&self) -> i64 {
        self.seed
    }

    /// The bit mask the hit test applies: the highest set bit of
    /// `resolution` doubled, then reduced by one. For the default 1000 that
    /// is `(512 * 2) - 1 = 1023`, and the increment is `1024`.
    #[must_use]
    pub const fn bit_mask(&self) -> i32 {
        let resolution = self.resolution as i32;
        (highest_one_bit(resolution).wrapping_mul(2)).wrapping_sub(1)
    }

    /// Whether the node at `path` is one the counter samples, which is the
    /// test `childNodeAdded` performs on the added child's own hash.
    #[must_use]
    pub fn is_sampled(&self, path: &str) -> bool {
        hash_for_path(self.seed, path).hash_code() & self.bit_mask() == 0
    }

    /// Every node of the mirror map, with its combined count.
    ///
    /// The walk carries an exact set of the node records on the current
    /// root-to-node path, so a corrupt child pointer back into an ancestor is
    /// refused at the record that closes the cycle.
    pub fn entries(&self) -> IndexResult<Vec<CounterEntry>> {
        let mut entries = Vec::new();
        for (name, data_node) in self.definition_node.child_node_entries()? {
            if !is_data_node_name(&name) {
                continue;
            }
            self.walk(&data_node, &mut entries)?;
        }
        entries.sort();
        Ok(entries)
    }

    fn walk(
        &self,
        root: &NodeState<'provider>,
        entries: &mut Vec<CounterEntry>,
    ) -> IndexResult<()> {
        let mut records_on_path = HashSet::new();
        let mut stack = vec![CounterWalkFrame::Visit {
            node: *root,
            path: "/".to_owned(),
        }];

        while let Some(frame) = stack.pop() {
            match frame {
                CounterWalkFrame::Leave(record) => {
                    records_on_path.remove(&record);
                }
                CounterWalkFrame::Visit { node, path } => {
                    let record = node.record_identifier();
                    if !records_on_path.insert(record) {
                        return Err(IndexError::Record(crate::Error::InvalidFormat {
                            details: format!(
                                "the counter storage of {} contains node record {record} in its \
                                 own subtree; the node records form a cycle",
                                self.definition_path
                            ),
                        }));
                    }
                    stack.push(CounterWalkFrame::Leave(record));
                    entries.push(CounterEntry {
                        path: path.clone(),
                        count: combined_count(&node)?,
                    });
                    for (name, child) in node.child_node_entries()?.into_iter().rev() {
                        let child_path = if path == "/" {
                            format!("/{name}")
                        } else {
                            format!("{path}/{name}")
                        };
                        stack.push(CounterWalkFrame::Visit {
                            node: child,
                            path: child_path,
                        });
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the definition has any data node at all, which is Oak's
    /// `dataNodeExists`.
    pub fn has_data_node(&self) -> IndexResult<bool> {
        Ok(self
            .definition_node
            .child_node_entries()?
            .iter()
            .any(|(name, _)| is_data_node_name(name)))
    }
}

enum CounterWalkFrame<'provider> {
    Visit {
        node: NodeState<'provider>,
        path: String,
    },
    Leave(RecordIdentifier),
}

/// The estimated number of nodes below `path`, following
/// `NodeCounter.doGetEstimatedNodeCount` — the default path, reached when
/// both of the switches §1 records sit at their defaults.
///
/// The rules, in Oak's order:
///
/// 1. `Count(0)` when the target node does not exist;
/// 2. under [`CountBound::Expected`] only, the target node's own approximate
///    count when it has one — the branch that answers for a property index's
///    `:index` node;
/// 3. under **both** bounds, the target node's combined `:cnt` and `:count`
///    when either is present, plus the bound's addend;
/// 4. [`NodeCountEstimate::Unknown`] when the definition literally named
///    `counter` is absent or has no data node — Oak consults that one name,
///    not a definition of type `counter`;
/// 5. otherwise the sum, across every `:index` and `:<mount>-index` child, of
///    the combined count of the node reached by descending `path`'s elements
///    under it, plus the bound's addend — so a non-root `path` answers for
///    that subtree rather than for the store;
/// 6. and [`NodeCountEstimate::Fallback`] when that sum is zero.
pub fn estimated_node_count(
    content_root: &NodeState<'_>,
    path: &str,
    bound: CountBound,
) -> IndexResult<NodeCountEstimate> {
    Ok(match raw_estimate(content_root, path, bound)? {
        RawEstimate::Count(count) => non_negative(count),
        RawEstimate::Unknown => NodeCountEstimate::Unknown,
        RawEstimate::Fallback => NodeCountEstimate::Fallback,
    })
}

/// The estimate before it is mapped to a verdict; a count is Oak's `long`.
enum RawEstimate {
    Count(i64),
    Unknown,
    Fallback,
}

fn raw_estimate(
    content_root: &NodeState<'_>,
    path: &str,
    bound: CountBound,
) -> IndexResult<RawEstimate> {
    let Some(target) = descend(content_root, path)? else {
        return Ok(RawEstimate::Count(0));
    };
    if bound == CountBound::Expected
        && let Some(approximate) = approximate_count_sync(&target)?
    {
        return Ok(RawEstimate::Count(approximate));
    }
    if let Some(combined) = combined_count(&target)? {
        return Ok(RawEstimate::Count(combined.wrapping_add(bound.addend())));
    }
    let counter = content_root
        .child_node(crate::index::INDEX_DEFINITIONS_NAME)?
        .and_then(|index| index.child_node("counter").transpose())
        .transpose()?;
    let Some(counter) = counter else {
        return Ok(RawEstimate::Unknown);
    };
    let data_children: Vec<NodeState<'_>> = counter
        .child_node_entries()?
        .into_iter()
        .filter(|(name, _)| is_data_node_name(name))
        .map(|(_, node)| node)
        .collect();
    if data_children.is_empty() {
        return Ok(RawEstimate::Unknown);
    }
    let mut sum = 0i64;
    for data_node in data_children {
        if let Some(node) = descend(&data_node, path)?
            && let Some(combined) = combined_count(&node)?
        {
            sum = sum.wrapping_add(combined);
        }
    }
    if sum == 0 {
        return Ok(RawEstimate::Fallback);
    }
    Ok(RawEstimate::Count(sum.wrapping_add(bound.addend())))
}

fn non_negative(value: i64) -> NodeCountEstimate {
    NodeCountEstimate::Count(u64::try_from(value).unwrap_or(0))
}

/// A node's combined `:cnt` and `:count`, or `None` when it carries neither.
///
/// This is `NodeCounter.getCombinedCountIfAvailable` for a report: both
/// are read converting to `LONG`, and the two are *added* rather than one
/// preferred, so an index an old-counter Oak maintained and a new one has
/// since touched still estimates correctly. A value that does not convert
/// counts as absent here, where Oak's `getValue(Type.LONG)` throws; the
/// query reads the counts Oak's way
/// (`crate::query::indexes::property::counting::estimated_node_count`).
fn combined_count(node: &NodeState<'_>) -> IndexResult<Option<i64>> {
    let hashed = converting_long(node.property(COUNT_HASH_PROPERTY_NAME)?.as_ref());
    let old = converting_long(node.property(COUNT_PROPERTY_NAME)?.as_ref());
    Ok(match (hashed, old) {
        (None, None) => None,
        (hashed, old) => Some(hashed.unwrap_or(0).wrapping_add(old.unwrap_or(0))),
    })
}

/// `ApproximateCounter.getCountSync`: `None` (Oak's `-1`) when the node
/// carries no `:count_*` property at all, and `max(added / 2, added -
/// removed)` otherwise, in Java's wrapping `long` arithmetic — the
/// approximate count of a property index's `:index` and key nodes
/// (`docs/analysis/index-property-storage.md` §11,
/// `docs/analysis/query-indexes.md` §2.7).
///
/// # Errors
///
/// A record that cannot be read.
pub fn approximate_count_sync(node: &NodeState<'_>) -> IndexResult<Option<i64>> {
    let mut found = false;
    let mut added = 0i64;
    let mut removed = 0i64;
    for property in node.properties()? {
        if !property.name.starts_with(APPROXIMATE_COUNT_PREFIX) {
            continue;
        }
        found = true;
        let value = values_of(&property)
            .first()
            .and_then(crate::content::property::PropertyValue::as_text)
            .and_then(|text| text.parse::<i64>().ok())
            .unwrap_or(0);
        if value > 0 {
            added = added.wrapping_add(value);
        } else {
            removed = removed.wrapping_sub(value);
        }
    }
    Ok(found.then(|| (added / 2).max(added.wrapping_sub(removed))))
}

/// `NodeCounter.isDataNodeName`: `:index`, or a hidden name ending in
/// `-index`, which is what a composite-store mount decorates it to.
fn is_data_node_name(name: &str) -> bool {
    name == crate::index::INDEX_CONTENT_NODE_NAME
        || (name.starts_with(':') && name.ends_with("-index"))
}

/// `NodeCounter.child`: descends `path`'s elements, with `/` resolving to the
/// node itself.
fn descend<'provider>(
    node: &NodeState<'provider>,
    path: &str,
) -> IndexResult<Option<NodeState<'provider>>> {
    let mut current = *node;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        match current.child_node(element)? {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// `Integer.highestOneBit`: the highest set bit of `value`, or zero.
const fn highest_one_bit(value: i32) -> i32 {
    if value <= 0 {
        return 0;
    }
    1i32 << (value as u32).ilog2()
}

#[cfg(test)]
mod tests {
    use super::{
        APPROXIMATE_COUNT_RESOLUTION, CountBound, NodeCountEstimate, RawEstimate,
        approximate_count_sync, estimated_node_count, highest_one_bit, narrowed_seed, raw_estimate,
    };
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::fixture::{self, Node};

    fn with_root(root: &Node, check: impl FnOnce(&NodeState<'_>)) {
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, root);
        let store = writer.finish().expect("segments");
        check(&NodeState::new(&store, record));
    }

    fn long(node: Node, name: &str, value: i64) -> Node {
        node.prop(name, PropertyType::Long, &value.to_string())
    }

    /// A root with `/content/a`, and a counter whose `:index` carries
    /// `data` under `/content`.
    fn store_with_counter(data: Node) -> Node {
        let counter = Node::typed("oak:QueryIndexDefinition")
            .string("type", "counter")
            .child(":index", Node::default().child("content", data));
        Node::default()
            .child(
                "content",
                Node::typed("nt:unstructured").child("a", Node::typed("nt:unstructured")),
            )
            .child(
                "oak:index",
                Node::typed("nt:unstructured").child("counter", counter),
            )
    }

    /// The estimate as the `long` Oak's `NodeCounter.getEstimatedNodeCount`
    /// returns: `-1` for unknown, `2000` or `0` for nothing recorded.
    fn estimated_node_count_as_oak(
        root: &NodeState<'_>,
        path: &str,
        bound: CountBound,
    ) -> crate::index::IndexResult<i64> {
        Ok(match raw_estimate(root, path, bound)? {
            RawEstimate::Count(count) => count,
            RawEstimate::Unknown => -1,
            RawEstimate::Fallback if bound == CountBound::Maximum => {
                APPROXIMATE_COUNT_RESOLUTION * 20
            }
            RawEstimate::Fallback => 0,
        })
    }

    fn both(root: &NodeState<'_>, path: &str) -> (i64, i64) {
        (
            estimated_node_count_as_oak(root, path, CountBound::Maximum).expect("readable"),
            estimated_node_count_as_oak(root, path, CountBound::Expected).expect("readable"),
        )
    }

    #[test]
    fn a_missing_target_answers_zero() {
        with_root(&store_with_counter(Node::default()), |root| {
            assert_eq!(both(root, "/nowhere"), (0, 0));
        });
    }

    #[test]
    fn no_counter_index_answers_minus_one_which_is_unknown() {
        let root = Node::default().child("content", Node::typed("nt:unstructured"));
        with_root(&root, |root| {
            assert_eq!(both(root, "/content"), (-1, -1));
            assert_eq!(
                estimated_node_count(root, "/content", CountBound::Maximum).expect("readable"),
                NodeCountEstimate::Unknown
            );
        });
    }

    #[test]
    fn nothing_recorded_answers_oak_s_placeholders() {
        with_root(&store_with_counter(Node::default()), |root| {
            assert_eq!(both(root, "/content/a"), (2000, 0));
            assert_eq!(
                estimated_node_count(root, "/content/a", CountBound::Maximum).expect("readable"),
                NodeCountEstimate::Fallback
            );
        });
    }

    #[test]
    fn a_recorded_count_gets_the_resolution_under_the_maximum_bound() {
        let data = long(Node::default(), ":cnt", 1024);
        with_root(&store_with_counter(data), |root| {
            assert_eq!(both(root, "/content"), (1124, 1024));
            assert_eq!(
                estimated_node_count(root, "/content", CountBound::Maximum).expect("readable"),
                NodeCountEstimate::Count(1124)
            );
        });
    }

    #[test]
    fn a_negative_own_count_is_oak_s_number_but_a_zero_verdict() {
        let root =
            Node::default().child("content", long(Node::typed("nt:unstructured"), ":cnt", -5));
        with_root(&root, |root| {
            assert_eq!(both(root, "/content"), (95, -5));
            assert_eq!(
                estimated_node_count(root, "/content", CountBound::Expected).expect("readable"),
                NodeCountEstimate::Count(0)
            );
        });
    }

    #[test]
    fn the_expected_bound_prefers_the_node_s_own_approximate_count() {
        let content = long(
            long(Node::typed("nt:unstructured"), ":count_a", 300),
            ":count_b",
            -100,
        );
        let root = Node::default().child("content", content);
        with_root(&root, |root| {
            // max(300 / 2, 300 - 100) = 200; the maximum bound skips it and,
            // with no counter index, answers -1.
            assert_eq!(both(root, "/content"), (-1, 200));
        });
    }

    #[test]
    fn the_approximate_count_is_absent_without_count_properties() {
        with_root(&Node::typed("nt:unstructured"), |node| {
            assert_eq!(approximate_count_sync(node).expect("readable"), None);
        });
        let removed_more = long(
            long(Node::typed("nt:unstructured"), ":count_a", 200),
            ":count_b",
            -400,
        );
        with_root(&removed_more, |node| {
            // max(200 / 2, 200 - 400) = 100.
            assert_eq!(approximate_count_sync(node).expect("readable"), Some(100));
        });
    }

    #[test]
    fn the_bit_mask_of_the_default_resolution_is_one_thousand_and_twenty_three() {
        assert_eq!(highest_one_bit(1000), 512);
        assert_eq!(highest_one_bit(1000) * 2 - 1, 1023);
    }

    #[test]
    fn the_highest_one_bit_of_a_power_of_two_is_itself() {
        assert_eq!(highest_one_bit(1024), 1024);
        assert_eq!(highest_one_bit(1), 1);
    }

    #[test]
    fn a_non_positive_resolution_has_no_highest_bit() {
        assert_eq!(highest_one_bit(0), 0);
        assert_eq!(highest_one_bit(-1), 0);
    }

    #[test]
    fn the_stored_seed_is_narrowed_to_thirty_two_bits_sign_extended() {
        // The value the real Sling fixture stores, and what every run after
        // the one that created it actually hashes with.
        assert_eq!(narrowed_seed(-7_610_761_686_379_641_542), -584_039_110);
        assert_eq!(narrowed_seed(1), 1);
        assert_eq!(narrowed_seed(-1), -1);
        assert_eq!(narrowed_seed(i64::from(i32::MIN) - 1), i64::from(i32::MAX));
    }

    fn build_deep_counter_fixture(
        depth: usize,
    ) -> (
        crate::writer::memory_segments::MemorySegments,
        crate::segment::record::RecordIdentifier,
        String,
        String,
    ) {
        use crate::segment::record::RecordIdentifier;
        use crate::writer::record_writer::{
            ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite,
        };

        let mut writer = fixture::writer();
        let root_cnt = writer.write_string("2048").unwrap();
        let mid_cnt = writer.write_string("1048").unwrap();
        let leaf_cnt = writer.write_string("1").unwrap();

        let mut mid_path = String::new();
        let mut leaf_path = String::new();
        for level in 0..depth {
            use std::fmt::Write as _;
            let _ = write!(leaf_path, "/n{level}");
            if level == 1_000 {
                mid_path = leaf_path.clone();
            }
        }

        let mut child: Option<RecordIdentifier> = None;
        for level in (0..depth).rev() {
            let children =
                child
                    .take()
                    .map_or(ChildNodesToWrite::Zero, |node| ChildNodesToWrite::One {
                        name: format!("n{}", level + 1),
                        node,
                    });
            let props = if level == 1_000 {
                vec![PropertyToWrite {
                    name: ":cnt".to_owned(),
                    property_type: PropertyType::Long,
                    values: PropertyValuesToWrite::Single(mid_cnt),
                }]
            } else if level == depth - 1 {
                vec![PropertyToWrite {
                    name: ":cnt".to_owned(),
                    property_type: PropertyType::Long,
                    values: PropertyValuesToWrite::Single(leaf_cnt),
                }]
            } else {
                Vec::new()
            };
            child = Some(writer.write_node(None, &[], &children, &props).unwrap());
        }
        let data_node = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "n0".to_owned(),
                    node: child.unwrap(),
                },
                &[PropertyToWrite {
                    name: ":cnt".to_owned(),
                    property_type: PropertyType::Long,
                    values: PropertyValuesToWrite::Single(root_cnt),
                }],
            )
            .unwrap();
        let def_rec = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: ":index".to_owned(),
                    node: data_node,
                },
                &[],
            )
            .unwrap();
        (writer.finish().unwrap(), def_rec, mid_path, leaf_path)
    }

    #[test]
    fn entries_handles_deep_chain_on_256k_stack() {
        use super::{CounterEntry, CounterIndex};
        use crate::index::definition::IndexDefinition;

        const DEPTH: usize = 2_048;
        let (segments, def_rec, mid_path, leaf_path) = build_deep_counter_fixture(DEPTH);

        let handle = std::thread::Builder::new()
            .name("deep-counter-entries-256k".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || {
                let def_node = NodeState::new(&segments, def_rec);
                let def = IndexDefinition::read(&def_node, "/oak:index/counter")?;
                CounterIndex::open(def_node, &def).entries()
            })
            .expect("spawn constrained-stack thread");

        let entries = handle
            .join()
            .expect("deep CounterIndex::entries must not overflow 256 KiB stack")
            .expect("deep CounterIndex::entries should succeed");
        assert_eq!(entries.len(), DEPTH + 1);
        assert_eq!(
            entries[0],
            CounterEntry {
                path: "/".to_owned(),
                count: Some(2048),
            }
        );
        assert!(entries.contains(&CounterEntry {
            path: mid_path,
            count: Some(1048),
        }));
        assert!(entries.contains(&CounterEntry {
            path: leaf_path,
            count: Some(1),
        }));
    }

    fn build_counter_cycle_and_dag_provider() -> (
        crate::content::provider::tests::MemorySegmentProvider,
        crate::segment::SegmentIdentifier,
    ) {
        use crate::content::provider::tests::MemorySegmentProvider;
        use crate::content::template::tests::{TemplateArity, template_record};
        use crate::hashing::map_entry_hash;
        use crate::segment::parsed_segment::tests::{
            data_segment_identifier, synthetic_data_segment,
        };

        let segment = data_segment_identifier(1);
        let small = |text: &str| {
            let mut bytes = vec![text.len() as u8];
            bytes.extend_from_slice(text.as_bytes());
            bytes
        };
        let id = |rec: u32| {
            let mut b = [0u8; 6];
            b[2..6].copy_from_slice(&rec.to_be_bytes());
            b
        };
        let node_rec = |own: u32, tmpl: u32, extra: &[u32]| {
            let mut b = Vec::new();
            b.extend_from_slice(&id(own));
            b.extend_from_slice(&id(tmpl));
            for slot in extra {
                b.extend_from_slice(&id(*slot));
            }
            b
        };
        let leaf_map = |entries: &[(&str, u32, u32)]| {
            let mut bytes = (entries.len() as u32).to_be_bytes().to_vec();
            for (name, _, _) in entries {
                bytes.extend_from_slice(&map_entry_hash(name).to_be_bytes());
            }
            for (_, key_rec, val_rec) in entries {
                bytes.extend_from_slice(&id(*key_rec));
                bytes.extend_from_slice(&id(*val_rec));
            }
            bytes
        };
        let mut records = vec![
            (1, 4, small(":index")),
            (2, 4, small("a")),
            (3, 4, small(":cnt")),
            (4, 4, small("10")),
            (5, 4, small("left")),
            (6, 4, small("right")),
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::One(1), None, &[]),
            ),
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::One(2), None, &[]),
            ),
            (
                22,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(3), &[3]),
            ),
            (
                23,
                6,
                template_record(None, &[], &TemplateArity::Many, None, &[]),
            ),
            // Cyclic :index = 30 -> "a" = 31 -> "a" = 30.
            (30, 7, node_rec(30, 21, &[31])),
            (31, 7, node_rec(31, 21, &[30])),
            (32, 7, node_rec(32, 20, &[30])),
            // Shared leaf node (record 40).
            (40, 7, node_rec(40, 22, &[4])),
        ];
        let mut dag_entries = [("left", 5, 40), ("right", 6, 40)];
        dag_entries.sort_by_key(|(name, _, _)| map_entry_hash(name));
        records.push((10, 1, leaf_map(&dag_entries)));
        records.push((41, 7, node_rec(41, 23, &[10])));
        records.push((42, 7, node_rec(42, 20, &[41])));
        records.sort_by_key(|(record_number, _, _)| *record_number);

        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        (provider, segment)
    }

    #[test]
    fn entries_rejects_cycle_and_allows_sibling_dag_sharing() {
        use super::{CounterEntry, CounterIndex};
        use crate::index::IndexError;
        use crate::index::definition::IndexDefinition;
        use crate::segment::record::RecordIdentifier;

        let (provider, segment) = build_counter_cycle_and_dag_provider();
        let cyclic_def = NodeState::new(&provider, RecordIdentifier::new(segment, 32));
        let def = IndexDefinition::read(&cyclic_def, "/oak:index/counter").expect("read def");
        let err = CounterIndex::open(cyclic_def, &def)
            .entries()
            .expect_err("cyclic counter subtree must be rejected");
        assert!(
            matches!(err, IndexError::Record(crate::Error::InvalidFormat { .. })),
            "expected InvalidFormat, got {err:?}"
        );

        let dag_def = NodeState::new(&provider, RecordIdentifier::new(segment, 42));
        let entries = CounterIndex::open(dag_def, &def)
            .entries()
            .expect("sibling DAG sharing must succeed");
        assert_eq!(
            entries,
            vec![
                CounterEntry {
                    path: "/".to_owned(),
                    count: None,
                },
                CounterEntry {
                    path: "/left".to_owned(),
                    count: Some(10),
                },
                CounterEntry {
                    path: "/right".to_owned(),
                    count: Some(10),
                },
            ]
        );
    }
}
