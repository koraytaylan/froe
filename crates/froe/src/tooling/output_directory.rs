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

use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};

/// Caps recursive `read_link` expansion for dangling symlinks, matching
/// POSIX `SYMLOOP_MAX` / Linux `MAXSYMLINKS` so cyclic dangling targets fail
/// cleanly instead of recursing until stack overflow.
const MAX_SYMLINK_HOPS: usize = 40;

fn inside_repository_error(directory: &Path) -> Error {
    Error::InvalidFormat {
        details: format!(
            "output directory {} is inside the repository directory; a stray entry \
             there could be mistaken for damage at the next open",
            directory.display()
        ),
    }
}

fn canonicalize_if_exists(path: &mut PathBuf) -> Result<()> {
    match std::fs::symlink_metadata(&*path) {
        Ok(_) => {
            *path = std::fs::canonicalize(&*path)?;
            Ok(())
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn resolve_dangling_symlink(
    symlink_path: &Path,
    repository_directory: &Path,
    display_directory: &Path,
    symlink_hops: usize,
) -> Result<PathBuf> {
    if symlink_hops >= MAX_SYMLINK_HOPS {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "too many levels of symbolic links while resolving {}",
                display_directory.display()
            ),
        )
        .into());
    }
    let target = std::fs::read_link(symlink_path)?;
    let base = if target.is_absolute() {
        PathBuf::new()
    } else {
        let mut parent = symlink_path.to_path_buf();
        parent.pop();
        parent
    };
    resolve_components(
        base,
        &target,
        repository_directory,
        display_directory,
        symlink_hops + 1,
    )
}

fn resolve_segment(
    resolved: &mut PathBuf,
    repository_directory: &Path,
    display_directory: &Path,
    symlink_hops: usize,
) -> Result<()> {
    match std::fs::symlink_metadata(&*resolved) {
        Ok(metadata) => match std::fs::canonicalize(&*resolved) {
            Ok(canonical) => {
                *resolved = canonical;
                Ok(())
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && metadata.file_type().is_symlink() =>
            {
                *resolved = resolve_dangling_symlink(
                    resolved,
                    repository_directory,
                    display_directory,
                    symlink_hops,
                )?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        },
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            // `create_dir_all` creates each missing intermediate directory before
            // later `..` segments can leave it, so any non-existent segment inside
            // the repository would leave a stray directory in the store.
            if resolved.starts_with(repository_directory) {
                return Err(inside_repository_error(display_directory));
            }
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn resolve_components(
    mut resolved: PathBuf,
    path: &Path,
    repository_directory: &Path,
    display_directory: &Path,
    symlink_hops: usize,
) -> Result<PathBuf> {
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            Component::RootDir => {
                resolved.push(Component::RootDir.as_os_str());
                canonicalize_if_exists(&mut resolved)?;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    resolved.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    resolved.pop();
                    canonicalize_if_exists(&mut resolved)?;
                }
            }
            Component::Normal(segment) => {
                resolved.push(segment);
                resolve_segment(
                    &mut resolved,
                    repository_directory,
                    display_directory,
                    symlink_hops,
                )?;
            }
        }
    }
    Ok(resolved)
}

/// Refuses `directory` when it resolves inside `repository_path`.
///
/// Creates nothing: the caller decides whether the directory should exist
/// and makes it. An already existing directory outside the repository is
/// fine — `froe export` and its refresh both depend on that.
///
/// Components are resolved left-to-right so every existing symlink is
/// canonicalized before any following `..` can pop it, dangling symlinks
/// are expanded via `read_link` (up to 40 hops), and any
/// non-existent segment that would be created inside the repository is
/// refused immediately even if a trailing `..` leaves the repository again.
pub fn refuse_output_inside_repository(repository_path: &Path, directory: &Path) -> Result<()> {
    let repository_directory = std::fs::canonicalize(repository_path)?;
    let initial = if directory.is_relative() {
        std::fs::canonicalize(std::env::current_dir()?)?
    } else {
        PathBuf::new()
    };
    let resolved = resolve_components(initial, directory, &repository_directory, directory, 0)?;

    if resolved.starts_with(&repository_directory) {
        return Err(inside_repository_error(directory));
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

    #[cfg(unix)]
    #[test]
    fn refuses_parent_traversal_through_symlink_into_repository() {
        let temp = TestDirectory::new("symlink-traversal");
        let repo = temp.path.join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(&sub).expect("create repo/sub");

        let link = temp.path.join("link");
        std::os::unix::fs::symlink(&sub, &link).expect("create symlink to repo/sub");

        let traversal = link.join("..").join("out");
        let error = refuse_output_inside_repository(&repo, &traversal)
            .expect_err("symlink/../out into repository must be refused");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "unexpected error: {error:?}"
        );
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
    fn refuses_nonexistent_intermediate_directory_inside_repository() {
        let temp = TestDirectory::new("newdir-inside-repo");
        let repo = temp.path.join("repo");
        std::fs::create_dir(&repo).expect("create repo");

        let traversal = repo.join("newdir").join("..").join("outside");
        let error = refuse_output_inside_repository(&repo, &traversal)
            .expect_err("repo/newdir/../outside must be refused");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn accepts_parent_traversal_from_existing_repository_to_outside() {
        let temp = TestDirectory::new("repo-parent-outside");
        let repo = temp.path.join("repo");
        std::fs::create_dir(&repo).expect("create repo");

        let outside = repo.join("..").join("outside");
        refuse_output_inside_repository(&repo, &outside)
            .expect("repo/../outside should be accepted");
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

    #[cfg(unix)]
    #[test]
    fn refuses_dangling_symlink_chain_exceeding_hop_cap() {
        let temp = TestDirectory::new("dangling-hop-cap");
        let repo = temp.path.join("repo");
        std::fs::create_dir(&repo).expect("create repo");

        let mut previous = temp.path.join("missing-target");
        for index in 0..=super::MAX_SYMLINK_HOPS {
            let link = temp.path.join(format!("hop-{index}"));
            std::os::unix::fs::symlink(&previous, &link).expect("create chained symlink");
            previous = link;
        }

        let error = refuse_output_inside_repository(&repo, &previous)
            .expect_err("dangling symlink chain past hop cap must fail");
        assert!(
            matches!(error, crate::error::Error::InputOutput(_)),
            "unexpected error: {error:?}"
        );
    }
}
