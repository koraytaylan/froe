//! `XMLEntityManager.expandSystemId(systemId, baseSystemId, false)`, the
//! expansion every system identifier of the grammar goes through. It tries
//! three ways in turn:
//! - `expandSystemIdStrictOff`: Xerces' `URI` ([`XercesUri`]) parses the
//!   identifier and the base, and resolves one against the other.
//! - When Xerces rejects either, `expandSystemIdStrictOff1`: `java.net.URI`
//!   (`crate::java::net::Uri`) parses the identifier and resolves it against the base
//!   (Xerces still parses the base, and its rejection escapes as the
//!   parse's exception).
//! - When `java.net.URI` rejects the identifier too, `fixURI` turns spaces
//!   into `%20` (and `C:x` into `/C:x`, `//x` into `file://x`), and Xerces
//!   resolves that; when it still fails, the identifier stays as it is.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::USER_DIRECTORY;
use super::xerces_uri::{UriError, XercesUri};
use super::{XmlError, user_directory_uri};
use crate::java::net::Uri as JavaUri;

/// The class of the exception Xerces' `URI` throws.
const MALFORMED_URI: &str = "com.sun.org.apache.xerces.internal.util.URI$MalformedURIException";

/// What one of the tries gave.
enum Outcome {
    /// The expanded identifier.
    Expanded(String),
    /// The try failed; the next one runs.
    Failed,
}

/// `getUserDir()`.
fn user_directory() -> XercesUri {
    match XercesUri::parse(None, &user_directory_uri(USER_DIRECTORY), true) {
        Ok(uri) => uri,
        Err(_) => unreachable!("the working directory's URI parses"),
    }
}

/// The base as `expandSystemIdStrictOff` reads it: the working directory
/// when there is none, else parsed and made absolute against it.
fn base_uri(base: &str) -> Result<XercesUri, UriError> {
    if base.is_empty() {
        return Ok(user_directory());
    }
    let mut uri = XercesUri::parse(None, base, true)?;
    if uri.scheme.is_none() {
        uri.absolutize(&user_directory());
    }
    Ok(uri)
}

/// `expandSystemIdStrictOff`.
fn strict_off(system_id: &str, base: &str) -> Outcome {
    let Ok(mut uri) = XercesUri::parse(None, system_id, true) else {
        return Outcome::Failed;
    };
    if let Some(scheme) = &uri.scheme {
        if scheme.chars().count() > 1 {
            return Outcome::Expanded(system_id.to_owned());
        }
        return Outcome::Failed;
    }
    let Ok(base) = base_uri(base) else {
        return Outcome::Failed;
    };
    uri.absolutize(&base);
    Outcome::Expanded(uri.render())
}

/// `expandSystemIdStrictOff1`.
fn strict_off_java(system_id: &str, base: &str) -> Result<Outcome, XmlError> {
    let Ok(uri) = JavaUri::parse_str(system_id) else {
        return Ok(Outcome::Failed);
    };
    if let Some(scheme) = &uri.scheme {
        if scheme.len() > 1 {
            return Ok(Outcome::Expanded(system_id.to_owned()));
        }
        return Ok(Outcome::Failed);
    }
    let base = match base_uri(base) {
        Ok(base) => base,
        Err(UriError::Malformed(message)) => {
            return Err(XmlError::Handler(JavaException::new(
                MALFORMED_URI,
                message,
            )));
        }
    };
    match JavaUri::parse_str(&base.render()) {
        Ok(base) => Ok(Outcome::Expanded(String::from_utf16_lossy(
            &base.resolve(&uri).text,
        ))),
        Err(_) => Ok(Outcome::Failed),
    }
}

/// `fixURI`.
fn fix_uri(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next();
    let second = chars.next();
    let mut out = String::new();
    if let (Some(first), Some(second)) = (first, second) {
        // `Character.toUpperCase` gives A–Z for the ASCII letters and for
        // dotless i and long s.
        let letter = first.is_ascii_alphabetic() || matches!(first, '\u{131}' | '\u{17F}');
        if second == ':' && letter {
            out.push('/');
        } else if second == '/' && first == '/' {
            out.push_str("file:");
        }
    }
    out.push_str(&text.replace(' ', "%20"));
    out
}

/// `String.trim()`: characters up to U+0020 off both ends.
fn java_trim(text: &str) -> &str {
    text.trim_matches(|unit: char| unit <= ' ')
}

/// The last try: `fixURI` and Xerces' `URI`; the identifier unchanged when
/// that fails too. A base Xerces rejects is read as a `file:` path: as it
/// is when it holds a colon, else against the working directory.
fn fixed(system_id: &str, base: &str) -> String {
    if system_id.is_empty() {
        return String::new();
    }
    let id = fix_uri(system_id);
    let base = if base.is_empty() || base == system_id {
        Ok(user_directory())
    } else {
        let fixed_base = fix_uri(base);
        XercesUri::parse(None, java_trim(&fixed_base), false).or_else(|_| {
            if base.contains(':') {
                XercesUri::file_with_path(java_trim(&fixed_base))
            } else {
                XercesUri::parse(Some(&user_directory()), &fixed_base, false)
            }
        })
    };
    match base.and_then(|base| XercesUri::parse(Some(&base), java_trim(&id), false)) {
        Ok(uri) => uri.render(),
        Err(UriError::Malformed(_)) => system_id.to_owned(),
    }
}

