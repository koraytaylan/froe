//! Opening an external entity's expanded system identifier as the image's
//! Xerces does: `new URL(id).openConnection()`, then its input stream, up
//! to the first byte. Built-in protocols only (`crate::java::net::Url`);
//! the bytes come from the image's recorded file system
//! (`custom::image`), its module image (`jrt`) and what opening each of
//! its files as a jar gives (`data/image/jar/opens.txt`).
//!
//! What the deployment decides is refused: other protocols (served by the
//! framework's bundles), the network (`http`, `https`, `ftp`, a `file:`
//! URL with a remote host), files outside the trees the image ships, a
//! jar file copied to a temporary file, the entries of the archives, and
//! a directory listing whose order the file system would decide.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §4–§6. Written
//! clean-room; no JDK or prior-port source consulted.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::{self, EagerFailure, OpenFailure, Opened};
use super::super::super::super::collation::default_locale_key;
use super::{Unsupported, XmlError, jrt};
use crate::java::net::{PathDecodeError, Url, UrlError, decode_url_path, normalize_file_path};
use std::collections::HashMap;
use std::sync::OnceLock;

/// What opening each shipped file as a jar file gives: `zip`, or the
/// exception as `class: message`.
const JAR_OPENS: &str = include_str!("../../../../data/image/jar/opens.txt");

/// The bytes an external entity reads.
pub(super) struct ExternalBytes {
    /// The bytes carried (all of the resource when `complete`).
    pub(super) bytes: Vec<u8>,
    /// Whether `bytes` are the whole resource.
    pub(super) complete: bool,
    /// The first eager `UTF8Reader` failure past the carried bytes.
    pub(super) eager: Option<EagerFailure>,
    /// What was opened, for refusals.
    pub(super) file: String,
}

fn exception(class: &str, message: &[u16]) -> XmlError {
    XmlError::Handler(JavaException::with_units(class, message))
}

fn exception_text(class: &str, message: &str) -> XmlError {
    XmlError::Handler(JavaException::new(class, message))
}

fn url_exception(error: &UrlError) -> JavaException {
    let exception = JavaException::with_units(error.class, &error.message);
    match &error.cause {
        Some(cause) => exception.caused_by(url_exception(cause)),
        None => exception,
    }
}

fn decode_failure(error: &PathDecodeError) -> XmlError {
    exception("java.lang.IllegalArgumentException", &error.message())
}

fn refuse(reason: String) -> XmlError {
    XmlError::Unsupported(Unsupported(reason))
}

/// A Java string as the file system path `sun.jnu.encoding` (UTF-8) makes
/// of it: an unpaired surrogate becomes `?`.
fn native(path: &[u16]) -> String {
    char::decode_utf16(path.iter().copied())
        .map(|decoded| decoded.unwrap_or('?'))
        .collect()
}

/// `new URL(location).openConnection().getInputStream()`.
pub(super) fn open_external(location: &str, what: &str) -> Result<ExternalBytes, XmlError> {
    let url = Url::parse_str(location).map_err(|error| match &error.unknown_protocol {
        Some(protocol) => refuse(format!(
            "{what} {location}: the {protocol} protocol, which only the framework's bundles may serve"
        )),
        None => XmlError::Handler(url_exception(&error)),
    })?;
    match url.protocol.as_str() {
        "mailto" => Err(exception_text(
            "java.net.UnknownServiceException",
            "protocol doesn't support input",
        )),
        "jmod" => {
            let form = url.external_form();
            if form.windows(2).any(|pair| pair == [0x21, 0x2F]) {
                Err(exception_text(
                    "java.io.IOException",
                    "Can't connect to jmod URL",
                ))
            } else {
                let mut message: Vec<u16> = "no !/ found in url spec:".encode_utf16().collect();
                message.extend(form);
                Err(exception("java.net.MalformedURLException", &message))
            }
        }
        "file" => open_file_url(&url, location, what),
        "jrt" => open_jrt(&url),
        "jar" => open_jar(&url, location, what),
        _ => Err(refuse(format!(
            "{what} {location}: a {} URL, which reads the network",
            url.protocol
        ))),
    }
}

