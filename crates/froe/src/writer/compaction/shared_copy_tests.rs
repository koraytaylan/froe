//! The shared copy against the serial one: same content, same count, every
//! node once, and no segment ahead of one it references.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::*;
use crate::graph_walk::{Visit, WalkVisitor as _};
use crate::progress::DiscardedProgress;
use crate::segment::SegmentIdentifier;
use crate::store::Repository;
use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
use crate::writer::store_writer::WritableRepository;

/// Copies the head of `directory` and closes the store on the copy.
fn copy_with(
    directory: &TestDirectory,
    checkpoints: &BTreeSet<String>,
    purged: &HashSet<RecordIdentifier>,
    context_dependent: &HashSet<RecordIdentifier>,
    workers: usize,
) -> (RecordIdentifier, u64) {
    let store = WritableRepository::open(&directory.path).expect("open");
    let head = store.head();
    let mut generation = store.writing_generation().expect("generation");
    generation.generation += 1;
    generation.full_generation += 1;
    generation.is_compacted = true;
    let subtrees = SubtreeOmissions {
        omitted_subtree_records: purged,
        context_dependent_records: context_dependent,
    };
    let copied = deep_copy_within_store(
        &store,
        generation,
        head,
        CopyOmissions {
            checkpoints,
            subtrees: &subtrees,
        },
        workers,
        &mut DiscardedProgress,
    )
    .expect("copy");
    assert!(store.compare_and_set_head(head, copied.0));
    store.close().expect("close");
    copied
}

/// Both trees agree in names, properties and stable identifiers, node by
/// node, and share records in the same places.
fn assert_same_tree(left: (&Repository, RecordIdentifier), right: (&Repository, RecordIdentifier)) {
    let mut paired: HashMap<RecordIdentifier, HashSet<RecordIdentifier>> = HashMap::new();
    let mut pending = vec![(left.1, right.1)];
    while let Some((one, other)) = pending.pop() {
        if !paired.entry(one).or_default().insert(other) {
            continue;
        }
        let (one, other) = (left.0.node(one), right.0.node(other));
        assert_eq!(
            one.stable_identifier().expect("identifier"),
            other.stable_identifier().expect("identifier")
        );
        assert_eq!(
            format!("{:?}", one.properties().expect("properties")),
            format!("{:?}", other.properties().expect("properties"))
        );
        let one = one.child_node_entries().expect("children");
        let other = other.child_node_entries().expect("children");
        assert_eq!(one.len(), other.len());
        for ((name, one), (other_name, other)) in one.into_iter().zip(other) {
            assert_eq!(name, other_name);
            pending.push((one.record_identifier(), other.record_identifier()));
        }
    }
    assert!(
        paired.values().all(|partners| partners.len() == 1),
        "a node shared in one copy is shared in the other"
    );
}

/// Every segment follows all those it references in the archives, in the
/// order they were appended.
fn assert_segments_follow_their_references(directory: &TestDirectory, copy: RecordIdentifier) {
    let repository = Repository::open(&directory.path).expect("reader");
    let mut positions: HashMap<SegmentIdentifier, (std::path::PathBuf, u64)> = HashMap::new();
    let mut archives: Vec<_> = std::fs::read_dir(&directory.path)
        .expect("directory")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "tar"))
        .collect();
    archives.sort();
    for path in archives {
        let bytes = std::fs::read(&path).expect("archive");
        let mut offset = 0_usize;
        while offset + 512 <= bytes.len() && bytes[offset] != 0 {
            let header = &bytes[offset..offset + 512];
            let name = String::from_utf8_lossy(&header[..100]);
            let size = std::str::from_utf8(&header[124..135]).expect("size field");
            let size = usize::from_str_radix(size.trim_matches(['\0', ' ']), 8).expect("octal");
            if let Ok(segment) = name[..36].parse::<SegmentIdentifier>() {
                positions.insert(segment, (path.clone(), offset as u64));
            }
            offset += 512 + size.next_multiple_of(512);
        }
    }
    let generation = repository
        .segment(copy.segment)
        .expect("copy segment")
        .structure
        .generation;
    let mut checked = 0;
    for segment in repository.segment_identifiers() {
        if segment.is_bulk_segment() {
            continue;
        }
        let view = repository.segment(segment).expect("segment");
        if view.structure.generation != generation {
            continue;
        }
        for referenced in &view.structure.referenced_segments {
            assert!(
                positions[referenced] < positions[&segment],
                "{segment} was written before {referenced}, which it references"
            );
        }
        checked += 1;
    }
    assert!(checked > 0, "the copy wrote segments");
}