/// A system identifier's units as a string. They hold no surrogate:
/// `scanExternalID` rejects every surrogate in a system literal
/// (`InvalidCharInSystemID`, a pair included), and the grammar's own
/// identifier is a string already.
fn identifier(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `expandSystemId(systemId, baseSystemId, false)` for the identifier's
/// UTF-16 units `system_id` and the absolute base `base`.
pub(super) fn expand_system_id(system_id: &[u16], base: &str) -> Result<String, XmlError> {
    let system_id = identifier(system_id);
    if let Outcome::Expanded(expanded) = strict_off(&system_id, base) {
        return Ok(expanded);
    }
    if let Outcome::Expanded(expanded) = strict_off_java(&system_id, base)? {
        return Ok(expanded);
    }
    Ok(fixed(&system_id, base))
}

/// The `fixURI` of `com.sun.xml.internal.stream.XMLEntityStorage`: the
/// drive-letter and `//` fixes of [`fix_uri`], spaces left as they are.
fn storage_fix_uri(text: &str) -> String {
    let fixed = fix_uri(text);
    let prefix = fixed.len() - text.replace(' ', "%20").len();
    format!("{}{text}", &fixed[..prefix])
}

/// `XMLEntityStorage.expandSystemId(systemId, baseSystemId)`, which gives
/// the entities the DTD scanner declares the identifier the entity
/// resolver sees: an identifier Xerces' `URI` parses without a base (one
/// with a scheme) as it is; else its `fixURI` resolved against the base, or
/// the identifier unchanged when that fails (a space always fails it: this
/// `fixURI` leaves spaces). Without a base the base is
/// `new URI("file", "", "/opt/sling/", null, null)`; a base Xerces rejects
/// is read as a `file:` path, as it is when it holds a colon, else appended
/// to the working directory's escaped path.
pub(super) fn expand_declared(system_id: &[u16], base: &str) -> String {
    let system_id = identifier(system_id);
    if system_id.is_empty() || XercesUri::parse(None, &system_id, false).is_ok() {
        return system_id;
    }
    let uri = user_directory_uri(USER_DIRECTORY);
    let directory = uri.strip_prefix("file://").unwrap_or(&uri);
    let base = if base.is_empty() || base == system_id {
        XercesUri::file_with_path(directory)
    } else {
        let fixed_base = storage_fix_uri(base);
        XercesUri::parse(None, &fixed_base, false).or_else(|_| {
            if base.contains(':') {
                XercesUri::file_with_path(&fixed_base)
            } else {
                XercesUri::file_with_path(&format!("{directory}{fixed_base}"))
            }
        })
    };
    let id = storage_fix_uri(&system_id);
    match base.and_then(|base| XercesUri::parse(Some(&base), &id, false)) {
        Ok(uri) => uri.render(),
        Err(UriError::Malformed(_)) => system_id,
    }
}

#[cfg(test)]
mod tests {
    use super::{expand_declared, expand_system_id};

    #[test]
    fn declared_entities_expand_by_the_two_argument_form() {
        let base = "file:///work/dir/hyph.xml";
        let cases = [
            ("a.dtd", "file:///work/dir/a.dtd"),
            ("a b.dtd", "a b.dtd"),
            ("c:a", "c:a"),
            ("\u{e9}.dtd", "\u{e9}.dtd"),
            (" a", " a"),
            ("x/../a", "file:///work/dir/a"),
        ];
        for (system_id, expected) in cases {
            let units: Vec<u16> = system_id.encode_utf16().collect();
            assert_eq!(expand_declared(&units, base), expected, "{system_id}");
        }
    }

    fn expand(system_id: &str, base: &str) -> String {
        let units: Vec<u16> = system_id.encode_utf16().collect();
        match expand_system_id(&units, base) {
            Ok(expanded) => expanded,
            Err(error) => panic!("{system_id}: {error:?}"),
        }
    }

    #[test]
    fn relative_identifiers_resolve_as_xerces_resolves_them() {
        let base = "file:///work/dir/hyph.xml";
        let cases = [
            ("", "file:///work/dir/hyph.xml"),
            ("a.dtd", "file:///work/dir/a.dtd"),
            ("./a.dtd", "file:///work/dir/a.dtd"),
            ("../a.dtd", "file:///work/a.dtd"),
            ("../../../a.dtd", "file:///../a.dtd"),
            ("x/./y/../a.dtd", "file:///work/dir/x/a.dtd"),
            ("/abs/a.dtd", "file:///abs/a.dtd"),
            ("x/..", "file:///work/dir/"),
            ("http://host/a.dtd", "http://host/a.dtd"),
            ("file:a.dtd", "file:a.dtd"),
            ("a?q#f", "file:///work/dir/a?q#f"),
        ];
        for (system_id, expected) in cases {
            assert_eq!(expand(system_id, base), expected, "{system_id}");
        }
    }

    #[test]
    fn rejected_identifiers_take_the_fallbacks() {
        let base = "file:///work/dir/hyph.xml";
        let cases = [
            ("a b.dtd", "file:///work/dir/a%20b.dtd"),
            ("c:a", "file:///c:a"),
            ("\u{e9}.dtd", "file:/work/dir/\u{e9}.dtd"),
            ("x/../\u{e9}//./y", "file:/work/dir/\u{e9}/y"),
            ("a%zz", "a%zz"),
            (" a ", "file:///work/dir/%20a%20"),
            ("a\tb", "a\tb"),
        ];
        for (system_id, expected) in cases {
            assert_eq!(expand(system_id, base), expected, "{system_id}");
        }
    }
}