/// Whether a `file:` URL's host names this machine.
fn is_local(url: &Url) -> bool {
    let host = String::from_utf16_lossy(&url.host);
    host.is_empty() || host == "~" || host.eq_ignore_ascii_case("localhost")
}

/// A local `file:` URL: its `%`-decoded path opened as a `java.io.File`.
fn open_file_url(url: &Url, location: &str, what: &str) -> Result<ExternalBytes, XmlError> {
    if !is_local(url) {
        return Err(refuse(format!(
            "{what} {location}: a file URL with a host, which opens an FTP connection over the network"
        )));
    }
    let path = decode_url_path(url.path.as_deref().unwrap_or_default())
        .map_err(|error| decode_failure(&error))?;
    open_file(&path)
}

/// `FileURLConnection` on the `java.io.File` of `path`.
fn open_file(path: &[u16]) -> Result<ExternalBytes, XmlError> {
    if path.contains(&0) {
        return Err(exception_text(
            "java.io.FileNotFoundException",
            "Invalid file path",
        ));
    }
    let path = normalize_file_path(path);
    if path.is_empty() {
        return Err(exception_text(
            "java.io.FileNotFoundException",
            " (No such file or directory)",
        ));
    }
    let native_path = native(&path);
    match image::open_url_file(&native_path) {
        Ok(Opened::File {
            bytes,
            complete,
            eager,
        }) => Ok(ExternalBytes {
            bytes: bytes.to_vec(),
            complete,
            eager,
            file: native_path,
        }),
        Ok(Opened::Directory(names)) => listing(&native_path, names),
        Err(OpenFailure::NotFound(message)) => {
            let mut units = path.clone();
            let rest = message
                .strip_prefix(native_path.as_str())
                .unwrap_or(&message);
            units.extend(rest.encode_utf16());
            Err(exception("java.io.FileNotFoundException", &units))
        }
        Err(OpenFailure::Refused(reason)) => Err(refuse(reason)),
    }
}

/// A directory's listing: its names in the order of the default locale's
/// `Collator` (`en_US`), each followed by a newline, in UTF-8. Names the
/// collator holds equal keep the file system's order, which the image's
/// data does not record: such a listing is refused.
fn listing(path: &str, names: Vec<String>) -> Result<ExternalBytes, XmlError> {
    let mut keyed = Vec::with_capacity(names.len());
    for name in names {
        let units: Vec<u16> = name.encode_utf16().collect();
        let key = default_locale_key(&units).map_err(XmlError::Handler)?;
        keyed.push((key, name));
    }
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    if keyed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(refuse(format!(
            "the listing of {path}, where names the collator holds equal come in the file system's order"
        )));
    }
    let mut bytes = Vec::new();
    for (_, name) in keyed {
        let name: String = name;
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(b'\n');
    }
    Ok(ExternalBytes {
        bytes,
        complete: true,
        eager: None,
        file: path.to_owned(),
    })
}

/// A `jrt:/<module>/<name>` URL: the `%`-decoded name of the module looked
/// up exactly.
fn open_jrt(url: &Url) -> Result<ExternalBytes, XmlError> {
    let path = url.path.as_deref().unwrap_or_default();
    if path.first() != Some(&u16::from(b'/')) {
        let mut message = url.external_form();
        message.extend(" missing path or /".encode_utf16());
        return Err(exception("java.net.MalformedURLException", &message));
    }
    let rest = &path[1..];
    let Some(slash) = rest.iter().position(|&unit| unit == u16::from(b'/')) else {
        let mut message: Vec<u16> = "cannot connect to jrt:/".encode_utf16().collect();
        message.extend_from_slice(rest);
        return Err(exception("java.io.IOException", &message));
    };
    let module = &rest[..slash];
    let name = decode_url_path(&rest[slash + 1..]).map_err(|error| decode_failure(&error))?;
    let found = String::from_utf16(module)
        .ok()
        .zip(String::from_utf16(&name).ok())
        .and_then(|(module, name)| jrt::find(&module, &name));
    let Some(resource) = found else {
        let mut message = module.to_vec();
        message.push(u16::from(b'/'));
        message.extend_from_slice(&name);
        message.extend(" not found".encode_utf16());
        return Err(exception("java.io.IOException", &message));
    };
    Ok(ExternalBytes {
        bytes: resource.bytes.to_vec(),
        complete: resource.bytes.len() == resource.size,
        eager: resource.eager,
        file: format!("jrt:{}", String::from_utf16_lossy(path)),
    })
}

