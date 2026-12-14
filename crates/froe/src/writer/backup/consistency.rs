//! Deciding whether a candidate revision is whole: a bounded walk of its
//! tree that remembers the corrupt paths it has already proven, so a
//! shared subtree is not re-verified per candidate.

use super::{HashSet, NodeState, RecordIdentifier, Result, SegmentProvider};
use crate::packed_records::PackedRecordSet;

/// Whether a candidate super-root passes Oak's consistency gate: the
/// tree under its `root` child and the tree under every checkpoint's
/// `root` snapshot must traverse without a missing segment or malformed
/// record, and a checkpoint *without* a root snapshot fails the revision
/// (Java's null `retrieve`). Checkpoint metadata is not verified — Java
/// never reads it here, and being stricter could reject a head a real
/// AEM instance serves fine. Inline binaries have every block resolved
/// and read (without being materialized) so a head whose binary bulk
/// segments are missing fails the gate.
///
/// `corrupt_memory` is Java's shared `corruptedPaths` set — flat and
/// unkeyed: every remembered path must exist and pass a shallow check
/// under the head's content root *and* under every checkpoint root this
/// candidate has (a checkpoint the candidate lacks is simply never
/// probed), or the candidate is rejected without a full traversal.
///
/// Deliberate deviation from Java: errors while *enumerating* a
/// candidate's checkpoints reject only that candidate, where Java aborts
/// the whole run with the journal untouched. Nothing is lost — the
/// original journal survives as the `.bak` copy — and recovery still
/// finds the newest candidate whose trees all verify.
pub(crate) fn is_fully_consistent(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    corrupt_memory: &mut Vec<String>,
) -> bool {
    let super_root = NodeState::new(provider, record);
    // Exact packed record set (matching compaction's visited tracking) so
    // shared subtrees are never evicted and re-walked.
    let mut visited = PackedRecordSet::new();

    // Java's per-tree interleave, order included: the head is probed and
    // walked first — recording its corrupt path before any checkpoint is
    // even resolved — then each checkpoint in stored order is resolved
    // (a missing root snapshot rejects, Java's null retrieve), probed,
    // and walked. The interleave matters: a rejection must not skip the
    // recording a preceding tree's walk would have made, because older
    // candidates consume that memory.
    let Ok(Some(content_root)) = super_root.child_node("root") else {
        return false;
    };
    if !every_corrupt_path_verifies(provider, &content_root, corrupt_memory) {
        return false;
    }
    if let Err(corrupt_path) = verify_tree(provider, content_root.record_identifier(), &mut visited)
    {
        remember_corrupt(corrupt_memory, corrupt_path);
        return false;
    }

    let Ok(Some(checkpoints)) = super_root.child_node("checkpoints") else {
        return false;
    };
    let Ok(checkpoint_entries) = checkpoints.child_node_entries() else {
        return false;
    };
    for (_, checkpoint) in checkpoint_entries {
        let Ok(Some(snapshot_root)) = checkpoint.child_node("root") else {
            return false;
        };
        if !every_corrupt_path_verifies(provider, &snapshot_root, corrupt_memory) {
            return false;
        }
        if let Err(corrupt_path) =
            verify_tree(provider, snapshot_root.record_identifier(), &mut visited)
        {
            remember_corrupt(corrupt_memory, corrupt_path);
            return false;
        }
    }
    true
}

/// Re-probes the remembered corrupt paths under one tree root, in
/// insertion order: each must exist and pass a shallow check — a missing
/// path counts as still corrupt (this candidate may simply predate the
/// corrupted node), exactly like Java.
pub(crate) fn every_corrupt_path_verifies(
    provider: &dyn SegmentProvider,
    tree_root: &NodeState<'_>,
    corrupt_memory: &[String],
) -> bool {
    for corrupt_path in corrupt_memory {
        let Ok(Some(corrupt_node)) = resolve_descendant(tree_root, corrupt_path) else {
            return false;
        };
        if check_node_shallow(provider, corrupt_node.record_identifier()).is_err() {
            return false;
        }
    }
    true
}