fn assert_shared_copy_matches_serial(build: impl Fn(&TestDirectory), name: &str) {
    let serial = TestDirectory::new(&format!("{name}-serial"));
    build(&serial);
    let shared = TestDirectory::new(&format!("{name}-shared"));
    copy_repository(&serial.path, &shared.path);
    let nothing = HashSet::new();
    let (serial_head, serial_nodes) = copy_with(&serial, &BTreeSet::new(), &nothing, &nothing, 1);
    let (shared_head, shared_nodes) = copy_with(&shared, &BTreeSet::new(), &nothing, &nothing, 4);
    assert_eq!(serial_nodes, shared_nodes);
    let serial_reader = Repository::open(&serial.path).expect("reader");
    let shared_reader = Repository::open(&shared.path).expect("reader");
    assert_eq!(
        distinct_reachable_nodes(&shared_reader, shared_head) as u64,
        shared_nodes,
        "every distinct node is copied once"
    );
    assert_same_tree((&serial_reader, serial_head), (&shared_reader, shared_head));
    crate::tooling::verify_node_tree(&shared_reader, shared_head).expect("the copy verifies");
    assert_segments_follow_their_references(&shared, shared_head);
}

#[test]
fn a_shared_copy_equals_a_serial_copy() {
    assert_shared_copy_matches_serial(build_populated_store, "copy-populated");
    assert_shared_copy_matches_serial(
        |directory| {
            build_store_with_checkpoints(directory);
        },
        "copy-checkpoints",
    );
    assert_shared_copy_matches_serial(|directory| build_wide_store(directory, 90), "copy-wide");
    assert_shared_copy_matches_serial(
        |directory| build_diamond_chain(directory, 40, 60),
        "copy-diamonds",
    );
}

#[test]
fn a_shared_copy_of_random_graphs_equals_a_serial_copy() {
    // Multiples of twenty build the large shapes, which several workers share.
    for seed in [1, 2, 3, 20, 40, 60, 80] {
        assert_shared_copy_matches_serial(
            |directory| build_random_dag(directory, seed),
            &format!("copy-random-{seed}"),
        );
    }
}

/// Many segments of nodes that share children across the whole store, so the
/// workers keep needing nodes that others have just rewritten.
fn build_tangled_store(directory: &TestDirectory) {
    const NODES: usize = 24_000;
    let mut random = Rng(77);
    let store = WritableRepository::open(&directory.path).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let mut written: Vec<RecordIdentifier> = Vec::with_capacity(NODES);
    for index in 0..NODES {
        let children = (0..index.min(3))
            .map(|child| {
                let distance = 1 + random.below(index.min(4_000));
                (format!("child{child}"), written[index - distance])
            })
            .collect::<Vec<_>>();
        let children = if children.len() < 2 {
            ChildNodesToWrite::Zero
        } else {
            ChildNodesToWrite::Many(children)
        };
        let value = writer
            .write_string(&format!("{index:0>400}"))
            .expect("value");
        let property = PropertyToWrite {
            name: "payload".to_owned(),
            property_type: crate::content::property::PropertyType::String,
            values: PropertyValuesToWrite::Single(value),
        };
        let node = writer.write_node(None, &[], &children, &[property]);
        written.push(node.expect("node"));
    }
    let children = written
        .iter()
        .step_by(11)
        .enumerate()
        .map(|(index, &node)| (format!("entry{index:05}"), node))
        .collect();
    let root = writer
        .write_node(None, &[], &ChildNodesToWrite::Many(children), &[])
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super-root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
}

#[test]
fn segments_of_a_tangled_copy_follow_those_they_reference() {
    assert_shared_copy_matches_serial(build_tangled_store, "copy-tangled");
}

struct OmissionStore {
    /// The subtree the run purges, which head and checkpoints both hold.
    purged: RecordIdentifier,
    /// Its parent, the same record in the head and in every checkpoint.
    holder: RecordIdentifier,
}

