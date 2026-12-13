//! Where a command may write a directory, and where it may not.
//!
//! One rule, shared: an output directory must not be inside the repository.
//! A stray entry in a segment store is a surprise the next administrator has
//! to investigate, and the open path would have to decide whether it is
//! damage.
//!
//! It lives here rather than in `froe-export`, where it was written, because
//! `froe index dump` needs the same rule and `froe-export` depends on
//! `froe` — a call the other way is a cycle cargo refuses.
//!
//! The file-case rule in `froe_export::output_file::create_export_output`
//! deliberately stays where it is. It canonicalizes the *parent* only and
//! names a file rather than a directory, and each form has its own landed
//! test; the duplication is recorded at both sites rather than resolved by
//! forcing one shape onto both.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};

fn push_normalized_component(target: &mut PathBuf, component: Component<'_>) {
    match component {
        Component::Prefix(prefix) => target.push(prefix.as_os_str()),
        Component::RootDir => target.push(Component::RootDir.as_os_str()),
        Component::CurDir => {}
        Component::ParentDir => {
            if matches!(target.components().next_back(), Some(Component::Normal(_))) {
                target.pop();
            }
        }
        Component::Normal(part) => target.push(part),
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        push_normalized_component(&mut normalized, component);
    }
    normalized
}

fn missing_ancestor_error(directory: &Path) -> Error {
    std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!(
            "cannot locate an existing ancestor for output directory {}",
            directory.display()
        ),
    )
    .into()
}

/// Refuses `directory` when it resolves inside `repository_path`.
///
/// Creates nothing: the caller decides whether the directory should exist
/// and makes it. An already existing directory outside the repository is
/// fine — `froe export` and its refresh both depend on that.
///
/// The directory may not exist yet, and only existing paths canonicalize, so
/// the check first resolves relative paths and normalizes `.`/`..` lexically,
/// then canonicalizes the deepest existing ancestor before re-attaching the
/// non-existent suffix. That stops both `nonexistent/../repo` traversal and
/// symlinks on the way in from smuggling the target into the repository.
pub fn refuse_output_inside_repository(repository_path: &Path, directory: &Path) -> Result<()> {
    let repository_directory = std::fs::canonicalize(repository_path)?;
    let absolute = if directory.is_relative() {
        std::env::current_dir()?.join(directory)
    } else {
        directory.to_path_buf()
    };
    let normalized = normalize_lexical(&absolute);

    let mut existing_ancestor = normalized.as_path();
    let mut suffix: Vec<&OsStr> = Vec::new();
    while !existing_ancestor.exists() {
        let Some(file_name) = existing_ancestor.file_name() else {
            return Err(missing_ancestor_error(directory));
        };
        let Some(parent) = existing_ancestor.parent() else {
            return Err(missing_ancestor_error(directory));
        };
        if parent == existing_ancestor {
            return Err(missing_ancestor_error(directory));
        }
        suffix.push(file_name);
        existing_ancestor = parent;
    }

    let mut resolved = std::fs::canonicalize(existing_ancestor)?;
    for segment in suffix.into_iter().rev() {
        for component in Path::new(segment).components() {
            push_normalized_component(&mut resolved, component);
        }
    }

    if resolved.starts_with(&repository_directory) {
        return Err(Error::InvalidFormat {
            details: format!(
                "output directory {} is inside the repository directory; a stray entry \
                 there could be mistaken for damage at the next open",
                directory.display()
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::refuse_output_inside_repository;

    struct TestDirectory {
        path: std::path::PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-output-dir-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test root");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn refuses_parent_traversal_through_nonexistent_sibling_into_repository() {
        let temp = TestDirectory::new("traversal");
        let repo = temp.path.join("repo");
        std::fs::create_dir(&repo).expect("create repo");

        let traversal = temp
            .path
            .join("nonexistent")
            .join("..")
            .join("repo")
            .join("out");
        let error = refuse_output_inside_repository(&repo, &traversal)
            .expect_err(".. traversal into repository must be refused");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn accepts_normal_sibling_under_nonexistent_directory() {
        let temp = TestDirectory::new("sibling");
        let repo = temp.path.join("repo");
        std::fs::create_dir(&repo).expect("create repo");

        let sibling = temp.path.join("nonexistent").join("out");
        refuse_output_inside_repository(&repo, &sibling)
            .expect("normal sibling outside repository should be accepted");
    }
}
