//! Prove that the current destination revision is already a backup.
//!
//! Oak's FileStoreBackupImpl.backup uses the stable identities retained
//! by the compactor to skip unchanged subtrees (see §2.5 of
//! `docs/analysis/write-backup-restore-recovery.md`). A stable identity
//! is only a candidate here. A damaged copy, or an edit that preserved an
//! identity, must not satisfy the check. A mismatch still takes the
//! ordinary full-copy path.

use super::{
    Error, HashSet, NodeState, ProgressObserver, Repository, Result, SegmentProvider, Step,
    WorkUnit, source_head_generation,
};
use crate::content::list::uncounted_list_entries;
use crate::content::map::canonical;
use crate::content::node::PropertyValues;
use crate::content::property::{PropertyValue, read_property_value};
use crate::content::template::{ChildNodeArity, Template};
use crate::content::value::{BinaryValue, read_binary_stream};
use crate::packed_records::SegmentInterner;
use crate::progress::{count, observe};
use crate::segment::RecordIdentifier;
use crate::writer::compaction::{COPIED_NODE_REPORT_STRIDE, RewrittenNodes};
use crate::writer::store_writer::certify_active_archive;

/// Called with the destination lock held. Never accept a reader's
/// fallback to an older head.
pub(super) fn matches_backup(
    source: &Repository,
    target: &Repository,
    observer: &mut dyn ProgressObserver,
) -> Result<bool> {
    if target.head_requires_confirmation()
        || source_head_generation(source, source.head_record_identifier())?
            != source_head_generation(target, target.head_record_identifier())?
        || source.head().stable_identifier_bytes()? != target.head().stable_identifier_bytes()?
    {
        return Ok(false);
    }
    let equal = observe(
        observer,
        &Step::new("verifying backup", WorkUnit::Nodes),
        |observer| equal_trees(source, target, observer),
    )?;
    if !equal {
        return Ok(false);
    }
    certify_backup_archives(target, observer)
}

/// The read path alone can serve a recovered archive or a payload
/// whose TAR checksum no longer agrees. Check the physical archives
/// behind the current head, including its bulk blocks, without scanning
/// the contents of unrelated historical backups.
fn certify_backup_archives(
    target: &Repository,
    observer: &mut dyn ProgressObserver,
) -> Result<bool> {
    let mut archives = std::collections::BTreeSet::new();
    let head = target.head_record_identifier().segment;
    let mut reached = HashSet::from([head]);
    let mut pending = vec![head];
    while let Some(segment) = pending.pop() {
        let position = target
            .segment_locations
            .get(&segment)
            .ok_or(Error::SegmentNotFound {
                segment_identifier: segment,
            })?;
        archives.insert(*position);
        if segment.is_data_segment() {
            let view = target.segment(segment)?;
            for &reference in &view.structure.referenced_segments {
                if reached.insert(reference) {
                    pending.push(reference);
                }
            }
        }
    }
    observe(
        observer,
        &Step::new("certifying backup archives", WorkUnit::Archives)
            .with_total(count(archives.len())),
        |observer| {
            let mut all_indexed = true;
            for (index, position) in archives.into_iter().enumerate() {
                let archive = &target.archives()[position];
                // A journal append can survive a crash before archive
                // close. Let writable startup rebuild that archive under
                // the same lock, but still reject certification errors
                // in any indexed archive reached by this head.
                if archive.is_recovered() {
                    all_indexed = false;
                } else {
                    certify_active_archive(target, archive)?;
                }
                observer.step_advanced(count(index + 1));
            }
            Ok(all_indexed)
        },
    )
}

/// The copier rewrites each source node exactly once. Memoize that
/// correspondence only on exit, so cycles cannot pass as shared nodes.
/// A second target for a shared source requires a fresh copy rather
/// than potentially expanding two DAGs into their Cartesian product.
fn equal_trees(
    source: &Repository,
    target: &Repository,
    observer: &mut dyn ProgressObserver,
) -> Result<bool> {
    let mut segments = SegmentInterner::new();
    let mut verified = RewrittenNodes::new();
    let mut ancestors = HashSet::new();
    let mut pending = vec![Visit::Enter(
        segments.pack(source.head_record_identifier()),
        segments.pack(target.head_record_identifier()),
    )];
    while let Some(visit) = pending.pop() {
        let (original, copy) = match visit {
            Visit::Finish(original, copy) => {
                ancestors.remove(&original);
                verified.insert(original, copy);
                if count(verified.len).is_multiple_of(COPIED_NODE_REPORT_STRIDE) {
                    observer.step_advanced(count(verified.len));
                }
                continue;
            }
            Visit::Enter(original, copy) => (original, copy),
        };
        if let Some(previous) = verified.get(original) {
            if previous != copy {
                return Ok(false);
            }
            continue;
        }
        if !ancestors.insert(original) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "source node {} is contained in its own subtree",
                    segments.unpack(original)
                ),
            });
        }
        pending.push(Visit::Finish(original, copy));
        let original = source.node(segments.unpack(original));
        let copy = target.node(segments.unpack(copy));
        let original_template = original.template()?;
        let copy_template = copy.template()?;
        if !equal_node(original, copy, &original_template, &copy_template)?
            || !queue_children(
                original,
                copy,
                &original_template.child_arity,
                &copy_template.child_arity,
                &mut segments,
                &mut pending,
            )?
        {
            return Ok(false);
        }
    }
    observer.step_advanced(count(verified.len));
    Ok(true)
}

