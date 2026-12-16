//! One optional, atomically published proof that a validated pair of tables
//! also represents another head. Only an empty export diff issues the proof.

use super::{
    Path, ValidatedBase, create_export_output, replace_export_output, temporary_output_name,
};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;

pub(super) const NAME: &str = ".froe-parquet-equivalent-head";
const MAGIC: &[u8] = b"froe parquet equivalent head v1\n";
const MAX_BYTES: usize = 128 * 1024;

/// Read the identity from the descriptor that supplies the footer and rows.
/// Both replacement and in-place edits invalidate the comparison.
#[cfg(unix)]
pub(super) fn file_identity(_: &File, metadata: &Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    (metadata.ino() != 0).then(|| {
        format!(
            "unix {} {} {} {} {} {} {}",
            metadata.dev(),
            metadata.ino(),
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )
    })
}

#[cfg(windows)]
pub(super) fn file_identity(file: &File, metadata: &Metadata) -> Option<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_ID_INFO, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
    };

    let mut id = FILE_ID_INFO::default();
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: the borrowed handle stays open and each class is paired with
    // its documented, correctly sized output structure.
    unsafe {
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) == 0
            || GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_mut(&mut basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) == 0
        {
            return None;
        }
    }
    (id.FileId.Identifier != [0; 16]).then(|| {
        format!(
            "windows {} {} {} {} {}",
            id.VolumeSerialNumber,
            u128::from_le_bytes(id.FileId.Identifier),
            metadata.len(),
            basic.LastWriteTime,
            basic.ChangeTime
        )
    })
}

#[cfg(not(any(unix, windows)))]
pub(super) fn file_identity(_: &File, _: &Metadata) -> Option<String> {
    None
}

#[derive(PartialEq, Eq)]
enum Entry {
    Missing,
    Record(Vec<u8>),
    Unavailable,
}

/// Foreign entries, unreadable caches and torn records are all misses.
/// Never open a device or block on a FIFO in this optional path.
fn read_entry(path: &Path) -> Entry {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Entry::Missing,
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_BYTES as u64 => {}
        _ => return Entry::Unavailable,
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let Ok(file) = options.open(path) else {
        return Entry::Unavailable;
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Entry::Unavailable;
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_BYTES
    {
        return Entry::Unavailable;
    }
    let Some((checksum, payload)) = bytes
        .strip_prefix(MAGIC)
        .and_then(|rest| rest.split_at_checked(4))
    else {
        return Entry::Unavailable;
    };
    if checksum != froe::checksum::crc32(payload).to_le_bytes() {
        return Entry::Unavailable;
    }
    Entry::Record(bytes)
}

pub(super) struct EquivalentHead {
    path: PathBuf,
    expected: Vec<u8>,
    previous: Entry,
}

impl EquivalentHead {
    pub(super) fn inspect(directory: &Path, validated: &ValidatedBase, head: &str) -> Self {
        let path = directory.join(NAME);
        let mut expected = Vec::new();
        let mut previous = Entry::Unavailable;
        if let Some((nodes, properties)) = &validated.identities {
            // The preceding fields have fixed grammars. The path, which may
            // contain arbitrary Unicode and newlines, occupies the entire tail.
            let stamp = &validated.provenance;
            let payload = format!(
                "{nodes}\n{properties}\n{}\n{head}\n{:?}\n{}",
                stamp.revision(),
                stamp.depth_limit(),
                stamp.root_path()
            );
            if MAGIC.len() + 4 + payload.len() <= MAX_BYTES {
                expected.extend_from_slice(MAGIC);
                expected
                    .extend_from_slice(&froe::checksum::crc32(payload.as_bytes()).to_le_bytes());
                expected.extend_from_slice(payload.as_bytes());
                previous = read_entry(&path);
            }
        }
        Self {
            path,
            expected,
            previous,
        }
    }

    pub(super) fn matches(&self) -> bool {
        matches!(&self.previous, Entry::Record(bytes) if bytes == &self.expected)
    }

    /// Publication is best effort. An unavailable cache must never turn a
    /// successfully verified export into an error. The caller holds the
    /// export lock from inspection through publication.
    pub(super) fn remember(&self, repository: &Path) {
        if self.previous == Entry::Unavailable {
            return;
        }
        let temporary = self.path.with_file_name(temporary_output_name(NAME));
        let Ok(mut file) = create_export_output(repository, &temporary) else {
            return;
        };
        let written = file.write_all(&self.expected).is_ok();
        if written && self.previous == Entry::Missing && file.sync_all().is_ok() {
            drop(file);
            // No-clobber publication even if a foreign entry appeared during the diff.
            if fs::hard_link(&temporary, &self.path).is_ok() {
                let _ = crate::output_file::sync_parent_directory(&self.path);
            }
        } else {
            drop(file);
            if written
                && matches!(&self.previous, Entry::Record(_))
                && read_entry(&self.path) == self.previous
                && replace_export_output(&temporary, &self.path).is_ok()
            {
                return;
            }
        }
        let _ = fs::remove_file(temporary);
    }
}
