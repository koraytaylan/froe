//! Publication of single-file exports at a previously absent path.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{
    already_exists, create_export_output, output_error, path_still_names, sync_parent_directory,
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A private sibling of the requested output, removed on drop if it still
/// names the file we created. Process death may leave a hidden temporary.
/// No sweep is safe here because other exports can run in the same directory.
pub struct StagedExport {
    pub(crate) path: PathBuf,
    target: PathBuf,
    guard: Option<File>,
}

impl StagedExport {
    /// Starts an export with the same safeguards as [`create_export_output`].
    /// Checks the target now for fast failure and again atomically at publication.
    pub fn create(repository: &Path, target: &Path) -> froe::Result<Self> {
        match fs::symlink_metadata(target) {
            Ok(_) => return Err(already_exists(target)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = target.with_file_name(format!(
            ".froe-export-{}-{stamp}-{serial}.tmp",
            std::process::id()
        ));
        if path == target {
            return Err(already_exists(target));
        }
        let guard = create_export_output(repository, &path)?;
        Ok(Self {
            path,
            target: target.to_owned(),
            guard: Some(guard),
        })
    }

    /// The freshly created file. Flush any buffered writer before publication.
    ///
    /// # Panics
    ///
    /// Panics only if the internal guard has already been released. Both
    /// operations that release it consume the stage, so callers cannot do this.
    #[must_use]
    pub fn file(&self) -> &File {
        self.guard.as_ref().expect("guard held until cleanup")
    }

    /// Syncs the completed file and atomically creates the requested name.
    /// A filesystem without hard links fails closed. Once linked, the target
    /// survives even an error syncing its directory.
    pub fn publish(mut self) -> froe::Result<()> {
        self.file().sync_all()?;
        self.verify(&self.path)?;
        // Unlike rename, a hard link cannot replace a concurrent creator.
        fs::hard_link(&self.path, &self.target)
            .map_err(|error| output_error(&self.target, error))?;
        self.verify(&self.target)?;
        self.cleanup();
        sync_parent_directory(&self.target)
    }

    fn verify(&self, path: &Path) -> froe::Result<()> {
        if !path_still_names(path, self.file()) {
            return Err(froe::Error::InvalidFormat {
                details: format!(
                    "output file {} was replaced during the export",
                    path.display()
                ),
            });
        }
        Ok(())
    }

    fn cleanup(&mut self) {
        if let Some(guard) = self.guard.take() {
            let still_ours = path_still_names(&self.path, &guard);
            // Windows denies delete-sharing while the guard is held.
            drop(guard);
            if still_ours {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

impl Drop for StagedExport {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::{StagedExport, fs};
    use std::io::Write;
    use std::path::PathBuf;

    fn directory(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("froe-stage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).expect("create");
        root
    }

    #[test]
    fn publication_is_complete_private_and_absent_only() {
        let root = directory("publish");
        let target = root.join("nodes.jsonl");
        let repo = root.join("repo");
        assert!(StagedExport::create(&repo, &repo.join("bad")).is_err());
        let first = StagedExport::create(&repo, &target).expect("first writer");
        let second = StagedExport::create(&repo, &target).expect("second writer");
        first.file().write_all(b"complete").expect("write");
        second.file().write_all(b"competitor").expect("write");
        assert!(!target.exists());
        first.publish().expect("publish");
        assert!(
            second
                .publish()
                .expect_err("occupied")
                .to_string()
                .contains("already exists")
        );
        assert_eq!(fs::read(&target).expect("read"), b"complete");
        assert_eq!(fs::read_dir(&root).expect("entries").count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&target)
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
        fs::remove_dir_all(root).expect("cleanup");
    }

    #[cfg(unix)]
    #[test]
    fn publication_rejects_a_symlink_even_to_our_own_file() {
        let root = directory("symlink");
        let target = root.join("nodes.jsonl");
        let stage = StagedExport::create(&root.join("repo"), &target).expect("stage");
        let path = stage.path.clone();
        let moved = root.join("moved");
        fs::rename(&path, &moved).expect("move");
        std::os::unix::fs::symlink(&moved, &path).expect("symlink");
        assert!(stage.publish().is_err());
        assert!(!target.exists());
        assert!(
            path.is_symlink(),
            "cleanup must leave the replacement alone"
        );
        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn interrupted_export_leaves_only_a_temporary_and_can_retry() {
        const CHILD: &str = "FROE_TEST_INTERRUPTED_EXPORT_DIR";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let stage =
                StagedExport::create(&root.join("repo"), &root.join("nodes.jsonl")).expect("stage");
            stage.file().write_all(b"partial").expect("write");
            // Skip destructors as a killed exporter would.
            std::process::exit(42);
        }
        let root = directory("interrupt");
        let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .arg("interrupted_export_leaves_only_a_temporary_and_can_retry")
            .env(CHILD, &root)
            .status()
            .expect("run child");
        assert_eq!(status.code(), Some(42));
        let target = root.join("nodes.jsonl");
        assert!(!target.exists());
        let leftover = fs::read_dir(&root)
            .expect("entries")
            .map(|entry| entry.expect("entry").path())
            .find(|path| path.is_file())
            .expect("leftover");
        assert_eq!(fs::read(&leftover).expect("partial"), b"partial");
        let retry = StagedExport::create(&root.join("repo"), &target).expect("retry");
        retry.file().write_all(b"complete").expect("write");
        retry.publish().expect("publish");
        assert_eq!(fs::read(&target).expect("read"), b"complete");
        assert!(
            leftover.exists(),
            "a retry must not sweep other writers' stages"
        );
        fs::remove_dir_all(root).expect("cleanup");
    }
}