enum Visit {
    Enter(u64, u64),
    Finish(u64, u64),
}

fn queue_children(
    source: NodeState<'_>,
    target: NodeState<'_>,
    source_arity: &ChildNodeArity,
    target_arity: &ChildNodeArity,
    segments: &mut SegmentInterner,
    pending: &mut Vec<Visit>,
) -> Result<bool> {
    let start = pending.len();
    let mut enqueue = |source, target| {
        pending.push(Visit::Enter(segments.pack(source), segments.pack(target)));
    };
    match (source_arity, target_arity) {
        (ChildNodeArity::Zero, ChildNodeArity::Zero) => return Ok(true),
        (ChildNodeArity::One { child_name }, ChildNodeArity::One { child_name: other }) => {
            if child_name != other {
                return Ok(false);
            }
            enqueue(
                source.child_map_identifier()?,
                target.child_map_identifier()?,
            );
            return Ok(true);
        }
        (ChildNodeArity::Many, ChildNodeArity::Many) => {
            let mut original = source.child_node_cursor()?;
            let resolved = canonical::visit_entries(
                target.provider(),
                target.child_map_identifier()?,
                |name, value| {
                    let Some((original_name, child)) = original.next_entry()? else {
                        return Ok(false);
                    };
                    if name != original_name {
                        return Ok(false);
                    }
                    enqueue(child.record_identifier(), value);
                    Ok(true)
                },
            )?;
            if resolved {
                return Ok(original.next_entry()?.is_none()
                    && target.child_node_count()? == count(pending.len() - start));
            }
        }
        _ => {}
    }
    // Rewrites can normalize stale hashes and reorder the source. A diff or
    // an unusual trie layout also needs the reader's actual lookup semantics.
    pending.truncate(start);
    match_children_by_name(source, target, |original, copy| {
        pending.push(Visit::Enter(segments.pack(original), segments.pack(copy)));
    })
}

fn match_children_by_name(
    source: NodeState<'_>,
    target: NodeState<'_>,
    mut enqueue: impl FnMut(RecordIdentifier, RecordIdentifier),
) -> Result<bool> {
    let mut entries = std::collections::HashMap::new();
    let mut original = source.child_node_cursor()?;
    while let Some((name, child)) = original.next_entry()? {
        if entries.insert(name, child.record_identifier()).is_some() {
            return Ok(false);
        }
    }
    let mut copied = target.child_node_cursor()?;
    if copied.remaining_declared() != count(entries.len()) {
        return Ok(false);
    }
    while let Some((name, child)) = copied.next_entry()? {
        let Some(original) = entries.remove(&name) else {
            return Ok(false);
        };
        if target
            .child_node(&name)?
            .map(|node| node.record_identifier())
            != Some(child.record_identifier())
        {
            return Ok(false);
        }
        enqueue(original, child.record_identifier());
    }
    Ok(entries.is_empty())
}

