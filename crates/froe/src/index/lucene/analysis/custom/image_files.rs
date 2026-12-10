//! `new java.io.File(name).exists()` as `MappingCharFilterFactory` asks it
//! of the Sling process (its `mapping` argument names files), answered from
//! the image's recorded file system (`custom::image`).
//!
//! The name is a Java string: it is encoded to the file system with
//! `sun.jnu.encoding` (UTF-8, an unpaired surrogate becoming `?`), a NUL
//! makes the path invalid, and `java.io.File` normalises the separators
//! (`crate::java::net::normalize_file_path`). Spec:
//! `docs/clean-room/spec-java-net-uri-url.md` §6. Written clean-room; no
//! JDK or prior-port source consulted.

use super::image::{ContainerDependent, exists};
use crate::java::net::normalize_file_path;

/// A name whose answer is the deployment's file system's rather than the
/// image's: the path the walk reached.
#[derive(Debug)]
pub(crate) struct HostDependent(pub(crate) String);

/// Whether `new File(name).exists()` is true for the UTF-16 `name`.
pub(crate) fn file_exists(name: &[u16]) -> Result<bool, HostDependent> {
    if name.contains(&0) {
        return Ok(false);
    }
    let normalized = normalize_file_path(name);
    if normalized.is_empty() {
        return Ok(false);
    }
    let path: String = char::decode_utf16(normalized.iter().copied())
        .map(|decoded| decoded.unwrap_or('?'))
        .collect();
    exists(&path).map_err(|ContainerDependent(path)| HostDependent(path))
}
