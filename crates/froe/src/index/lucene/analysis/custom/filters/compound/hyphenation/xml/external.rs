//! The opening of the URL an external subset or entity's system identifier
//! expands to: `new URL(expanded).openConnection().getInputStream()`.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::{self, OpenFailure, Opened};
use super::super::super::super::super::jdk_character;
use super::super::super::super::collation;
use super::{Unsupported, XmlError};

/// `ParseUtil.decode` of a URL path: `%` escapes as UTF-8 bytes.
fn decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let pair = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(pair, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `java.io.File`'s normalization of a Unix path: repeated slashes as one,
/// no trailing slash.
fn normalize_file(path: &str) -> String {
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

/// `java.net.URL`'s protocol: the letters before the first `:` that no
/// `/` precedes, when they make a valid protocol, lower-cased.
fn url_protocol(spec: &str) -> Option<(String, &str)> {
    let mut rest = spec.trim_matches(|unit: char| unit <= ' ');
    if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case("url:") {
        rest = &rest[4..];
    }
    let end = rest.find(['/', ':'])?;
    if !rest[end..].starts_with(':') {
        return None;
    }
    let protocol = rest[..end].to_lowercase();
    let mut chars = protocol.chars().map(u32::from);
    let valid = chars.next().is_some_and(jdk_character::is_letter)
        && chars.all(|point| {
            jdk_character::is_letter_or_digit(point) || matches!(point, 0x2B | 0x2D | 0x2E)
        });
    valid.then(|| (protocol, &rest[end + 1..]))
}

/// Opening the external `what` (a subset or entity) at the expanded
/// `location` as `URL.openConnection().getInputStream()` does on the
/// image's file system ([`image::open_url_file`]): a directory reads as its
/// listing, a file as its bytes, and a failure is the
/// `FileNotFoundException`. A location without a protocol fails as `new
/// URL` does; other protocols and hosts are refused.
pub(super) fn open_external(location: &str, what: &str) -> Result<ExternalBytes, XmlError> {
    let refuse = || XmlError::Unsupported(Unsupported(format!("the external {what} {location}")));
    let Some((protocol, rest)) = url_protocol(location) else {
        return Err(XmlError::Handler(JavaException::new(
            "java.net.MalformedURLException",
            format!("no protocol: {location}"),
        )));
    };
    if protocol != "file" {
        return Err(refuse());
    }
    // The reference after `#` and the query after `?` are not the path's.
    let rest = rest.split('#').next().unwrap_or_default();
    let rest = rest.split('?').next().unwrap_or_default();
    let mut path = rest;
    if let Some(after) = path
        .strip_prefix("//")
        .filter(|after| !after.starts_with("//"))
    {
        let end = after.find('/').unwrap_or(after.len());
        let host = &after[..end];
        if !host.is_empty() && host != "~" && !host.eq_ignore_ascii_case("localhost") {
            return Err(refuse());
        }
        path = &after[end..];
    }
    if path.is_empty() {
        return Err(refuse());
    }
    let Some(decoded) = decode_path(path) else {
        return Err(refuse());
    };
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
