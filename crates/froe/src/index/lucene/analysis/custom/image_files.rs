//! `java.io.File.exists()` as the Sling process of the pinned image answers
//! it, for the names `MappingCharFilterFactory` asks about.
//!
//! `inform` reads `mapping` whole when `new File(mapping).exists()`, and
//! split at commas otherwise. [`file_exists`] applies Java's normalisation
//! (no NUL; repeated and trailing `/` removed) and then walks the image's
//! file system as the kernel does, through [`super::image::exists`]: the
//! working directory `/opt/sling` for a relative name, `.`, `..`, symbolic
//! links and search permission for uid 999 with groups 999. Only the JDK
//! and the bundles are the image's to answer for; a walk that reaches any
//! other path, the deployment's file system, is refused
//! (`data/image/README.md`).

use super::image::{ContainerDependent, exists};

/// A walk that reached the deployment's file system rather than a tree the
/// image ships.
#[derive(Debug)]
pub(crate) struct HostDependent(pub(crate) String);

/// `new File(name).exists()` in the image's Sling process.
pub(crate) fn file_exists(name: &[u16]) -> Result<bool, HostDependent> {
    if name.contains(&0) {
        return Ok(false);
    }
    // `sun.jnu.encoding` is UTF-8; an unpaired surrogate becomes `?`, as
    // the JDK's encoder replaces it.
    let text: String = char::decode_utf16(name.iter().copied())
        .map(|decoded| decoded.unwrap_or('?'))
        .collect();
    let normalized = normalize(&text);
    if normalized.is_empty() {
        return Ok(false);
    }
    exists(&normalized).map_err(|ContainerDependent(path)| HostDependent(path))
}

/// `UnixFileSystem.normalize`: repeated `/` collapsed, a trailing `/`
/// removed (but not from `/` itself).
fn normalize(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut previous_slash = false;
    for character in path.chars() {
        if character == '/' && previous_slash {
            continue;
        }
        previous_slash = character == '/';
        out.push(character);
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}