/// A head and two checkpoints around one shared content root, beside enough
/// ballast for several workers to take part.
fn build_omission_store(directory: &TestDirectory) -> OmissionStore {
    let store = WritableRepository::open(&directory.path).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let mut node = |children: Vec<(String, RecordIdentifier)>, label: &str| {
        let value = writer.write_string(label).expect("value");
        let children = match children.len() {
            0 => ChildNodesToWrite::Zero,
            1 => {
                let (name, node) = children.into_iter().next().expect("one");
                ChildNodesToWrite::One { name, node }
            }
            _ => ChildNodesToWrite::Many(children),
        };
        let property = PropertyToWrite {
            name: "label".to_owned(),
            property_type: crate::content::property::PropertyType::String,
            values: PropertyValuesToWrite::Single(value),
        };
        writer
            .write_node(None, &[], &children, &[property])
            .expect("node")
    };
    let named = |name: &str, node| (name.to_owned(), node);
    let leaf = node(Vec::new(), "purged leaf");
    let purged = node(vec![named("leaf", leaf)], "purged");
    let kept = node(Vec::new(), "kept");
    let holder = node(vec![named("kept", kept), named("purged", purged)], "holder");
    let ballast = (0..3_000)
        .map(|index| {
            let child = node(Vec::new(), &format!("ballast {index}"));
            (format!("ballast{index:05}"), child)
        })
        .collect();
    let ballast = node(ballast, "ballast");
    let root = node(
        vec![named("ballast", ballast), named("holder", holder)],
        "root",
    );
    let retired_only = node(Vec::new(), "only the retired checkpoint holds this");
    let retired_root = node(
        vec![named("holder", holder), named("only", retired_only)],
        "retired root",
    );
    let retained = node(vec![named("root", root)], "retained");
    let retired = node(vec![named("root", retired_root)], "retired");
    let checkpoints = node(
        vec![named("retained", retained), named("retired", retired)],
        "checkpoints",
    );
    let head = node(
        vec![named("checkpoints", checkpoints), named("root", root)],
        "super-root",
    );
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
    OmissionStore { purged, holder }
}

#[test]
fn omissions_apply_only_where_a_serial_copy_applies_them() {
    let serial = TestDirectory::new("omit-serial");
    let records = build_omission_store(&serial);
    let shared = TestDirectory::new("omit-shared");
    copy_repository(&serial.path, &shared.path);
    let head_root = {
        let reader = Repository::open(&serial.path).expect("reader");
        let root = reader
            .head()
            .child_node("root")
            .expect("root")
            .expect("root");
        root.record_identifier()
    };
    let retired = BTreeSet::from(["retired".to_owned()]);
    let purged = HashSet::from([records.purged]);
    let context_dependent = HashSet::from([records.holder, head_root]);
    let (serial_head, serial_nodes) = copy_with(&serial, &retired, &purged, &context_dependent, 1);
    let (shared_head, shared_nodes) = copy_with(&shared, &retired, &purged, &context_dependent, 4);
    assert_eq!(serial_nodes, shared_nodes);

    let reader = Repository::open(&shared.path).expect("reader");
    let serial_reader = Repository::open(&serial.path).expect("reader");
    assert_same_tree((&serial_reader, serial_head), (&reader, shared_head));
    let present = |path: &str| {
        let mut node = reader.node(shared_head);
        for name in path.split('/') {
            match node.child_node(name).expect("child") {
                Some(child) => node = child,
                None => return false,
            }
        }
        true
    };
    assert!(present("root/holder/kept"));
    assert!(!present("root/holder/purged"), "purged from the head");
    assert!(
        present("checkpoints/retained/root/holder/purged/leaf"),
        "a retained checkpoint keeps what it froze"
    );
    assert!(!present("checkpoints/retired"), "retired by name");
}

/// The serial walk's own error is the answer, whatever a worker met first.
#[test]
fn a_shared_verification_reports_the_serial_error() {
    let directory = TestDirectory::new("verify-corrupt");
    build_wide_store(&directory, 60);
    let repository = Repository::open(&directory.path).expect("reader");
    let head = repository.head_record_identifier();
    let nodes =
        crate::tooling::verify_node_tree_shared(&repository, head, 4, &mut DiscardedProgress)
            .expect("intact");
    assert_eq!(nodes, distinct_reachable_nodes(&repository, head) as u64);

    // Hide a segment the head reaches but does not lie in.
    let hidden = first_leaf(&repository, head).segment;
    assert_ne!(hidden, head.segment, "the store spans several segments");
    let provider = HidingProvider {
        repository: &repository,
        hidden,
    };
    let serial = crate::tooling::verify_node_tree(&provider, head).expect_err("corrupt");
    let shared =
        crate::tooling::verify_node_tree_shared(&provider, head, 4, &mut DiscardedProgress)
            .expect_err("corrupt");
    assert_eq!(serial.to_string(), shared.to_string());
}

