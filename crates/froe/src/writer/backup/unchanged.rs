//! Prove that the current destination revision is already a backup.
//!
//! Oak's FileStoreBackupImpl.backup uses the stable identities retained
//! by the compactor to skip unchanged subtrees (see §2.5 of
//! `docs/analysis/write-backup-restore-recovery.md`). A stable identity
//! is only a candidate here. A damaged copy, or an edit that preserved an
//! identity, must not satisfy the check. A mismatch still takes the
//! ordinary full-copy path.

use super::{
    Error, HashSet, NodeState, Path, ProgressObserver, Repository, Result, SegmentProvider, Step,
    WorkUnit, source_head_generation,
};
use crate::content::node::{ChildNodeEntry, PropertyValues};
use crate::content::property::PropertyValue;
use crate::content::value::{BinaryValue, read_binary_stream};
use crate::packed_records::SegmentInterner;
use crate::progress::{count, observe};
use crate::writer::compaction::{COPIED_NODE_REPORT_STRIDE, RewrittenNodes};
use crate::writer::store_writer::certify_active_archive;

/// Called with the destination lock held. A missing or empty journal
/// leaves the normal writer responsible for deciding whether the store
/// may be bootstrapped. Never accept a reader's fallback to an older head.
pub(super) fn matches_backup(
    source: &Repository,
    directory: &Path,
    observer: &mut dyn ProgressObserver,
) -> Result<bool> {
    match std::fs::symlink_metadata(directory.join("journal.log")) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let target = Repository::open_regular_with_journal_limit(directory, 0, observer)?;
    if target.head_requires_confirmation()
        || source_head_generation(source, source.head_record_identifier())?
            != source_head_generation(&target, target.head_record_identifier())?
        || source.head().stable_identifier_bytes()? != target.head().stable_identifier_bytes()?
    {
        return Ok(false);
    }
    let equal = observe(
        observer,
        &Step::new("verifying backup", WorkUnit::Nodes),
        |observer| equal_trees(source, &target, observer),
    )?;
    if !equal {
        return Ok(false);
    }
    certify_backup_archives(&target, observer)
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
    enum Visit {
        Enter(u64, u64),
        Finish(u64, u64),
    }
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
        if !equal_node(original, copy)? {
            return Ok(false);
        }
        // A rewrite can change map layout and enumeration order.
        let mut children = original.child_node_entries()?;
        let mut copied = copy.child_node_entries()?;
        if children.len() != copied.len() {
            return Ok(false);
        }
        children.sort_by(|left, right| left.0.cmp(&right.0));
        copied.sort_by(|left, right| left.0.cmp(&right.0));
        if !children_resolve(copy, &copied)? {
            return Ok(false);
        }
        for ((name, child), (copied_name, copied_child)) in children.into_iter().zip(copied) {
            if name != copied_name {
                return Ok(false);
            }
            pending.push(Visit::Enter(
                segments.pack(child.record_identifier()),
                segments.pack(copied_child.record_identifier()),
            ));
        }
    }
    observer.step_advanced(count(verified.len));
    Ok(true)
}

/// Enumeration alone misses stale hashes. Oak can store a lone surrogate
/// as '?' while hashing its original UTF-16 unit (see `crate::java_name`).
/// The copier rebuilds that map from the decoded keys. Only accept the
/// destination when its sorted entries already resolve by those names.
fn children_resolve(parent: NodeState<'_>, children: &[ChildNodeEntry<'_>]) -> Result<bool> {
    if parent.child_node_count()? != count(children.len())
        || children.windows(2).any(|pair| pair[0].0 == pair[1].0)
    {
        return Ok(false);
    }
    for (name, child) in children {
        if parent
            .child_node(name)?
            .map(|node| node.record_identifier())
            != Some(child.record_identifier())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn equal_node(source: NodeState<'_>, target: NodeState<'_>) -> Result<bool> {
    let original = source.template()?;
    let copy = target.template()?;
    if source.stable_identifier_bytes()? != target.stable_identifier_bytes()?
        || original.primary_type != copy.primary_type
        || original.has_mixin_types != copy.has_mixin_types
        || original.mixin_types != copy.mixin_types
    {
        return Ok(false);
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
