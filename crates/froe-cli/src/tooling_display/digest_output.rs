//! Guard the input used to judge a digest, including aliases of that input.

use super::DigestSummary;
use std::fs::File;
use std::io;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Publication {
    Replace,
    CreateOnly,
}

pub(super) fn publication_for_head(
    repository: &froe::Repository,
    flags: &crate::command_line::DigestHeadFlags,
) -> froe::Result<Publication> {
    let selected = repository.head_record_identifier();
    if let Some(expected) = flags.expect_head
        && expected != selected
    {
        return Err(froe::Error::InvalidFormat {
            details: format!("--expect-head required {expected}, but digest selected {selected}"),
        });
    }
    if flags.strict && !repository.has_complete_journal_tip() {
        return Err(froe::Error::InvalidFormat {
            details: if repository.head_requires_confirmation() {
                "--strict digest refused a fallback journal head"
            } else {
                "--strict digest requires a complete journal tip"
            }
            .into(),
        });
    }
    if !crate::mutation::source_head_policy(flags.allow_older_head).permits_replacement(repository)
    {
        return Ok(Publication::CreateOnly);
    }
    Ok(Publication::Replace)
}

fn older_head_replacement_error(output: &Path) -> froe::Error {
    froe::Error::InvalidFormat {
        details: format!(
            "refusing to replace {} from an older head or incomplete journal tip. Pass --allow-older-head to accept this revision",
            output.display()
        ),
    }
}

#[cfg(unix)]
fn same_file(baseline: &File, output: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let source = baseline.metadata()?;
    let target = output.metadata()?;
    Ok((source.dev(), source.ino()) == (target.dev(), target.ino()))
}

#[cfg(windows)]
fn same_file(baseline: &File, output: &Path) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle throughout the call and info is
        // writable storage for exactly the structure the API fills.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    Ok(identity(baseline)? == identity(&File::open(output)?)?)
}

#[cfg(not(any(unix, windows)))]
fn same_file(_baseline: &File, output: &Path) -> io::Result<bool> {
    output.metadata()?;
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "cannot verify file identity on this platform; choose a fresh digest output path",
    ))
}

pub(super) fn protect_baseline(baseline: &File, output: &Path) -> froe::Result<()> {
    match same_file(baseline, output) {
        Ok(true) => Err(froe::Error::InvalidFormat {
            details: "--output and --baseline name the same file; choose a separate digest output"
                .to_owned(),
        }),
        Ok(false) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

use std::io::Write as _;

struct TempFileGuard {
    path: std::path::PathBuf,
    armed: bool,
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(super) fn validate_digest_output_path(
    repository_path: &Path,
    output_path: &Path,
) -> froe::Result<()> {
    froe::tooling::output_directory::refuse_output_inside_repository(repository_path, output_path)?;
    if output_path.file_name().is_none() {
        return Err(froe::Error::InvalidFormat {
            details: format!(
                "output file {} must include a file name",
                output_path.display()
            ),
        });
    }
    match std::fs::symlink_metadata(output_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(froe::Error::InvalidFormat {
                    details: format!(
                        "output file {} is a symlink; refusing to follow or replace it",
                        output_path.display()
                    ),
                });
            }
            if metadata.is_dir() {
                return Err(froe::Error::InvalidFormat {
                    details: format!("output file {} is a directory", output_path.display()),
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(froe::Error::InputOutput(error)),
    }
    Ok(())
}

fn create_digest_temp_file(output_path: &Path) -> froe::Result<(std::fs::File, TempFileGuard)> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = match output_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let file_name = output_path
        .file_name()
        .ok_or_else(|| froe::Error::InvalidFormat {
            details: format!(
                "output file {} must include a file name",
                output_path.display()
            ),
        })?;
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".{}.{sequence}.tmp", std::process::id()));
    let temp_path = parent.join(temp_name);

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&temp_path)?;
    Ok((
        file,
        TempFileGuard {
            path: temp_path,
            armed: true,
        },
    ))
}

pub(super) fn write_digest_via_temp<T>(
    repository_path: &Path,
    output_path: &Path,
    baseline: Option<&File>,
    publication: Publication,
    write: impl FnOnce(&mut std::fs::File) -> froe::Result<(DigestSummary, T)>,
) -> froe::Result<(DigestSummary, T)> {
    validate_digest_output_path(repository_path, output_path)?;
    if let Some(source) = baseline {
        protect_baseline(source, output_path)?;
    }
    if publication == Publication::CreateOnly && output_path.try_exists()? {
        return Err(older_head_replacement_error(output_path));
    }
    let (mut file, mut guard) = create_digest_temp_file(output_path)?;
    let value = write(&mut file)?;
    file.flush()?;
    drop(file);
    if let Some(source) = baseline {
        protect_baseline(source, output_path)?;
    }
    // A complete rendering may still have failed its internal checks.
    // Keep the diagnostic bytes only at a fresh name, even if another
    // process creates the destination while we are rendering.
    if publication == Publication::Replace && value.0.is_clean() {
        validate_digest_output_path(repository_path, output_path)?;
        std::fs::rename(&guard.path, output_path)?;
        guard.armed = false;
    } else if let Err(error) = std::fs::hard_link(&guard.path, output_path) {
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
        if value.0.is_clean() {
            return Err(older_head_replacement_error(output_path));
        }
        eprintln!(
            "froe: digest consistency checks failed. Preserved {}. Use a fresh --output path to save this diagnostic digest.",
            crate::output::sanitize_terminal_path(output_path)
        );
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::{Publication, write_digest_via_temp};
    use std::io::Write as _;

    #[test]
    fn fallback_publication_preserves_a_destination_created_during_rendering() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("store");
        std::fs::create_dir(&store).unwrap();
        let output = directory.path().join("digest");
        let result =
            write_digest_via_temp(&store, &output, None, Publication::CreateOnly, |file| {
                std::fs::write(&output, b"concurrent result")?;
                file.write_all(b"fallback result")?;
                Ok((super::DigestSummary::default(), ()))
            });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("--allow-older-head")
        );
        assert_eq!(std::fs::read(output).unwrap(), b"concurrent result");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