fn first_leaf(repository: &Repository, root: RecordIdentifier) -> RecordIdentifier {
    let mut node = repository.node(root);
    while let Some((_, child)) = node
        .child_node_entries()
        .expect("children")
        .into_iter()
        .next()
    {
        node = child;
    }
    node.record_identifier()
}

struct HidingProvider<'repository> {
    repository: &'repository Repository,
    hidden: SegmentIdentifier,
}

impl crate::content::provider::SegmentProvider for HidingProvider<'_> {
    fn segment(
        &self,
        identifier: SegmentIdentifier,
    ) -> Result<crate::segment::view::SegmentView<'_>> {
        if identifier == self.hidden {
            return Err(Error::InvalidFormat {
                details: format!("segment {identifier} is hidden"),
            });
        }
        self.repository.segment(identifier)
    }

    fn string(&self, record: RecordIdentifier) -> Result<std::sync::Arc<str>> {
        crate::content::value::read_string(self, record).map(std::sync::Arc::from)
    }

    fn template(
        &self,
        record: RecordIdentifier,
    ) -> Result<std::sync::Arc<crate::content::template::Template>> {
        crate::content::template::read_template(self, record).map(std::sync::Arc::new)
    }
}

/// What one worker wrote serves the others, so the copy holds a repeated
/// value once however many workers meet it, and only from a segment that is
/// already in the store.
#[test]
fn the_workers_of_a_copy_share_the_records_they_wrote() {
    let directory = TestDirectory::new("shared-memos");
    let store = WritableRepository::open(&directory.path).expect("open");
    let nothing = HashSet::new();
    let subtrees = SubtreeOmissions {
        omitted_subtree_records: &nothing,
        context_dependent_records: &nothing,
    };
    let retired = BTreeSet::new();
    let omissions = CopyOmissions {
        checkpoints: &retired,
        subtrees: &subtrees,
    };
    let generation = store.writing_generation().expect("generation");
    let mut visitors = shared_copy::copy_visitors(&store, generation, omissions, 2);
    // Two nodes of different types. The long values are over the limit of the
    // memo by content, so only their source records find their copies.
    let source_node = |kind: &str| {
        let mut writer = store.record_writer(generation);
        let mut property = |name: &str, text: &str| PropertyToWrite {
            name: name.to_owned(),
            property_type: crate::content::property::PropertyType::String,
            values: PropertyValuesToWrite::Single(writer.write_string(text).expect("value")),
        };
        let mut properties = vec![
            property("long", &kind.repeat(2_000)),
            property("short", kind),
        ];
        crate::writer::record_writer::sort_properties_for_template(&mut properties);
        let node = writer.write_node(Some(kind), &[], &ChildNodesToWrite::Zero, &properties);
        writer.finish().expect("finish");
        node.expect("node")
    };
    let mut copy = |worker: usize, record| {
        let place = shared_copy::CopyPlace::Content;
        let visit = Visit { record, place };
        let copied = visitors[worker].finish(&visit, Vec::new()).expect("copy");
        visitors[worker].publish().expect("publish");
        copied
    };
    let (repeated, other) = (source_node("repeated"), source_node("other"));
    // Equal content in records of its own, so only the content finds it again.
    let twin = source_node("repeated");
    assert_ne!(repeated, twin);
    let first = copy(0, repeated);
    // Its first record of the next segment publishes those of the last.
    copy(0, other);
    let second = copy(1, repeated);
    let twin = copy(1, twin);
    assert_ne!(first, second);

    let template_and_values = |node| {
        let node = NodeState::new(&store, node);
        let mut records = vec![node.template_identifier().expect("template")];
        node.visit_stored_property_records(&node.template().expect("template"), |_, record| {
            records.push(record);
            Ok(())
        })
        .expect("properties");
        records
    };
    assert_eq!(template_and_values(first), template_and_values(second));
    assert_eq!(template_and_values(first).len(), 3);
    let written = template_and_values(first);
    let mut of_twin = template_and_values(twin);
    of_twin.retain(|record| written.contains(record));
    assert_eq!(of_twin.len(), 2, "the template and the short value");
}

