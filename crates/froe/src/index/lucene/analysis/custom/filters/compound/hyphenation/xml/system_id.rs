//! `XMLEntityManager.expandSystemId(systemId, baseSystemId, false)`, the
//! expansion every system identifier of the grammar goes through. It tries
//! three ways in turn:
//! - `expandSystemIdStrictOff`: Xerces' `URI` ([`XercesUri`]) parses the
//!   identifier and the base, and resolves one against the other.
//! - When Xerces rejects either, `expandSystemIdStrictOff1`: `java.net.URI`
//!   ([`JavaUri`]) parses the identifier and resolves it against the base
//!   (Xerces still parses the base, and its rejection escapes as the
//!   parse's exception).
//! - When `java.net.URI` rejects the identifier too, `fixURI` turns spaces
//!   into `%20` (and `C:x` into `/C:x`, `//x` into `file://x`), and Xerces
//!   resolves that; when it still fails, the identifier stays as it is.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::image::USER_DIRECTORY;
use super::java_uri::{JavaUri, JavaUriError};
use super::xerces_uri::{UriError, XercesUri};
use super::{Unsupported, XmlError, user_directory_uri};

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

/// A refusal of what the port does not reproduce in expanding `system_id`.
fn refuse(system_id: &str, why: &str) -> XmlError {
    XmlError::Unsupported(Unsupported(format!(
        "the expansion of the system identifier {system_id}: {why}"
    )))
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
fn strict_off(system_id: &str, base: &str) -> Result<Outcome, XmlError> {
    let mut uri = match XercesUri::parse(None, system_id, true) {
        Ok(uri) => uri,
        Err(UriError::Malformed(_)) => return Ok(Outcome::Failed),
        Err(UriError::Refused(why)) => return Err(refuse(system_id, &why)),
    };
    if let Some(scheme) = &uri.scheme {
        if scheme.chars().count() > 1 {
            return Ok(Outcome::Expanded(system_id.to_owned()));
        }
        return Ok(Outcome::Failed);
    }
    let base = match base_uri(base) {
        Ok(base) => base,
        Err(UriError::Malformed(_)) => return Ok(Outcome::Failed),
        Err(UriError::Refused(why)) => return Err(refuse(system_id, &why)),
    };
    uri.absolutize(&base);
    Ok(Outcome::Expanded(uri.render()))
}

/// `expandSystemIdStrictOff1`.
fn strict_off_java(system_id: &str, base: &str) -> Result<Outcome, XmlError> {
    let uri = match JavaUri::parse(system_id) {
        Ok(uri) => uri,
        Err(JavaUriError::Syntax) => return Ok(Outcome::Failed),
        Err(JavaUriError::Refused(why)) => return Err(refuse(system_id, &why)),
    };
    if let Some(scheme) = &uri.scheme {
        if scheme.chars().count() > 1 {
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
        Err(UriError::Refused(why)) => return Err(refuse(system_id, &why)),
    };
    match JavaUri::parse(&base.render()) {
        Ok(base) => Ok(Outcome::Expanded(uri.resolve_against(&base))),
        Err(JavaUriError::Syntax) => Ok(Outcome::Failed),
        Err(JavaUriError::Refused(why)) => Err(refuse(system_id, &why)),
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
/// that fails too.
fn fixed(system_id: &str, base: &str) -> Result<String, XmlError> {
    if system_id.is_empty() {
        return Ok(String::new());
    }
    let id = fix_uri(system_id);
    let base = if base.is_empty() || base == system_id {
        Ok(user_directory())
    } else {
        let fixed_base = fix_uri(base);
        match XercesUri::parse(None, java_trim(&fixed_base), false) {
            Err(UriError::Malformed(_)) => {
                return Err(refuse(system_id, "a base Xerces' URI rejects"));
            }
            other => other,
        }
    };
    let resolved = base.and_then(|base| XercesUri::parse(Some(&base), java_trim(&id), false));
    match resolved {
        Ok(uri) => Ok(uri.render()),
        Err(UriError::Malformed(_)) => Ok(system_id.to_owned()),
        Err(UriError::Refused(why)) => Err(refuse(system_id, &why)),
    }
}

/// `expandSystemId(systemId, baseSystemId, false)` for the identifier's
/// UTF-16 units `system_id` and the absolute base `base`.
pub(super) fn expand_system_id(system_id: &[u16], base: &str) -> Result<String, XmlError> {
    let Ok(system_id) = String::from_utf16(system_id) else {
        return Err(XmlError::Unsupported(Unsupported(
            "a system identifier with an unpaired surrogate".to_owned(),
        )));
    };
    if let Outcome::Expanded(expanded) = strict_off(&system_id, base)? {
        return Ok(expanded);
    }
    if let Outcome::Expanded(expanded) = strict_off_java(&system_id, base)? {
        return Ok(expanded);
    }
    fixed(&system_id, base)
}

/// `expandSystemId(systemId, baseSystemId)`, which the DTD scanner gives
/// the entities it declares: an identifier Xerces' `URI` parses without a
/// base (one with a scheme) as it is; else `fixURI` resolved against the
/// base, or the identifier unchanged when that fails.
pub(super) fn expand_declared(system_id: &[u16], base: &str) -> Result<String, XmlError> {
    let Ok(system_id) = String::from_utf16(system_id) else {
        return Err(XmlError::Unsupported(Unsupported(
            "a system identifier with an unpaired surrogate".to_owned(),
        )));
    };
    if system_id.is_empty() {
        return Ok(system_id);
    }
    match XercesUri::parse(None, &system_id, false) {
        Ok(_) => return Ok(system_id),
        Err(UriError::Malformed(_)) => {}
        Err(UriError::Refused(why)) => return Err(refuse(&system_id, &why)),
    }
    if base.is_empty() || base == system_id {
        return Err(refuse(&system_id, "the working directory as a path"));
    }
    let base = match XercesUri::parse(None, &fix_uri(base), false) {
        Ok(base) => base,
        Err(UriError::Malformed(_)) => {
            return Err(refuse(&system_id, "a base Xerces' URI rejects"));
        }
        Err(UriError::Refused(why)) => return Err(refuse(&system_id, &why)),
    };
    match XercesUri::parse(Some(&base), &fix_uri(&system_id), false) {
        Ok(uri) => Ok(uri.render()),
        Err(UriError::Malformed(_)) => Ok(system_id),
        Err(UriError::Refused(why)) => Err(refuse(&system_id, &why)),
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
            ("a b.dtd", "file:///work/dir/a%20b.dtd"),
            ("c:a", "c:a"),
            ("\u{e9}.dtd", "\u{e9}.dtd"),
            (" a", "file:///work/dir/%20a"),
            ("x/../a", "file:///work/dir/a"),
        ];
        for (system_id, expected) in cases {
            let units: Vec<u16> = system_id.encode_utf16().collect();
            assert_eq!(
                expand_declared(&units, base).ok().as_deref(),
                Some(expected),
                "{system_id}"
            );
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