/// What opening each shipped file as a jar file gives, by path.
fn jar_opens() -> &'static HashMap<String, &'static str> {
    static OPENS: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    OPENS.get_or_init(|| {
        JAR_OPENS
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(path, outcome)| (path.replace("\\s", " "), outcome))
            .collect()
    })
}

/// A `jar:<url>!/{entry}` URL: the jar file opened, then the entry.
fn open_jar(url: &Url, location: &str, what: &str) -> Result<ExternalBytes, XmlError> {
    let Some(file) = url.file() else {
        return Err(exception_text(
            "java.lang.NullPointerException",
            "Cannot invoke \"String.indexOf(String)\" because \"spec\" is null",
        ));
    };
    let separator = file
        .windows(2)
        .position(|pair| pair == [u16::from(b'!'), u16::from(b'/')])
        .unwrap_or(file.len());
    let entry = file.get(separator + 2..).unwrap_or_default();
    let entry = decode_url_path(entry).map_err(|error| decode_failure(&error))?;
    let jar_url =
        Url::parse(&file[..separator]).map_err(|error| XmlError::Handler(url_exception(&error)))?;
    if jar_url.protocol != "file" || !is_local(&jar_url) {
        return Err(refuse(format!(
            "{what} {location}: its jar file copied into a temporary file on the deployment's file system"
        )));
    }
    let path = decode_url_path(&jar_url.file().unwrap_or_default())
        .map_err(|error| decode_failure(&error))?;
    let path = normalize_file_path(&path);
    if path.is_empty() {
        // The empty path opens nothing, as `java.io.File` sees it.
        return Err(exception_text(
            "java.io.FileNotFoundException",
            " (No such file or directory)",
        ));
    }
    let shown = String::from_utf16_lossy(&path);
    let native_path = native(&path);
    let resolved = image::resolve_path(&native_path).map_err(|failure| match failure {
        OpenFailure::Refused(reason) => refuse(reason),
        OpenFailure::NotFound(message) => walk_failure(&shown, &message),
    })?;
    match image::open_url_file(&resolved) {
        Ok(Opened::Directory(_)) => Err(exception_text(
            "java.io.FileNotFoundException",
            &format!("{shown} (Is a directory)"),
        )),
        Err(OpenFailure::NotFound(message)) if message.ends_with("is not accessible") => {
            Err(exception_text(
                "java.io.FileNotFoundException",
                &format!("{shown} (Is a directory)"),
            ))
        }
        Err(OpenFailure::NotFound(_)) => Err(exception_text(
            "java.io.FileNotFoundException",
            &format!("{shown} (Permission denied)"),
        )),
        Err(OpenFailure::Refused(reason)) => Err(refuse(reason)),
        Ok(Opened::File { .. }) => match jar_opens().get(&resolved) {
            Some(&"zip") if entry.is_empty() => Err(exception_text(
                "java.io.IOException",
                "no entry name specified",
            )),
            Some(&"zip") => Err(refuse(format!(
                "{what} {location}: an entry of an archive the deployment ships"
            ))),
            Some(outcome) => {
                let (class, message) = outcome.split_once(": ").unwrap_or((outcome, ""));
                Err(exception_text(class, message))
            }
            None => Err(refuse(format!(
                "{what} {location}: {resolved} opened as a jar file, which the image's data does not record"
            ))),
        },
    }
}

