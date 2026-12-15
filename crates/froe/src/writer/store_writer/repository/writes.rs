//! Writing through the repository: persisting a segment, rereading one
//! from disk, and the flush that makes a head move visible.
//!
//! The session state these operate on lives in
//! [`crate::writer::store_writer::session`]; this is the repository's side
//! of it.

use super::*;
use crate::journal::MAX_JOURNAL_BYTES;
use crate::writer::store_writer::file_identity::{FileAccess, open_regular_file_no_follow};

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FlushRecertifyHookPoint {
    BeforeJournalWrite,
    AfterJournalSync,
}

#[cfg(test)]
type FlushRecertifyHook = Box<dyn FnMut()>;

#[cfg(test)]
std::thread_local! {
    static FLUSH_RECERTIFY_HOOK: std::cell::RefCell<Option<(FlushRecertifyHookPoint, FlushRecertifyHook)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn invoke_flush_recertify_hook(point: FlushRecertifyHookPoint) {
    let hook = FLUSH_RECERTIFY_HOOK.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_some_and(|(armed, _)| *armed == point) {
            guard.take().map(|(_, callback)| callback)
        } else {
            None
        }
    });
    if let Some(mut callback) = hook {
        callback();
    }
}

fn append_journal_entry(
    journal_file: &mut File,
    entry_bytes: &[u8],
    certificate: Option<&FinalizedSessionCertificate>,
) -> Result<()> {
    journal_file.write_all(entry_bytes)?;
    journal_file.sync_data()?;
    #[cfg(test)]
    invoke_flush_recertify_hook(FlushRecertifyHookPoint::AfterJournalSync);
    if let Some(certificate) = certificate {
        certificate.recertify()?;
    }
    Ok(())
}

fn rollback_journal_append(journal_file: &mut File, len_before: u64) -> std::io::Result<()> {
    use std::io::{Seek as _, SeekFrom};

    journal_file.set_len(len_before)?;
    journal_file.seek(SeekFrom::End(0))?;
    journal_file.sync_data()?;
    Ok(())
}

/// Walks every archive this session wrote and proves each of its segments
/// is exactly what the session recorded: right archive, right position,
/// right payload, right generation, and trailers that agree.
///
/// Returns the segments and archives actually seen, so the caller can name
/// anything the session expected but the disk does not hold.
pub(crate) fn certify_session_archives<'archives>(
    provider: &crate::store::Repository,
    archives: &'archives [TarArchiveReader],
    base_names: &std::collections::HashSet<&str>,
    expected_segments: &HashMap<SegmentIdentifier, SessionSegment>,
    expected_archive_order: &HashMap<String, Vec<SegmentIdentifier>>,
) -> Result<(
    std::collections::HashSet<SegmentIdentifier>,
    std::collections::HashSet<&'archives str>,
)> {
    let mut seen = std::collections::HashSet::new();
    let mut seen_archives = std::collections::HashSet::new();
    for archive in archives
        .iter()
        .filter(|archive| !base_names.contains(archive.file_name()))
    {
        if archive.is_recovered() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "finalized session archive {} has no valid index",
                    archive.file_name()
                ),
            });
        }
        if archive.segment_count() == 0 {
            return Err(Error::InvalidFormat {
                details: format!(
                    "finalized session archive {} contains no session segments",
                    archive.file_name()
                ),
            });
        }
        let expected_order = expected_archive_order
            .get(archive.file_name())
            .ok_or_else(|| Error::InvalidFormat {
                details: format!(
                    "finalized archive {} was not created by the current write session",
                    archive.file_name()
                ),
            })?;
        let mut actual_in_file_order = archive
            .index()
            .expect("a non-recovered session archive has an index")
            .entries()
            .to_vec();
        actual_in_file_order.sort_by_key(|entry| entry.position);
        let actual_order: Vec<_> = actual_in_file_order
            .iter()
            .map(|entry| entry.segment_identifier)
            .collect();
        if actual_order.as_slice() != expected_order.as_slice() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "finalized session archive {} changed the physical write order or archive boundary of its session segments",
                    archive.file_name()
                ),
            });
        }
        seen_archives.insert(archive.file_name());
        let (expected_graph, expected_binary_references) =
            certify_archive_segments(provider, archive, expected_segments, &mut seen)?;
        validate_exact_archive_trailers(
            archive,
            archive.file_name(),
            &expected_graph,
            &expected_binary_references,
        )?;
    }
    Ok((seen, seen_archives))
}

