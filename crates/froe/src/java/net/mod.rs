//! `java.net` as froe needs it from the pinned image's JDK: one
//! `java.net.URI` parser ([`Uri`]) with its getters, `normalize`, `resolve`
//! and `toASCIIString`; `new java.net.URL(String)` ([`Url`]); the strict
//! `%`-decoding of URL paths; `java.io.File` path normalisation; and
//! `Integer.parseInt(CharSequence, int, int, int)` as the URL parser uses
//! it.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md`. References: RFC 2396,
//! RFC 2732, RFC 2373 and the Java SE 21 Javadoc of `java.net.URI`,
//! `java.net.URL`, `java.io.File` and `java.lang.Integer`. Probe corpus:
//! `tests/fixtures/clean-room/wp12-java-net/` (`NetProbe.java`). Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! Three consumers share the parser: Oak's value factory for `URI`
//! values ([`is_valid_java_uri`]), Tika's resource-name detection
//! (`crate::tika::mime`) and the hyphenation grammar's XML reader, which
//! also opens URLs.

mod chars;
mod escape;
mod file;
mod integer;
mod resolve;
#[cfg(test)]
mod tests;
mod uri;
mod url;

pub(crate) use escape::{PathDecodeError, decode_url_path};
pub(crate) use file::normalize_file_path;
pub(crate) use integer::parse_int;
pub(crate) use uri::Uri;
pub(crate) use url::{Url, UrlError};

/// Whether `new java.net.URI(text)` returns, which is all Oak's value
/// factory asks of a `URI` value's text.
pub(crate) fn is_valid_java_uri(text: &str) -> bool {
    Uri::parse_str(text).is_ok()
}