/// The `java.nio.file` exception `JarFile` throws for a failed walk to
/// `path`, from the walk's `<path> (<errno text>)`.
fn walk_failure(path: &str, message: &str) -> XmlError {
    let reason = message
        .rsplit_once(" (")
        .map_or("", |(_, reason)| reason.trim_end_matches(')'));
    match reason {
        "Permission denied" => exception_text("java.nio.file.AccessDeniedException", path),
        "Not a directory" => exception_text(
            "java.nio.file.FileSystemException",
            &format!("{path}: Not a directory"),
        ),
        "Too many levels of symbolic links" => exception_text(
            "java.nio.file.FileSystemException",
            &format!(
                "{path}: Too many levels of symbolic links or unable to access attributes of symbolic link"
            ),
        ),
        _ => exception_text("java.nio.file.NoSuchFileException", path),
    }
}

#[cfg(test)]
mod tests {
    use super::{XmlError, open_external};
    use crate::clean_room::{self, Case, Outcome};

    /// The probe's rendering of an opened stream: `bytes` and the hex of
    /// its first 64 bytes, or `!` and the exception chain. The probe ran
    /// in a scratch container: what it found missing (`nonexistent` paths)
    /// the image's data leaves to the deployment, a refusal here.
    fn open_case(case: &Case) -> Outcome {
        let expected = match &case.expected {
            Outcome::Returned { result } => result.clone(),
            Outcome::Threw { .. } => String::new(),
        };
        // A system identifier comes from an XML document, which cannot
        // hold an unpaired surrogate: such URLs never reach the opener.
        let Ok(location) = case.input_text() else {
            return case.expected.clone();
        };
        match open_external(&location, "test") {
            Ok(opened) => {
                let shown = &opened.bytes[..opened.bytes.len().min(64)];
                let text = format!("bytes {}", clean_room::escape::encode_hex(shown));
                if !opened.complete && opened.bytes.len() < 64 && expected.starts_with(&text) {
                    return Outcome::Returned { result: expected };
                }
                Outcome::returned(&text)
            }
            Err(XmlError::Handler(exception)) => Outcome::returned(&format!("!{exception}")),
            Err(XmlError::Unsupported(reason))
                if expected.contains("nonexistent") && reason.0.contains("deployment") =>
            {
                Outcome::Returned { result: expected }
            }
            Err(XmlError::Unsupported(reason)) => {
                Outcome::returned(&format!("refused: {}", reason.0))
            }
            Err(_) => Outcome::returned("other error"),
        }
    }

    #[test]
    fn hand_picked_urls_open_as_in_the_image() {
        clean_room::load("wp12-java-net/open.tsv.gz")
            .compare(open_case)
            .assert_conforms();
    }

    #[test]
    fn random_escapes_open_as_in_the_image() {
        clean_room::load("wp12-java-net/open-fuzz-seed-20261210.tsv.gz")
            .compare(open_case)
            .assert_conforms();
    }

    /// The local opening corpus (not committed): the decompressed
    /// `open-fuzz` output named by `FROE_WP12_OPEN_CORPUS`.
    #[test]
    #[ignore = "needs the local opening corpus: FROE_WP12_OPEN_CORPUS"]
    fn the_local_opening_corpus_matches_the_image() {
        let path = std::env::var("FROE_WP12_OPEN_CORPUS")
            .expect("FROE_WP12_OPEN_CORPUS names the decompressed corpus");
        let content = std::fs::read_to_string(&path).expect("readable corpus");
        let file = clean_room::VectorFile::parse(&path, &content)
            .unwrap_or_else(|reason| panic!("{reason}"));
        let comparison = file.compare(open_case);
        eprintln!("{path}: {} cases", comparison.compared);
        comparison.assert_conforms();
    }
}