/// Resolves a relative path (empty = the node itself) under a node.
pub(crate) fn resolve_descendant<'provider>(
    node: &NodeState<'provider>,
    relative_path: &str,
) -> Result<Option<NodeState<'provider>>> {
    let mut current = *node;
    for name in relative_path
        .split('/')
        .filter(|segment| !segment.is_empty())
    {
        match current.child_node(name)? {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Records a newly found corrupt path once.
pub(crate) fn remember_corrupt(corrupt_memory: &mut Vec<String>, corrupt_path: String) {
    if !corrupt_memory.contains(&corrupt_path) {
        corrupt_memory.push(corrupt_path);
    }
}

/// Checks one node without recursing: every stored property is verified
/// and every inline binary read without materializing large strings or
/// property vectors — the recovery gate always verifies binaries.
pub(crate) fn check_node_shallow(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
) -> Result<()> {
    NodeState::new(provider, record).verify_properties_shallow(true)
}

/// Fully traverses one tree, sharing the visited set across trees so
/// records the checkpoints share with the live content verify once. On
/// failure returns the relative path of the corrupt node (empty for the
/// tree root itself).
///
/// The walk carries its own stack on the heap and imposes no depth limit:
/// depth is a property of the candidate store, not something this code may
/// choose. Termination on a self-referential record graph is the exact
/// `ancestors` set.
pub(crate) fn verify_tree(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    visited: &mut PackedRecordSet,
) -> std::result::Result<(), String> {
    /// One suspended node: children still to descend into, and the path
    /// length to restore when it completes.
    struct Frame {
        record: RecordIdentifier,
        pending_children: Vec<(String, RecordIdentifier)>,
        parent_path_length: usize,
    }

    /// Checks one node and enumerates its children. `None` means the memo
    /// already holds it, so the subtree needs no walking.
    fn open(
        provider: &dyn SegmentProvider,
        record: RecordIdentifier,
        visited: &PackedRecordSet,
        ancestors: &mut HashSet<RecordIdentifier>,
        path: &str,
    ) -> std::result::Result<Option<Vec<(String, RecordIdentifier)>>, String> {
        // A node inside its own subtree is corruption and fails the gate;
        // meeting an already-completed node again is ordinary shared-
        // subtree deduplication and verifies for free. Tested before the
        // memo so a cycle can never be served from it.
        if ancestors.contains(&record) {
            return Err(path.to_owned());
        }
        if visited.contains(record) {
            return Ok(None);
        }
        ancestors.insert(record);
        check_node_shallow(provider, record).map_err(|_| path.to_owned())?;
        let node = NodeState::new(provider, record);
        let children = node.child_node_entries().map_err(|_| path.to_owned())?;
        let mut children: Vec<(String, RecordIdentifier)> = children
            .into_iter()
            .map(|(name, child)| (name, child.record_identifier()))
            .collect();
        // Reversed so `pop` yields enumeration order.
        children.reverse();
        Ok(Some(children))
    }

    let mut ancestors = HashSet::new();
    let mut path = String::new();
    let Some(children) = open(provider, record, visited, &mut ancestors, &path)? else {
        return Ok(());
    };
    let mut stack = vec![Frame {
        record,
        pending_children: children,
        parent_path_length: 0,
    }];

    loop {
        let next = stack
            .last_mut()
            .expect("the loop returns before the stack empties")
            .pending_children
            .pop();
        if let Some((name, child)) = next {
            let parent_path_length = path.len();
            path.push('/');
            path.push_str(&name);
            match open(provider, child, visited, &mut ancestors, &path)? {
                Some(children) => stack.push(Frame {
                    record: child,
                    pending_children: children,
                    parent_path_length,
                }),
                None => path.truncate(parent_path_length),
            }
            continue;
        }
        let finished = stack.pop().expect("a frame was just inspected");
        ancestors.remove(&finished.record);
        // On completion, never on entry. Entering a node into the memo before
        // its subtree is verified caches failed and cyclic subtrees, and makes
        // a shared root the *oldest* entry of its own subtree, so any subtree
        // larger than the budget guarantees the sibling misses.
        if !visited.contains(finished.record) {
            visited.insert(finished.record);
        }
        if stack.is_empty() {
            return Ok(());
        }
        path.truncate(finished.parent_path_length);
    }
}

#[cfg(test)]
mod tests {
    use super::check_node_shallow;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::content::template::tests::{TemplateArity, template_record};
    use crate::content::value::{BLOCK_SIZE, MEDIUM_VALUE_LIMIT};
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;
    use crate::store::Repository;
    use crate::writer::backup::recover::recover_journal;
    use crate::writer::backup::test_support::{TestDirectory, write_revision_with_children};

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

    #[test]
    fn check_node_shallow_accepts_over_64mib_string_and_rejects_corrupt_binary_or_scalar() {
        let segment = data_segment_identifier(1);
        let huge_len = 64 * 1024 * 1024u64 + BLOCK_SIZE;
        let top_entries = huge_len.div_ceil(BLOCK_SIZE).div_ceil(255) as usize;
        let repeated_ids = |record_number: u32, count: usize| -> Vec<u8> {
            let id = identifier_bytes(record_number);
            let mut bytes = Vec::with_capacity(count * id.len());
            for _ in 0..count {
                bytes.extend_from_slice(&id);
            }
            bytes
        };
        let mut huge_string_record = ((huge_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        huge_string_record.extend_from_slice(&identifier_bytes(11));

        // Long inline binary whose block list points at a nonexistent record (999).
        let binary_len = BLOCK_SIZE * 5;
        let mut corrupt_binary_record = ((binary_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        corrupt_binary_record.extend_from_slice(&identifier_bytes(15));
        let mut bad_block_list = repeated_ids(3, 4);
        bad_block_list.extend_from_slice(&identifier_bytes(999));

        let mut name_bucket = Vec::new();
        name_bucket.extend_from_slice(&identifier_bytes(1));
        name_bucket.extend_from_slice(&identifier_bytes(2));

        let mut bad_long_values = Vec::new();
        bad_long_values.extend_from_slice(&identifier_bytes(12));
        bad_long_values.extend_from_slice(&identifier_bytes(4));

        let mut bad_binary_values = Vec::new();
        bad_binary_values.extend_from_slice(&identifier_bytes(12));
        bad_binary_values.extend_from_slice(&identifier_bytes(16));

        let records = vec![
            (1, 4, small_string_record("huge")),
            (2, 4, small_string_record("checked")),
            (3, 5, vec![b'a'; BLOCK_SIZE as usize]),
            (4, 4, small_string_record("not-a-long")),
            (10, 2, repeated_ids(3, 255)),
            (11, 2, repeated_ids(10, top_entries)),
            (12, 4, huge_string_record),
            (13, 2, name_bucket),
            (14, 2, bad_long_values),
            (15, 2, bad_block_list),
            (16, 4, corrupt_binary_record),
            (17, 2, bad_binary_values),
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(1), &[1]),
            ),
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(13), &[1, 3]),
            ),
            (
                22,
                6,
                template_record(None, &[], &TemplateArity::Zero, Some(13), &[1, 2]),
            ),
            (30, 7, node_record(30, 20, &[12])),
            (31, 7, node_record(31, 21, &[14])),
            (32, 7, node_record(32, 22, &[17])),
        ];
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));

        check_node_shallow(&provider, RecordIdentifier::new(segment, 30))
            .expect("valid >64 MiB string property must pass shallow consistency check");
        assert!(
            check_node_shallow(&provider, RecordIdentifier::new(segment, 31)).is_err(),
            "corrupt Long scalar must still be rejected"
        );
        assert!(
            check_node_shallow(&provider, RecordIdentifier::new(segment, 32)).is_err(),
            "corrupt inline binary must still be rejected"
        );
    }

    #[test]
    fn recovery_picks_the_newest_revision_even_when_it_has_fewer_nodes() {
        // A recovery must return the newest committed state, never an older
        // one that happens to reach more content — otherwise a commit that
        // deleted content would be silently reverted.
        let directory = TestDirectory::new("recover-newest");
        write_revision_with_children(&directory.path, 8); // older, larger
        std::thread::sleep(std::time::Duration::from_millis(5));
        write_revision_with_children(&directory.path, 2); // newer, smaller

        let newest_head = {
            let repository = Repository::open(&directory.path).expect("reader");
            repository.head_record_identifier()
        };

        std::fs::remove_file(directory.path.join("journal.log")).expect("remove journal");
        let outcome = recover_journal(&directory.path).expect("recover");
        assert_eq!(
            outcome.recovered_head, newest_head,
            "recovery returns the newest revision, not the larger older one"
        );
        // The recovered content has the newer, smaller child set.
        let repository = Repository::open(&directory.path).expect("reader");
        let content = repository
            .node_at_path("/content")
            .expect("resolve")
            .expect("present");
        assert_eq!(content.child_node_count().expect("count"), 2);
    }
}
