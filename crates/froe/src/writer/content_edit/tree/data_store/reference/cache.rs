//! Successful content reads in one consistency check. Record names are
//! bounded hex strings, independent of any length suffix on the reference.

use super::{Metadata, Record, Result, invalid};
use crate::cache::{BoundedCache, CacheWeight};
use std::cell::RefCell;
use std::os::unix::fs::MetadataExt as _;
use std::sync::Arc;

const BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Include inode change time so an in-place write that restores the
/// original modification time still causes another read.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

impl CacheWeight for Stamp {
    fn cache_weight(&self) -> usize {
        size_of::<Self>()
    }
}

pub(super) struct VerifiedRecords(RefCell<BoundedCache<Arc<[u8]>, Stamp>>);

impl VerifiedRecords {
    pub(super) fn new() -> Self {
        Self(RefCell::new(BoundedCache::new(BUDGET_BYTES)))
    }

    pub(super) fn verify(&self, record: &mut Record<'_>) -> Result<()> {
        let key = record.name.as_bytes();
        let stamp = Stamp::from(&record.metadata);
        if self.0.borrow().get(key) == Some(stamp) {
            return Ok(());
        }
        record.verify(None)?;
        let after = record
            .file
            .metadata()
            .map_err(|error| super::super::with_path(&record.path, &error))?;
        if Stamp::from(&after) != stamp {
            return Err(invalid(&format!(
                "{} changed during verification",
                record.path.display()
            )));
        }
        self.0.borrow_mut().insert_shared(key.into(), stamp);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{DataStore, DataStoreOptions, record_path};
    use super::super::CONTENT_READS;
    use crate::progress::DiscardedProgress;
    use crate::tooling::check::{BinaryCheck, check_consistency_with_data_store};
    use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
    use crate::writer::content_edit::operation_tests::Scratch;
    use std::fs;
    use std::path::{Path, PathBuf};

    const SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const LEGACY: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";

    fn write_record(directory: &Path, name: &str) -> PathBuf {
        let path = record_path(directory, name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"abc").unwrap();
        path
    }

    #[test]
    fn each_check_reads_shared_records_once_across_paths_and_length_forms() {
        let scratch = Scratch::new("check-shared-records");
        let data = scratch.0.join("data");
        let store = scratch.0.join("store");
        write_record(&data, SHA256);
        write_record(&data, LEGACY);
        let node = |suffix: &str| {
            Node::typed("nt:unstructured").external(
                "data",
                &[&format!("{SHA256}{suffix}"), &format!("{LEGACY}{suffix}")],
                true,
            )
        };
        disk_store(
            &store,
            &standard_types(),
            vec![("a", node("")), ("b", node("#3"))],
        );
        CONTENT_READS.set(0);
        for run in 1..=2 {
            let (report, _) = check_consistency_with_data_store(
                &store,
                &["/a".to_owned(), "/b".to_owned()],
                BinaryCheck::RecordsOnly,
                1,
                Some(&data),
                &mut DiscardedProgress,
            )
            .unwrap();
            assert!(report.jointly_verified_revision().is_some(), "{report:?}");
            assert_eq!(CONTENT_READS.get(), run * 2);
        }
    }

    #[test]
    fn hits_still_validate_lengths_and_same_size_changes_are_rechecked() {
        let scratch = Scratch::new("check-changed-record");
        let path = write_record(&scratch.0, SHA256);
        let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
        let verify = store.reference_checker();
        CONTENT_READS.set(0);
        verify(SHA256).unwrap();
        for length in ["4", "", "bad"] {
            assert!(verify(&format!("{SHA256}#{length}")).is_err());
        }
        assert_eq!(CONTENT_READS.get(), 1);

        // Force distinct times even on filesystems with a coarse clock.
        fs::write(&path, b"bad").unwrap();
        fs::File::open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        for _ in 0..2 {
            assert!(verify(SHA256).unwrap_err().to_string().contains("digest"));
        }
        assert_eq!(CONTENT_READS.get(), 3, "failures must be retried");
        fs::write(&path, b"abc").unwrap();
        verify(SHA256).unwrap();
    }

    #[test]
    fn replacing_a_verified_file_or_linking_to_it_cannot_reuse_the_read() {
        let scratch = Scratch::new("check-replaced-record");
        let path = write_record(&scratch.0, SHA256);
        let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
        let verify = store.reference_checker();
        verify(SHA256).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let original = scratch.0.join("original");
        fs::rename(&path, &original).unwrap();
        std::os::unix::fs::symlink(&original, &path).unwrap();
        assert!(verify(SHA256).is_err());
        fs::remove_file(&path).unwrap();
        assert!(verify(SHA256).is_err());
        fs::write(&path, b"bad").unwrap();
        fs::File::open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(verify(SHA256).unwrap_err().to_string().contains("digest"));
    }
}