/// Writes nodes from the leaves up; the last one is the head.
fn write_nodes(store: &WritableRepository, nodes: &[&[(&str, usize)]]) -> Vec<RecordIdentifier> {
    let mut writer = store.record_writer(store.writing_generation().expect("generation"));
    let mut written: Vec<RecordIdentifier> = Vec::new();
    for children in nodes {
        let named = |&(name, node): &(&str, usize)| (name.to_owned(), written[node]);
        let children = match children {
            [] => ChildNodesToWrite::Zero,
            [child] => {
                let (name, node) = named(child);
                ChildNodesToWrite::One { name, node }
            }
            _ => ChildNodesToWrite::Many(children.iter().map(named).collect()),
        };
        let node = writer.write_node(None, &[], &children, &[]).expect("node");
        written.push(node);
    }
    writer.finish().expect("finish");
    written
}

/// The container loses its retired checkpoints. Content that happens to be
/// the same record does not, whichever the walk meets first.
#[test]
fn a_filtered_checkpoint_container_is_no_other_nodes_copy() {
    let directory = TestDirectory::new("copy-mirrored-container");
    let store = WritableRepository::open(&directory.path).expect("open");
    let written = write_nodes(
        &store,
        &[
            &[],
            &[("root", 0)],
            &[("retained", 1), ("retired", 1)],
            &[("mirror", 2)],
            &[("checkpoints", 2), ("root", 3)],
        ],
    );
    assert!(store.compare_and_set_head(store.head(), written[4]));
    store.close().expect("close");

    let retired = BTreeSet::from(["retired".to_owned()]);
    let nothing = HashSet::new();
    let (head, _) = copy_with(&directory, &retired, &nothing, &nothing, 4);
    let reader = Repository::open(&directory.path).expect("reader");
    let child = |node: &NodeState<'_>, name: &str| {
        let child = node.child_node(name).expect("child").expect("present");
        child.record_identifier()
    };
    let head = reader.node(head);
    let checkpoints = child(&head, "checkpoints");
    let mirror = child(&reader.node(child(&head, "root")), "mirror");
    assert_eq!(child_names(&reader.node(checkpoints)), ["retained"]);
    let mut mirrored = child_names(&reader.node(mirror));
    mirrored.sort();
    assert_eq!(mirrored, ["retained", "retired"]);
}

/// A shared walk only notices that work ran out. The error still names the
/// record that closes the cycle.
#[test]
fn a_copy_of_a_cyclic_tree_names_the_cycle() {
    let directory = TestDirectory::new("copy-cyclic");
    let store = WritableRepository::open(&directory.path).expect("open");
    let written = write_nodes(&store, &[&[], &[("loop", 0)], &[("root", 1)]]);
    let (looping, head) = (written[1], written[2]);

    // The same segment again, in which the node's only child is itself.
    let view = store.segment(looping.segment).expect("segment");
    let position = view.record_position(looping.record_number).expect("node");
    let mut bytes = view.bytes.to_vec();
    let slot: &mut [u8; 6] = (&mut bytes[position + 12..position + 18])
        .try_into()
        .expect("the child slot");
    crate::writer::segment_builder::SegmentBufferBuilder::write_record_identifier_bytes(
        0,
        looping.record_number,
        slot,
    );
    let generation = store.writing_generation().expect("generation");
    let segment = crate::writer::identifier_generator::new_data_segment_identifier();
    store
        .persist_segment(crate::writer::segment_builder::BuiltSegment {
            identifier: segment,
            bytes,
            generation,
            referenced_segments: Vec::new(),
            binary_reference_identifiers: Vec::new(),
        })
        .expect("persist");

    let nothing = HashSet::new();
    let subtrees = SubtreeOmissions {
        omitted_subtree_records: &nothing,
        context_dependent_records: &nothing,
    };
    let retired = BTreeSet::new();
    let omissions = CopyOmissions {
        checkpoints: &retired,
        subtrees: &subtrees,
    };
    let head = RecordIdentifier::new(segment, head.record_number);
    let error = deep_copy_within_store(
        &store,
        generation,
        head,
        omissions,
        4,
        &mut DiscardedProgress,
    )
    .expect_err("cyclic");
    let error = error.to_string();
    assert!(error.contains("at /root/loop"), "{error}");
    assert!(error.contains("contained in its own subtree"), "{error}");
}
