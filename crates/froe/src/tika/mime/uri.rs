//! The file name `MimeTypes.detect` takes from the `resourceName`
//! metadata (Tika, Apache-2.0): `new java.net.URI(name)`, whether its
//! scheme starts with `http`, and what follows the last `/` of its decoded
//! path; the whole name when the URI does not parse.
//!
//! The URI is `crate::java::net::Uri` (spec
//! `docs/clean-room/spec-java-net-uri-url.md` §2.5). Written clean-room;
//! no JDK or prior-port source consulted.

use crate::java::net::Uri;

/// The name to match against the glob patterns (`None` for none), and
/// whether the resource name is an `http`/`https` URI.
pub(super) fn resource_file_name(resource_name: &str) -> (Option<String>, bool) {
    let Ok(uri) = Uri::parse_str(resource_name) else {
        return (Some(resource_name.to_owned()), false);
    };
    let http: Vec<u16> = "http".encode_utf16().collect();
    let is_http = uri
        .scheme
        .as_ref()
        .is_some_and(|scheme| scheme.starts_with(&http));
    let name = uri.decoded_path().and_then(|path| {
        let after = path
            .iter()
            .rposition(|&unit| unit == u16::from(b'/'))
            .map_or(0, |slash| slash + 1);
        (after < path.len()).then(|| String::from_utf16_lossy(&path[after..]))
    });
    (name, is_http)
}

#[cfg(test)]
mod tests {
    use super::resource_file_name;

    #[test]
    fn names_come_from_the_decoded_path_or_the_whole_text() {
        let cases = [
            ("a.txt", Some("a.txt"), false),
            ("http://h/dir/a%20b.pdf", Some("a b.pdf"), true),
            ("https://h/dir/", None, true),
            ("httpx:/x/y.doc", Some("y.doc"), true),
            ("HTTP://h/y.doc", Some("y.doc"), false),
            ("mailto:a@b", None, false),
            ("a b.txt", Some("a b.txt"), false),
            (
                "//[::99999999999.1.1.1]/a",
                Some("//[::99999999999.1.1.1]/a"),
                false,
            ),
            ("/x/%E2%82.txt", Some("\u{FFFD}.txt"), false),
            ("", None, false),
        ];
        for (resource, name, http) in cases {
            assert_eq!(
                resource_file_name(resource),
                (name.map(str::to_owned), http),
                "{resource}"
            );
        }
    }
}
