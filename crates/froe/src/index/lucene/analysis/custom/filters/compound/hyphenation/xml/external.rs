//! The opening of the URL an external subset or entity's system identifier
//! expands to: `new URL(expanded).openConnection().getInputStream()`.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::{self, OpenFailure, Opened};
use super::super::super::super::collation;
use super::{Unsupported, XmlError, url};

/// `java.io.File`'s normalization of a Unix path: repeated slashes as one,
/// no trailing slash.
pub(super) fn normalize_file(path: &str) -> String {
    let mut out = String::new();
    for unit in path.chars() {
        if unit == '/' && out.ends_with('/') {
            continue;
        }
        out.push(unit);
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// An external entity's bytes as the image hands them out.
pub(super) struct ExternalBytes {
    /// The bytes; for a file, the carried ones.
    pub(super) bytes: Vec<u8>,
    /// Whether they are all of the entity, rather than the carried first
    /// bytes of a larger file.
    pub(super) complete: bool,
    /// `UTF8Reader`'s first eager failure past the carried bytes.
    pub(super) eager: Option<image::EagerFailure>,
    /// The `java.io.File` path, for the refusal at the carried bytes' end.
    pub(super) file: String,
}

/// Opening the external `what` (a subset or entity) at the expanded
/// `location` as `URL.openConnection().getInputStream()` does on the
/// image's file system ([`image::open_url_file`]): a directory reads as its
/// listing, a file as its bytes, and a failure is the
/// `FileNotFoundException`. Every other URL fails or is refused as
/// [`url::open`] says.
pub(super) fn open_external(location: &str, what: &str) -> Result<ExternalBytes, XmlError> {
    let decoded = match url::open(location)? {
        url::Target::File(decoded) => decoded,
        url::Target::Jrt(resource) => {
            return Ok(ExternalBytes {
                bytes: resource.bytes.to_vec(),
                complete: resource.bytes.len() == resource.size,
                eager: resource.eager,
                file: location.to_owned(),
            });
        }
    };
    if decoded.contains('\0') {
        return Err(XmlError::Handler(JavaException::new(
            "java.io.FileNotFoundException",
            "Invalid file path",
        )));
    }
    if decoded.is_empty() {
        // `new File("")` is neither a directory nor a file anyone can
        // open: `open("")` fails whatever the file system holds.
        return Err(XmlError::Handler(JavaException::new(
            "java.io.FileNotFoundException",
            " (No such file or directory)",
        )));
    }
    let file = normalize_file(&decoded);
    match image::open_url_file(&file) {
        Ok(Opened::File {
            bytes,
            complete,
            eager,
        }) => Ok(ExternalBytes {
            bytes: bytes.to_vec(),
            complete,
            eager,
            file,
        }),
        Ok(Opened::Directory(names)) => Ok(ExternalBytes {
            bytes: listing(names)?,
            complete: true,
            eager: None,
            file,
        }),
        Err(OpenFailure::NotFound(message)) => Err(XmlError::Handler(JavaException::new(
            "java.io.FileNotFoundException",
            message,
        ))),
        Err(OpenFailure::Refused(why)) => Err(XmlError::Unsupported(Unsupported(format!(
            "the external {what} {location}: {why}"
        )))),
    }
}

/// `FileURLConnection`'s listing: the names sorted by the default locale's
/// `Collator` (a stable sort), each followed by `\n`, in UTF-8. Names the
/// collator holds equal keep the directory's own order, which the image
/// does not fix: refused.
fn listing(names: Vec<String>) -> Result<Vec<u8>, XmlError> {
    let mut keyed = Vec::with_capacity(names.len());
    for name in names {
        let units: Vec<u16> = name.encode_utf16().collect();
        keyed.push((collation::default_locale_key(&units)?, name));
    }
    keyed.sort();
    if keyed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(XmlError::Unsupported(Unsupported(
            "a directory listing whose order the file system decides".to_owned(),
        )));
    }
    let mut out = Vec::new();
    for (_, name) in keyed {
        out.extend_from_slice(name.as_bytes());
        out.push(b'\n');
    }
    Ok(out)
}