impl WritableRepository {
    /// Appends one entry to the session's physical write-order ledger.
    ///
    /// The archive name is shared with the other writes to the same archive
    /// rather than allocated per segment: writes go to one archive until it
    /// rotates, so the previous entry almost always already holds it.
    pub(in crate::writer::store_writer) fn record_session_write(
        &self,
        archive_file_name: &str,
        identifier: SegmentIdentifier,
    ) {
        let mut writes = self
            .session_segment_writes
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let shared_name = match writes.last() {
            Some(previous) if *previous.archive_file_name == *archive_file_name => {
                Arc::clone(&previous.archive_file_name)
            }
            _ => Arc::from(archive_file_name),
        };
        writes.push(SessionSegmentWrite {
            archive_file_name: shared_name,
            identifier,
        });
    }

    /// Re-reads a session segment from the archive it was written to.
    ///
    /// Rotated archives are reopened mappings and answer directly. The
    /// archive still being written answers through the writer's positional
    /// read-back; the cache budget keeps that archive resident, so this is
    /// the path a smaller-than-default budget would take rather than the
    /// ordinary one. Nothing here holds the write-state lock across a
    /// provider call, and no caller reaches a provider read while holding it.
    pub(in crate::writer::store_writer) fn reread_session_segment(
        &self,
        segment_identifier: SegmentIdentifier,
    ) -> Result<SegmentView<'_>> {
        let bytes = {
            let session_archives = self
                .session_archives
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let rotated = session_archives
                .iter()
                .find_map(|archive| archive.segment_data(segment_identifier))
                .map(<[u8]>::to_vec);
            if let Some(bytes) = rotated {
                bytes
            } else {
                let state = self.lock_write_state();
                let open = state
                    .tar_writer
                    .as_ref()
                    .and_then(|writer| writer.read_segment(segment_identifier).transpose())
                    .transpose()?;
                open.ok_or(Error::SegmentNotFound { segment_identifier })?
            }
        };
        let structure = Arc::new(ParsedSegment::parse(segment_identifier, &bytes)?);
        let shared = (structure, Arc::new(bytes));
        self.session_segment_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(segment_identifier, shared.clone());
        Ok(SegmentView {
            structure: shared.0,
            bytes: crate::segment::view::SegmentBytes::Shared(shared.1),
        })
    }

    /// Whether any source of this store holds the segment.
    #[must_use]
    pub fn contains_segment(&self, segment_identifier: SegmentIdentifier) -> bool {
        self.session_segments
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&segment_identifier)
            || self
                .base_archives
                .iter()
                .any(|archive| archive.contains_segment(segment_identifier))
    }

    /// The garbage collection generation of an existing segment, from the
    /// archive index or the session state.
    #[must_use]
    pub fn segment_generation(
        &self,
        segment_identifier: SegmentIdentifier,
    ) -> Option<GarbageCollectionGeneration> {
        if let Some(session) = self
            .session_segments
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&segment_identifier)
        {
            return Some(session.generation);
        }
        for archive in &self.base_archives {
            if let Some(entry) = archive.index_entry(segment_identifier) {
                return Some(GarbageCollectionGeneration {
                    generation: entry.generation,
                    full_generation: entry.full_generation,
                    is_compacted: entry.is_compacted,
                });
            }
            if archive.contains_segment(segment_identifier) {
                // Recovered archive without index metadata: parse the header.
                return self.segment(segment_identifier).ok().map(|view| {
                    GarbageCollectionGeneration {
                        generation: view.structure.generation,
                        full_generation: view.structure.full_generation,
                        is_compacted: view.structure.is_compacted,
                    }
                });
            }
        }
        None
    }

    /// The generation new, non-compacting writes must use: the head
    /// segment's generation with the compacted flag cleared.
    pub fn writing_generation(&self) -> Result<GarbageCollectionGeneration> {
        self.writing_generation_at(self.head())
    }

    /// The write generation for an operation based on a captured head.
    pub(in crate::writer) fn writing_generation_at(
        &self,
        head: RecordIdentifier,
    ) -> Result<GarbageCollectionGeneration> {
        let generation = self
            .segment_generation(head.segment)
            .ok_or(Error::SegmentNotFound {
                segment_identifier: head.segment,
            })?;
        Ok(GarbageCollectionGeneration {
            is_compacted: false,
            ..generation
        })
    }

    /// Persists one built segment: appends it to the current archive
    /// (rotating past the size threshold) and makes it readable.
    pub fn persist_segment(&self, segment: BuiltSegment) -> Result<()> {
        let structure = Arc::new(ParsedSegment::parse(segment.identifier, &segment.bytes)?);

        let mut state = self.lock_write_state();
        if self
            .session_segments
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&segment.identifier)
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "segment {} was written more than once in the current session",
                    segment.identifier
                ),
            });
        }
        if state.tar_writer.is_none() {
            let archive_number = state.next_archive_number.take().ok_or_else(|| {
                Error::InvalidFormat {
                    details: "the archive-number namespace is exhausted at u32::MAX; refusing to wrap to data00000a.tar"
                        .to_owned(),
                }
            })?;
            state.next_archive_number = archive_number.checked_add(1);
            let file_name = format!("data{archive_number:05}a.tar");
            state.tar_writer = Some(TarArchiveWriter::new_exclusive(&self.directory, &file_name));
        }
        let tar_writer = state
            .tar_writer
            .as_mut()
            .ok_or_else(|| Error::InvalidFormat {
                details: "the archive writer disappeared while locked".to_owned(),
            })?;
        let archive_file_name = tar_writer
            .path()
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .ok_or_else(|| Error::InvalidFormat {
                details: format!(
                    "session archive path {} has no UTF-8 file name",
                    tar_writer.path().display()
                ),
            })?
            .to_owned();
        let tar_generation = if segment.identifier.is_data_segment() {
            segment.generation
        } else {
            GarbageCollectionGeneration {
                generation: 0,
                full_generation: 0,
                is_compacted: false,
            }
        };
        let was_created = tar_writer.is_created();
        let write_result = tar_writer.write_segment(
            segment.identifier,
            &segment.bytes,
            tar_generation,
            &segment.referenced_segments,
            &segment.binary_reference_identifiers,
        );
        if !was_created && tar_writer.is_created() {
            self.directory_needs_sync
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let length = write_result?;
        let finished = (length >= self.maximum_archive_size)
            .then(|| state.tar_writer.take())
            .flatten();
        if let Some(finished) = finished {
            self.close_archive_writer(finished)?;
        }

        self.session_segments
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                segment.identifier,
                SessionSegment {
                    generation: stored_segment_generation(segment.identifier, &structure),
                    payload_crc: crate::checksum::crc32(&segment.bytes),
                },
            );
        // The payload goes to the read-back cache, not to permanent session
        // state: it is already durable in the archive this call just appended
        // it to, and the cache is sized to keep the open archive resident.
        self.session_segment_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(segment.identifier, (structure, Arc::new(segment.bytes)));
        self.record_session_write(&archive_file_name, segment.identifier);
        drop(state);
        Ok(())
    }

    /// Publishes a new head only if the in-memory head still equals
    /// `expected`. Returns `Ok(false)` on conflict. A successful publication
    /// is durable before another caller can move or observe the new head.
    pub fn compare_and_flush_head(
        &self,
        expected: RecordIdentifier,
        new_head: RecordIdentifier,
    ) -> Result<bool> {
        let mut state = self.lock_write_state();
        if state.head != expected {
            return Ok(false);
        }
        state.head = new_head;
        if let Err(error) = self.flush_locked(&mut state) {
            // The expected head may itself be a pending low-level write.
            // Never discard that earlier caller's work on our failure.
            state.head = expected;
            return Err(error);
        }
        Ok(true)
    }

    /// Flushes with Oak's durability ordering: archive fsync first, then
    /// — only when the head moved since the last flush — one appended
    /// journal line, fdatasynced. Pending segment bytes are forced to
    /// disk even when the head is unchanged, exactly like Java's
    /// `flush()`; only the journal line is conditional.
    /// If the entry would exceed the journal size limit, the in-memory
    /// head returns to the last durable head when one exists.
    pub fn flush(&self) -> Result<()> {
        self.flush_locked(&mut self.lock_write_state())
    }

    fn flush_locked(&self, state: &mut WriteState) -> Result<()> {
        let head_moved = state.persisted_head != Some(state.head);
        let finalized_session_certificate = if self.seal_archive_before_head && head_moved {
            // Cleanup is an offline maintenance transaction. Its newly
            // checkpoint-free head must never become durable while its TAR
            // still lacks graph/catalog/index trailers. Consume and fully
            // close the writer, persist the directory entry, then traverse
            // the exact head through fresh on-disk archive readers.
            if let Some(tar_writer) = state.tar_writer.take() {
                self.close_archive_writer(tar_writer)?;
            }
            sync_directory_strict(&self.directory)?;
            self.directory_needs_sync
                .store(false, std::sync::atomic::Ordering::Release);
            let certificate = self.validate_finalized_session(Some(state.head))?;
            #[cfg(test)]
            certificate.substitute_first_path_if_armed("checkpoint.tar-durable-before-journal")?;
            #[cfg(test)]
            crate::writer::fault_injection::crash_if_armed("checkpoint.tar-durable-before-journal");
            Some(certificate)
        } else if let Some(tar_writer) = &mut state.tar_writer {
            tar_writer.flush()?;
            None
        } else {
            None
        };
        if !head_moved {
            return Ok(());
        }
        if self
            .directory_needs_sync
            .load(std::sync::atomic::Ordering::Acquire)
        {
            sync_directory_strict(&self.directory)?;
            self.directory_needs_sync
                .store(false, std::sync::atomic::Ordering::Release);
        }
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let head = state.head;
        let line = format!(
            "{}:{} root {timestamp}\n",
            head.segment, head.record_number as i32
        );
        // A crash may leave the previous journal append without its line
        // terminator. Appending the next head directly would concatenate the
        // two revisions and make the newly committed head invisible to every
        // Oak-compatible reader. Segment bytes are already durable above, so
        // assembling the separator and entry before mutating the journal
        // ensures no bytes reach disk if pre-write certification fails.
        let entry_bytes = if journal_needs_separator(&self.directory.join("journal.log"))? {
            format!("\n{line}")
        } else {
            line
        };
        let journal_len_before = state.journal_file.metadata()?.len();
        if journal_len_before.saturating_add(entry_bytes.len() as u64) > MAX_JOURNAL_BYTES {
            // Restore under the same lock as the size check. Neither a later
            // commit nor close() should publish the refused revision.
            if let Some(persisted_head) = state.persisted_head {
                state.head = persisted_head;
            }
            return Err(Error::InvalidFormat {
                details: format!(
                    "appending to journal.log would exceed maximum size of {MAX_JOURNAL_BYTES} bytes"
                ),
            });
        }
        #[cfg(test)]
        invoke_flush_recertify_hook(FlushRecertifyHookPoint::BeforeJournalWrite);
        if let Some(certificate) = &finalized_session_certificate {
            certificate.recertify()?;
        }
        if let Err(error) = append_journal_entry(
            &mut state.journal_file,
            entry_bytes.as_bytes(),
            finalized_session_certificate.as_ref(),
        ) {
            if rollback_journal_append(&mut state.journal_file, journal_len_before).is_err() {
                state.persisted_head = None;
            }
            return Err(error);
        }
        state.persisted_head = Some(head);
        Ok(())
    }

    /// Certifies every finalized session archive through freshly opened disk
    /// readers before a prepared head can reach the journal or
    /// post-compaction cleanup can mutate a base archive.
    ///
    /// A structurally valid index alone is insufficient: every session UUID
    /// must occur exactly once and in a session-created archive, every entry
    /// name/CRC/payload/generation must match the immutable in-memory write,
    /// no extra UUID may share a session archive, and graph/BRF trailers must
    /// equal a reconstruction through the complete fresh provider.
    pub(in crate::writer::store_writer) fn validate_finalized_session(
        &self,
        head: Option<RecordIdentifier>,
    ) -> Result<FinalizedSessionCertificate> {
        let expected_writes = self
            .session_segment_writes
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let certificate = FinalizedSessionCertificate::capture(&self.directory, &expected_writes)?;
        self.validate_finalized_session_semantics(head)?;
        certificate.recertify()?;
        Ok(certificate)
    }

    /// The order this session recorded writing its segments, per archive,
    /// after proving the write-order ledger and the segment set agree.
    pub(super) fn expected_session_archive_order(
        &self,
        expected_segments: &HashMap<SegmentIdentifier, SessionSegment>,
    ) -> Result<HashMap<String, Vec<SegmentIdentifier>>> {
        let expected_writes = self
            .session_segment_writes
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if expected_writes.len() != expected_segments.len() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "session write-order ledger contains {} entries for {} distinct segments",
                    expected_writes.len(),
                    expected_segments.len()
                ),
            });
        }
        let mut expected_archive_order: HashMap<String, Vec<SegmentIdentifier>> = HashMap::new();
        let mut ordered_identifiers = std::collections::HashSet::new();
        for write in &expected_writes {
            if !expected_segments.contains_key(&write.identifier)
                || !ordered_identifiers.insert(write.identifier)
            {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "session write-order ledger contains an absent or repeated segment {}",
                        write.identifier
                    ),
                });
            }
            expected_archive_order
                .entry(write.archive_file_name.to_string())
                .or_default()
                .push(write.identifier);
        }
        Ok(expected_archive_order)
    }

    pub(in crate::writer::store_writer) fn validate_finalized_session_semantics(
        &self,
        head: Option<RecordIdentifier>,
    ) -> Result<()> {
        #[cfg(test)]
        self.finalized_session_semantic_validations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let expected_segments: HashMap<SegmentIdentifier, SessionSegment> = self
            .session_segments
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let expected_archive_order = self.expected_session_archive_order(&expected_segments)?;

        if let Some(head) = head
            && !expected_segments.contains_key(&head.segment)
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "cleanup head {head} is not part of the current write session; refusing to append it to the journal"
                ),
            });
        }

        // A fresh read-only repository gives validation the exact active
        // archive set plus lazy, bounded segment parsing. Building the older
        // eager archive provider parsed every segment in every base archive
        // under the cleanup lock, even though certification normally touches
        // only the new session and its reachable dependencies. Repository
        // opening binds the journal head but indexes all active segments, so
        // finalized session segments remain addressable before their new head
        // is appended to the journal.
        let provider = crate::store::Repository::open_regular(&self.directory)?;
        let archives = provider.archives();
        reject_duplicate_active_segments(archives)?;
        let base_names: std::collections::HashSet<&str> = self
            .base_archives
            .iter()
            .map(TarArchiveReader::file_name)
            .collect();
        let (seen, seen_archives) = certify_session_archives(
            &provider,
            archives,
            &base_names,
            &expected_segments,
            &expected_archive_order,
        )?;
        if seen_archives.len() != expected_archive_order.len() {
            let mut missing_archives: Vec<_> = expected_archive_order
                .keys()
                .filter(|name| !seen_archives.contains(name.as_str()))
                .cloned()
                .collect();
            missing_archives.sort();
            return Err(Error::InvalidFormat {
                details: format!(
                    "finalized session archives omit expected archive(s): {missing_archives:?}"
                ),
            });
        }
        if seen.len() != expected_segments.len() {
            let mut missing: Vec<_> = expected_segments
                .keys()
                .filter(|identifier| !seen.contains(identifier))
                .copied()
                .collect();
            missing.sort_by_key(|identifier| {
                (
                    identifier.most_significant_bits,
                    identifier.least_significant_bits,
                )
            });
            return Err(Error::InvalidFormat {
                details: format!(
                    "finalized session archives omit {} session segment(s): {missing:?}",
                    missing.len()
                ),
            });
        }

        if let Some(head) = head {
            let disk_head = provider.segment(head.segment)?;
            if disk_head.structure.record_type(head.record_number) != Some(RecordType::Node) {
                return Err(Error::InvalidFormat {
                    details: format!("cleanup head {head} is not a finalized node record"),
                });
            }
            crate::tooling::verify_node_tree(&provider, head).map_err(|error| {
                Error::InvalidFormat {
                    details: format!(
                        "finalized cleanup head {head} failed its pre-journal health traversal: {error}"
                    ),
                }
            })?;
        }
        Ok(())
    }

    /// Finalizes one session TAR and, for prepared cleanup sessions, copies
    /// and verifies the active repository archive's uid/gid/mode before the
    /// new archive can become journal-visible.
    pub(in crate::writer::store_writer) fn close_archive_writer(
        &self,
        tar_writer: TarArchiveWriter,
    ) -> Result<()> {
        let path = tar_writer.path().to_owned();
        if !tar_writer.close()? {
            return Ok(());
        }
        let reopened_file = if let Some(source_metadata) = &self.cleanup_archive_metadata {
            let file = open_regular_file_no_follow(&path, FileAccess::ReadWrite)?;
            preserve_file_metadata(&file, source_metadata)?;
            file
        } else {
            open_regular_file_no_follow(&path, FileAccess::ReadOnly)?
        };
        // Reopen what was just finished. A rotated archive's segments must
        // stay readable for the rest of the session — a later record can
        // reference one — and a mapping is how they stay readable without
        // the session holding their bytes. Reopening also drops the file
        // descriptor: `TarArchiveReader` keeps only the mapping.
        let reopened = TarArchiveReader::open_file(&path, &reopened_file)?;
        self.session_archives
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(reopened);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::store_writer::repository::WritableRepository;
    use crate::writer::store_writer::test_support::TestDirectory;
    use std::sync::atomic::Ordering;

    fn write_empty_child_head(
        store: &WritableRepository,
        name: &str,
    ) -> crate::segment::record::RecordIdentifier {
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let child = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("child");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: name.to_owned(),
                    node: child,
                },
                &[],
            )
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
            .expect("super root");
        writer.finish().expect("finish");
        head
    }

    #[test]
    fn directory_needs_sync_tracks_archive_creation_rotation_and_flush() {
        let directory = TestDirectory::new("directory-needs-sync");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            // Bootstrap already created data00000a.tar and moved head; not yet flushed.
            assert!(
                store.directory_needs_sync.load(Ordering::Acquire),
                "bootstrap archive creation must mark directory_needs_sync"
            );
            store.flush().expect("flush bootstrap");
            assert!(
                !store.directory_needs_sync.load(Ordering::Acquire),
                "flush after head movement must clear directory_needs_sync"
            );
            store.close().expect("close");
        }

        let mut store = WritableRepository::open(&directory.path).expect("reopen");
        assert!(
            !store.directory_needs_sync.load(Ordering::Acquire),
            "reopening an existing store must start with directory_needs_sync = false"
        );

        // First write creates data00001a.tar.
        let head_one = write_empty_child_head(&store, "first");
        assert!(
            store.directory_needs_sync.load(Ordering::Acquire),
            "creating a new archive must set directory_needs_sync"
        );

        // Flush without head movement must preserve directory_needs_sync until journal append.
        store.flush().expect("flush without head move");
        assert!(
            store.directory_needs_sync.load(Ordering::Acquire),
            "flush without head movement must keep directory_needs_sync armed"
        );

        // Flush with head movement syncs the directory and clears directory_needs_sync.
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head_one));
        store.flush().expect("flush head one");
        assert!(
            !store.directory_needs_sync.load(Ordering::Acquire),
            "flush with head movement must clear directory_needs_sync"
        );

        // Writing into the same already-synced archive does not re-arm directory_needs_sync.
        let head_two = write_empty_child_head(&store, "second");
        assert!(
            !store.directory_needs_sync.load(Ordering::Acquire),
            "writing into an existing session archive must not re-arm directory_needs_sync"
        );
        assert!(store.compare_and_set_head(head_one, head_two));
        store.flush().expect("flush head two");

        // Force rotation on the next write by lowering maximum_archive_size.
        // That write finishes into the already-synced archive and rotates it closed.
        store.maximum_archive_size = 1;
        let head_three = write_empty_child_head(&store, "third");
        assert!(
            !store.directory_needs_sync.load(Ordering::Acquire),
            "closing an already-synced archive on rotation does not create a new archive yet"
        );
        assert!(store.compare_and_set_head(head_two, head_three));
        store.flush().expect("flush head three");

        // The write after rotation opens a brand-new archive file and must re-arm directory_needs_sync.
        let head_four = write_empty_child_head(&store, "fourth");
        assert!(
            store.directory_needs_sync.load(Ordering::Acquire),
            "creating a new archive after rotation must re-arm directory_needs_sync"
        );
        assert!(store.compare_and_set_head(head_three, head_four));
        store.flush().expect("final flush");
        assert!(
            !store.directory_needs_sync.load(Ordering::Acquire),
            "flush after post-rotation archive creation must clear directory_needs_sync"
        );

        store.close().expect("close");
    }

    #[test]
    fn persist_segment_creates_new_archive_exclusively() {
        let directory = TestDirectory::new("persist-exclusive");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let store = WritableRepository::open(&directory.path).expect("reopen");
        let next_archive = directory.path.join("data00001a.tar");
        std::fs::write(&next_archive, b"occupied").expect("plant archive");

        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        writer.write_string("hello").expect("write string");
        writer
            .finish()
            .err()
            .expect("persist_segment must refuse occupied archive path");
        assert_eq!(
            std::fs::read(&next_archive).expect("read planted"),
            b"occupied"
        );
    }

    #[cfg(unix)]
    #[test]
    fn close_archive_writer_refuses_symlink_before_metadata_preservation() {
        use crate::writer::repository_lock::RepositoryLock;
        use crate::writer::store_writer::repository::WritableRepository;
        use crate::writer::store_writer::test_support::{
            data_identifier, generation, open_prepared_store,
        };
        use crate::writer::tar_writer::TarArchiveWriter;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        let directory = TestDirectory::new("close-archive-symlink");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        std::fs::set_permissions(
            directory.path.join("data00000a.tar"),
            std::fs::Permissions::from_mode(0o640),
        )
        .expect("set source archive permissions");

        let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
        let store = open_prepared_store(&directory.path, Arc::clone(&lock));

        let archive_path = directory.path.join("data00001a.tar");
        let mut tar_writer = TarArchiveWriter::new_exclusive(&directory.path, "data00001a.tar");
        tar_writer
            .write_segment(
                data_identifier(1),
                &[0u8; 64],
                generation(0, 0, false),
                &[],
                &[],
            )
            .expect("write segment");

        std::fs::remove_file(&archive_path).expect("unlink created archive");
        let victim = directory.path.join("victim.tar");
        std::fs::write(&victim, b"victim").expect("create victim");
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600))
            .expect("set victim permissions");
        std::os::unix::fs::symlink(&victim, &archive_path).expect("plant symlink");

        store
            .close_archive_writer(tar_writer)
            .expect_err("close_archive_writer must refuse symlinked archive path");

        let victim_mode = std::fs::symlink_metadata(&victim)
            .expect("victim metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            victim_mode, 0o600,
            "symlink target permissions must remain untouched"
        );
    }
}

#[cfg(test)]
#[path = "writes_tests.rs"]
mod writes_tests;
