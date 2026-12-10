//! A `jar:` URL's `JarURLConnection`: the spec split at its first `!/`
//! into the jar file's URL and the `ParseUtil.decode`d entry name, then
//! `connect`'s opening of the jar file and lookup of the entry, and
//! `getInputStream`'s refusal of a URL without an entry.
//!
//! A local `file:` jar file opens as `new JarFile(new File(decoded path))`
//! on the image's file system: the path's walk as [`image::open_url_file`]
//! takes it, then the zip file's own check, which `data/image/jar/` records
//! for every file the image ships. An entry of a file that opens as a zip
//! file is a decided refusal: those archives are the deployment's classes
//! and files (its JDK's `jmods` and `lib`, its Felix bundles), not the
//! definition's, and the port does not carry them. A jar file reached over
//! the network, or copied from another URL into a temporary file, is
//! decided too.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::{self, OpenFailure, Opened};
use super::url::{self, Target};
use super::{Unsupported, XmlError};
use std::collections::HashMap;
use std::sync::OnceLock;

const OPENS: &str = include_str!("../../../../data/image/jar/opens.txt");

/// What `new JarFile(path)` gave for each file the image ships: `zip`, or
/// the exception as `class: message`.
fn opens() -> &'static HashMap<&'static str, &'static str> {
    static OPENS_BY_PATH: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    OPENS_BY_PATH.get_or_init(|| {
        OPENS
            .lines()
            .filter_map(|line| line.split_once(' '))
            .collect()
    })
}

fn handler(class: &str, message: impl Into<String>) -> XmlError {
    XmlError::Handler(JavaException::new(class, message))
}

fn refused(location: &str, why: &str) -> XmlError {
    XmlError::Unsupported(Unsupported(format!("the external URL {location}: {why}")))
}

/// `path` with `.` and `..` taken lexically: a walk the image's file
/// system took to a file passed only directories, none of them links.
fn lexical(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `new JarFile(new File(file))` for a decoded local path: its `stat`
/// (NIO's exceptions), the open of a directory or unreadable file
/// (`FileNotFoundException`), then the zip file's own check. `Ok` when the
/// file opens as a zip file.
fn open_jar_file(location: &str, decoded: &str) -> Result<(), XmlError> {
    if decoded.is_empty() {
        return Err(handler(
            "java.io.FileNotFoundException",
            " (No such file or directory)",
        ));
    }
    let file = super::external::normalize_file(decoded);
    match image::open_url_file(&file) {
        Ok(Opened::Directory(_)) => Err(handler(
            "java.io.FileNotFoundException",
            format!("{file} (Is a directory)"),
        )),
        Ok(Opened::File { .. }) => match opens().get(lexical(&file).as_str()) {
            Some(&"zip") => Ok(()),
            Some(exception) => {
                let (class, message) = exception.split_once(": ").unwrap_or((exception, ""));
                Err(handler(class, message))
            }
            None => Err(refused(
                location,
                &format!("the jar file {file}, which the image's jar records do not name"),
            )),
        },
        Err(OpenFailure::NotFound(message)) => {
            let exists = image::exists(&file).unwrap_or(false);
            Err(if exists {
                // The `stat` passed; opening the file or directory failed.
                handler(
                    "java.io.FileNotFoundException",
                    format!("{file} (Permission denied)"),
                )
            } else if message.ends_with(" (No such file or directory)") {
                handler("java.nio.file.NoSuchFileException", file)
            } else if message.ends_with(" (Permission denied)") {
                handler("java.nio.file.AccessDeniedException", file)
            } else if message.ends_with(" (Too many levels of symbolic links)") {
                handler(
                    "java.nio.file.FileSystemException",
                    format!(
                        "{file}: Too many levels of symbolic links or unable to access attributes of symbolic link"
                    ),
                )
            } else {
                let reason = message
                    .rsplit_once(" (")
                    .map_or(message.as_str(), |(_, reason)| reason.trim_end_matches(')'));
                handler(
                    "java.nio.file.FileSystemException",
                    format!("{file}: {reason}"),
                )
            })
        }
        Err(OpenFailure::Refused(why)) => Err(refused(location, &why)),
    }
}

/// Opening the `jar:` URL `location`, whose spec's file part (after
/// `jar:`, the query kept) is `spec`, up to the first read.
pub(super) fn open(location: &str, spec: &[u16]) -> Result<Target, XmlError> {
    let separator = (1..spec.len())
        .find(|&at| spec[at] == u16::from(b'/') && spec[at - 1] == u16::from(b'!'))
        .unwrap_or(spec.len());
    let inner_spec = &spec[..separator.saturating_sub(1)];
    let inner_text = String::from_utf16_lossy(inner_spec);
    let inner = url::parse(inner_spec, &inner_text)?;
    let entry = spec.get(separator + 1..).unwrap_or_default();
    let entry = if entry.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(&url::decode(entry)?))
    };
    let Some(file) = url::local_file(&inner) else {
        // `URLJarFile.retrieve`: the URL's stream, copied into a temporary
        // file.
        url::open(&inner_text)?;
        return Err(refused(
            location,
            "a jar file copied into a temporary file on the deployment's file system",
        ));
    };
    let decoded = String::from_utf16_lossy(&url::decode(&file)?);
    open_jar_file(location, &decoded)?;
    Err(match entry {
        None => handler("java.io.IOException", "no entry name specified"),
        Some(entry) => refused(
            location,
            &format!(
                "the entry {entry} of an archive the deployment ships (its JDK's or its bundles' \
                 classes and files), which decides what the entry holds"
            ),
        ),
    })
}
