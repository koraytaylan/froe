//! The `gc.log` entry a compaction leaves behind, in the form Oak writes
//! and reads. Maintenance appends one too, so this is not private to the
//! compactor.

use super::{GarbageCollectionGeneration, RecordIdentifier, Result};

/// Oak's seven-field `gc.log` line for one completed compaction cycle:
/// `repoSize,reclaimedSize,timestamp,generation,fullGeneration,nodes,root`.
///
/// Built separately from the append so a caller can hold the exact bytes it
/// wrote and prove afterwards that the file grew by those and nothing else.
/// The timestamp makes the line unreproducible, which is why proving it after
/// the fact means remembering it rather than recomputing it.
pub(crate) fn garbage_collection_log_entry(
    repository_size: u64,
    reclaimed_size: u64,
    generation: GarbageCollectionGeneration,
    compacted_nodes: u64,
    root: RecordIdentifier,
) -> String {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    format!(
        "{repository_size},{reclaimed_size},{timestamp},{},{},{compacted_nodes},{}:{}\n",
        generation.generation, generation.full_generation, root.segment, root.record_number as i32,
    )
}

/// Appends one already-built entry to `gc.log`, durably, rejecting symlinks
/// and separating an existing unterminated line with `\n`.
pub(crate) fn append_garbage_collection_log_entry(
    directory: &std::path::Path,
    line: &str,
) -> Result<()> {
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};

    let mut options = std::fs::OpenOptions::new();
    options.read(true).create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let path = directory.join("gc.log");
    let mut file = options.open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() {
        return Err(crate::error::Error::InvalidFormat {
            details: format!("{} is not a regular file", path.display()),
        });
    }
    let mut needs_newline = false;
    if metadata.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        needs_newline = last[0] != b'\n';
    }
    if needs_newline {
        let mut combined = Vec::with_capacity(1 + line.len());
        combined.push(b'\n');
        combined.extend_from_slice(line.as_bytes());
        file.write_all(&combined)?;
    } else {
        file.write_all(line.as_bytes())?;
    }
    file.sync_data()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::append_garbage_collection_log_entry;
    use std::path::PathBuf;

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-gclog-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn append_prepends_newline_when_existing_gc_log_lacks_trailing_newline() {
        let directory = TestDirectory::new("missing-newline");
        let gc_log = directory.path.join("gc.log");
        std::fs::write(&gc_log, "100,20,1,1,1,5,abc:0").expect("seed gc.log without newline");

        append_garbage_collection_log_entry(&directory.path, "200,30,2,2,2,6,def:1\n")
            .expect("append second entry");

        let content = std::fs::read_to_string(&gc_log).expect("read gc.log");
        assert_eq!(content, "100,20,1,1,1,5,abc:0\n200,30,2,2,2,6,def:1\n");
    }

    #[cfg(unix)]
    #[test]
    fn append_rejects_symlinked_gc_log() {
        let directory = TestDirectory::new("symlink-gc-log");
        let target = directory.path.join("victim.txt");
        std::fs::write(&target, "untouched").expect("seed victim");
        std::os::unix::fs::symlink(&target, directory.path.join("gc.log"))
            .expect("create gc.log symlink");

        assert!(
            append_garbage_collection_log_entry(&directory.path, "entry\n").is_err(),
            "symlinked gc.log must be rejected"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("read victim"),
            "untouched"
        );
    }
}