fn equal_node(
    source: NodeState<'_>,
    target: NodeState<'_>,
    original: &Template,
    copy: &Template,
) -> Result<bool> {
    if source.stable_identifier_bytes()? != target.stable_identifier_bytes()?
        || original.primary_type != copy.primary_type
        || original.has_mixin_types != copy.has_mixin_types
        || original.mixin_types != copy.mixin_types
    {
        return Ok(false);
    }
    if original.properties.is_empty() && copy.properties.is_empty() {
        return Ok(true);
    }
    if original.properties == copy.properties
        && original
            .properties
            .iter()
            .all(|property| !property.is_multiple)
    {
        return equal_scalar_properties(source, target, original, copy);
    }
    // Compare stored properties separately from the template head,
    // including ordinary properties named jcr:primaryType or jcr:mixinTypes.
    let mut properties = source.stored_properties()?;
    let mut copied = target.stored_properties()?;
    if properties.len() != copied.len() {
        return Ok(false);
    }
    properties.sort_by(|left, right| left.name.cmp(&right.name));
    copied.sort_by(|left, right| left.name.cmp(&right.name));
    for (property, other) in properties.iter().zip(&copied) {
        if property.name != other.name || property.property_type != other.property_type {
            return Ok(false);
        }
        let (values, others) = match (&property.values, &other.values) {
            (PropertyValues::Single(value), PropertyValues::Single(other)) => {
                (std::slice::from_ref(value), std::slice::from_ref(other))
            }
            (PropertyValues::Multiple(values), PropertyValues::Multiple(others))
                if values.len() == others.len() =>
            {
                (values.as_slice(), others.as_slice())
            }
            _ => return Ok(false),
        };
        for (value, other) in values.iter().zip(others) {
            if !equal_value(source, target, value, other)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The copier normally retains the property slot order. Compare scalar values
/// directly from their lists, reusing the result for adjacent references to the
/// same pair of records interpreted under the same property type.
fn equal_scalar_properties(
    source: NodeState<'_>,
    target: NodeState<'_>,
    original: &Template,
    copy: &Template,
) -> Result<bool> {
    let size = count(original.properties.len());
    let left = uncounted_list_entries(
        source.provider(),
        source.property_list_identifier(original)?,
        size,
    )?;
    let right = uncounted_list_entries(
        target.provider(),
        target.property_list_identifier(copy)?,
        size,
    )?;
    let mut previous = None;
    for ((left, right), slot) in left.into_iter().zip(right).zip(&original.properties) {
        let pair = (left, right, slot.property_type);
        if previous == Some(pair) {
            continue;
        }
        let value = read_property_value(source.provider(), left, slot.property_type)?;
        let other = read_property_value(target.provider(), right, slot.property_type)?;
        if !equal_value(source, target, &value, &other)? {
            return Ok(false);
        }
        previous = Some(pair);
    }
    Ok(true)
}

fn equal_value(
    source: NodeState<'_>,
    target: NodeState<'_>,
    value: &PropertyValue,
    other: &PropertyValue,
) -> Result<bool> {
    match (value, other) {
        // The writer preserves signed zero and canonicalizes NaNs.
        (PropertyValue::Double(left), PropertyValue::Double(right)) => {
            Ok(left.to_bits() == right.to_bits() || left.is_nan() && right.is_nan())
        }
        (
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier: left,
                ..
            }),
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier: right,
                ..
            }),
        ) => {
            // Even identical record or block identifiers in two stores
            // can have different bytes. Never use a same-store shortcut.
            let mut original = read_binary_stream(source.provider(), *left)?;
            let mut copy = read_binary_stream(target.provider(), *right)?;
            if original.len() != copy.len() {
                return Ok(false);
            }
            let mut first = [0; 4096];
            let mut second = [0; 4096];
            loop {
                let length = original.read_chunk(&mut first)?;
                if copy.read_chunk(&mut second)? != length || first[..length] != second[..length] {
                    return Ok(false);
                }
                if length == 0 {
                    return Ok(true);
                }
            }
        }
        // External binaries carry the blob identifier only.
        _ => Ok(value == other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::DiscardedProgress;
    use crate::writer::backup::test_support::{
        TestDirectory, assert_content, populate, populate_with_bulk_binary,
    };
    use crate::writer::backup::{BackupOutcome, CopySource, SourceHeadPolicy, backup, restore};
    use crate::writer::{RepositoryLock, WritableRepository, compaction};
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;

    fn run_backup(source: &Path, target: &Path) -> BackupOutcome {
        CopySource::open_with_progress(source, &mut DiscardedProgress)
            .expect("open source")
            .backup_to_with_outcome(
                target,
                SourceHeadPolicy::RequireNewest,
                &mut DiscardedProgress,
            )
            .expect("back up")
    }

    fn files(directory: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
        fs::read_dir(directory)
            .expect("list files")
            .map(|entry| {
                let file = entry.expect("read entry");
                (file.file_name(), fs::read(file.path()).expect("read file"))
            })
            .collect()
    }

    #[test]
    fn unchanged_backup_preserves_every_file_and_restore_still_advances() {
        let source = TestDirectory::new("unchanged-source");
        let target = TestDirectory::new("unchanged-target");
        populate(&source.path);
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Copied
        );
        let before = files(&target.path);
        let head = Repository::open(&target.path)
            .expect("target")
            .head_record_identifier();
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
        backup(&source.path, &target.path).expect("repeat through the plain API");
        assert_eq!(files(&target.path), before);

        restore(&source.path, &target.path).expect("restore even an identical snapshot");
        let restored = Repository::open(&target.path).expect("restored");
        assert_ne!(restored.head_record_identifier(), head);
        assert_eq!(restored.checkpoints().expect("checkpoints").len(), 1);
    }

    #[test]
    fn matching_backup_still_requires_the_target_lock() {
        let source = TestDirectory::new("unchanged-lock-source");
        let target = TestDirectory::new("unchanged-lock-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        let lock = RepositoryLock::acquire(&target.path).expect("lock the destination");
        let error = backup(&source.path, &target.path).expect_err("target in use");
        assert!(error.to_string().contains("locked"), "{error}");
        drop(lock);
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
    }

    #[test]
    fn unresolved_or_torn_destination_tail_never_counts_as_a_match() {
        let source = TestDirectory::new("unchanged-tail-source");
        let target = TestDirectory::new("unchanged-tail-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        for suffix in ["invalid root 456\n", "torn"] {
            fs::OpenOptions::new()
                .append(true)
                .open(target.path.join("journal.log"))
                .expect("open journal")
                .write_all(suffix.as_bytes())
                .expect("simulate damage");
            assert_eq!(
                run_backup(&source.path, &target.path),
                BackupOutcome::Copied
            );
            let current = Repository::open(&target.path).expect("reopen");
            assert!(!current.head_requires_confirmation());
            assert_content(&target.path, "Backup Source");
        }
    }

    #[test]
    fn a_checkpoint_change_on_either_side_requires_a_new_copy() {
        let source = TestDirectory::new("unchanged-checkpoint-source");
        let target = TestDirectory::new("unchanged-checkpoint-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        for directory in [&target.path, &source.path] {
            let store = WritableRepository::open(directory).expect("edit store");
            assert_eq!(
                crate::writer::remove_all_checkpoints(&store).expect("remove"),
                1
            );
            store.close().expect("publish");
            assert_eq!(
                run_backup(&source.path, &target.path),
                BackupOutcome::Copied
            );
            let current = Repository::open(&target.path).expect("reopen target");
            let expected = Repository::open(&source.path).expect("reopen source");
            assert_eq!(
                current.checkpoints().expect("target checkpoints").len(),
                expected.checkpoints().expect("source checkpoints").len()
            );
        }
    }

    #[test]
    fn compaction_changes_the_required_generation_even_if_stable_identifiers_match() {
        let source = TestDirectory::new("unchanged-generation-source");
        let target = TestDirectory::new("unchanged-generation-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        let mut store = WritableRepository::open(&source.path).expect("source");
        compaction::compact(&mut store, compaction::CompactionKind::Full).expect("compact");
        store.close().expect("publish");
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Copied
        );
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
    }

    #[test]
    fn matching_child_entries_require_lookup_under_the_decoded_name() {
        use crate::writer::ChildNodesToWrite;

        let stale = TestDirectory::new("unchanged-stale-hash");
        let normalized = TestDirectory::new("unchanged-normalized-hash");
        let store = WritableRepository::open(&stale.path).expect("bootstrap");
        let root = store
            .head_node()
            .child_node("root")
            .expect("lookup")
            .expect("root")
            .record_identifier();
        let mut writer = store.record_writer(store.writing_generation().expect("generation"));
        let children = ChildNodesToWrite::Many(vec![
            ("root".to_owned(), root),
            (crate::java_name::name_of_units(&[0xDE00]), root),
        ]);
        let head = writer
            .write_node(None, &[], &children, &[])
            .expect("super-root");
        writer.finish().expect("finish");
        store.replace_head(head);
        store.close().expect("close");

        let resolves = |directory: &Path| {
            let store = Repository::open(directory).expect("read");
            let head = store.head();
            assert!(
                head.child_node_entries()
                    .expect("enumerate")
                    .iter()
                    .any(|(name, _)| name == "?")
            );
            head.child_node("?").expect("lookup decoded name").is_some()
        };
        assert!(!resolves(&stale.path));
        backup(&stale.path, &normalized.path).expect("copy using decoded names");
        assert!(resolves(&normalized.path));
        assert_eq!(
            run_backup(&stale.path, &normalized.path),
            BackupOutcome::Unchanged
        );
        assert_eq!(
            run_backup(&normalized.path, &stale.path),
            BackupOutcome::Copied
        );
        assert!(resolves(&stale.path));
        assert_eq!(
            run_backup(&normalized.path, &stale.path),
            BackupOutcome::Unchanged
        );
    }

    #[test]
    fn matching_stable_identifiers_do_not_hide_a_changed_property() {
        let source = TestDirectory::new("unchanged-property-source");
        let target = TestDirectory::new("unchanged-property-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        let archive = target.path.join("data00000a.tar");
        let mut bytes = fs::read(&archive).expect("archive");
        let title = b"Backup Source";
        let offset = bytes
            .windows(title.len())
            .position(|value| value == title)
            .expect("title");
        bytes[offset] = b'X';
        fs::write(archive, bytes).expect("change the property in place");
        assert_content(&target.path, "Xackup Source");

        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Copied
        );
        assert_content(&target.path, "Backup Source");
    }

    #[test]
    fn identical_record_identifiers_do_not_hide_a_changed_bulk_byte() {
        let source = TestDirectory::new("unchanged-bulk-source");
        let target = TestDirectory::new("unchanged-bulk-target");
        populate_with_bulk_binary(&source.path);
        compaction::copy_repository(&source.path, &target.path);
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
        let last_byte = {
            let target = Repository::open(&target.path).expect("target");
            target.archives()[0]
                .index()
                .expect("index")
                .entries()
                .iter()
                .filter(|entry| entry.segment_identifier.is_bulk_segment())
                .map(|entry| (entry.position + entry.size - 1) as usize)
                .max()
                .expect("bulk payload")
        };
        let archive = target.path.join("data00000a.tar");
        let mut bytes = fs::read(&archive).expect("archive");
        bytes[last_byte] ^= 1;
        fs::write(archive, bytes).expect("change one byte");

        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Copied
        );
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
    }

    #[test]
    fn retry_after_journal_append_before_archive_close_recovers_then_verifies() {
        let source = TestDirectory::new("interrupted-backup-source");
        let target = TestDirectory::new("interrupted-backup-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        let (head, end) = {
            let store = Repository::open(&target.path).expect("completed backup");
            let end = store.archives()[0]
                .index()
                .expect("sealed archive")
                .entries()
                .iter()
                .map(|entry| {
                    u64::from(entry.position) + u64::from(entry.size).next_multiple_of(512)
                })
                .max()
                .expect("at least one segment");
            (store.head_record_identifier(), end)
        };
        let archive = target.path.join("data00000a.tar");
        fs::OpenOptions::new()
            .write(true)
            .open(&archive)
            .expect("open backup archive")
            .set_len(end)
            .expect("retain the padded entries but remove the trailer");
        let interrupted = fs::read(&archive).expect("interrupted archive");
        {
            let store = Repository::open(&target.path).expect("read through recovery");
            assert!(store.archives()[0].is_recovered());
            assert_eq!(store.head_record_identifier(), head);
            assert!(!store.head_requires_confirmation());
        }

        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Copied
        );
        assert_eq!(
            fs::read(target.path.join("data00000a.tar.bak")).expect("original preserved"),
            interrupted
        );
        let repaired = Repository::open(&target.path).expect("reopen after retry");
        assert!(
            repaired
                .archives()
                .iter()
                .all(|archive| archive.index().is_some())
        );
        assert_ne!(repaired.head_record_identifier(), head);
        assert_content(&target.path, "Backup Source");
        let before = files(&target.path);
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
        assert_eq!(files(&target.path), before);
    }

    #[test]
    fn an_unreadable_tar_header_cannot_pass_on_logical_equality() {
        let source = TestDirectory::new("unchanged-damaged-source");
        let target = TestDirectory::new("unchanged-damaged-target");
        populate(&source.path);
        backup(&source.path, &target.path).expect("first backup");
        let archive = target.path.join("data00000a.tar");
        let mut bytes = fs::read(&archive).expect("archive");
        bytes[0] = b'!';
        fs::write(archive, bytes).expect("damage the first TAR header");
        assert_content(&target.path, "Backup Source");
        let before = files(&target.path);
        let error = backup(&source.path, &target.path).expect_err("bad header");
        assert!(matches!(error, Error::InvalidFormat { .. }), "{error}");
        assert_eq!(files(&target.path), before);
    }

    #[test]
    fn a_shared_subtree_is_verified_once_even_under_exponentially_many_paths() {
        let source = compaction::TestDirectory::new("unchanged-diamonds-source");
        let target = TestDirectory::new("unchanged-diamonds-target");
        compaction::build_diamond_chain(&source, 40, 0);
        backup(&source.path, &target.path).expect("first backup");
        assert_eq!(
            run_backup(&source.path, &target.path),
            BackupOutcome::Unchanged
        );
    }
}
