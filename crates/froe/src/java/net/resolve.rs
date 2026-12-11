//! `java.net.URI.normalize()`, `resolve(URI)`, the rendering of a
//! constructed URI, and the decoded getters.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §2.5–2.6; references:
//! RFC 2396 §5.2 and the `java.net.URI` Javadoc (`normalize`, `resolve`,
//! `toString`, `getPath`). Probe corpus:
//! `tests/fixtures/clean-room/wp12-java-net/` (`resolve*`, `uri*`).
//! Written clean-room; no JDK or prior-port source consulted.

use super::escape::decode;
#[cfg(test)]
use super::escape::{UnpairedSurrogate, to_ascii};
use super::uri::Uri;

const SLASH: u16 = b'/' as u16;
const COLON: u16 = b':' as u16;
const DOT: u16 = b'.' as u16;

fn is_dot(segment: &[u16]) -> bool {
    segment == [DOT]
}

fn is_dot_dot(segment: &[u16]) -> bool {
    segment == [DOT, DOT]
}

/// The path normalisation of `normalize()`: `.` segments and empty
/// segments go, a `..` goes with the segment before it unless that is a
/// `..` too, a trailing `/` stays after the last kept segment when the
/// path ended in one (or in a removed segment), and a relative path whose
/// first segment holds `:` gets a `./` in front.
pub(crate) fn normalize_path(path: &[u16]) -> Vec<u16> {
    if path.is_empty() {
        return Vec::new();
    }
    let absolute = path[0] == SLASH;
    let mut kept: Vec<&[u16]> = Vec::new();
    let mut trailing = path.last() == Some(&SLASH);
    for segment in path.split(|&unit| unit == SLASH) {
        if segment.is_empty() {
            continue;
        }
        trailing = false;
        if is_dot(segment) {
            trailing = true;
        } else if is_dot_dot(segment) && kept.last().is_some_and(|last| !is_dot_dot(last)) {
            kept.pop();
            trailing = true;
        } else {
            kept.push(segment);
        }
    }
    if path.last() == Some(&SLASH) {
        trailing = true;
    }
    let mut out = Vec::with_capacity(path.len());
    if absolute {
        out.push(SLASH);
    } else if kept.first().is_some_and(|first| first.contains(&COLON)) {
        out.extend_from_slice(&[DOT, SLASH]);
    }
    for (index, segment) in kept.iter().enumerate() {
        if index > 0 {
            out.push(SLASH);
        }
        out.extend_from_slice(segment);
    }
    if trailing && !kept.is_empty() {
        out.push(SLASH);
    }
    out
}

impl Uri {
    /// The text of a constructed URI: `scheme:`, then the opaque part, or
    /// `//` and the authority (a server's re-rendered from its parts, a
    /// registry's as written; an absent or empty one not at all), the
    /// path and `?query`; then `#fragment`.
    fn render(&mut self) {
        let mut out = Vec::new();
        if let Some(scheme) = &self.scheme {
            out.extend_from_slice(scheme);
            out.push(COLON);
        }
        if self.opaque {
            out.extend_from_slice(&self.scheme_specific_part);
        } else {
            if let Some(server) = &self.server {
                out.extend_from_slice(&[SLASH, SLASH]);
                if let Some(user_info) = &server.user_info {
                    out.extend_from_slice(user_info);
                    out.push(u16::from(b'@'));
                }
                out.extend_from_slice(&server.host);
                if server.port != -1 {
                    out.extend(format!(":{}", server.port).encode_utf16());
                }
            } else if let Some(authority) = &self.authority {
                out.extend_from_slice(&[SLASH, SLASH]);
                out.extend_from_slice(authority);
            }
            if let Some(path) = &self.path {
                out.extend_from_slice(path);
            }
            if let Some(query) = &self.query {
                out.push(u16::from(b'?'));
                out.extend_from_slice(query);
            }
        }
        if let Some(fragment) = &self.fragment {
            out.push(u16::from(b'#'));
            out.extend_from_slice(fragment);
        }
        self.text = out;
    }

    /// A hierarchical URI built from these parts and rendered.
    fn constructed(
        scheme: Option<Vec<u16>>,
        authority: (Option<Vec<u16>>, Option<super::uri::Server>),
        path: Vec<u16>,
        query: Option<Vec<u16>>,
        fragment: Option<Vec<u16>>,
    ) -> Self {
        let mut uri = Self {
            scheme,
            scheme_specific_part: Vec::new(),
            opaque: false,
            authority: authority.0,
            server: authority.1,
            path: Some(path),
            query,
            fragment,
            text: Vec::new(),
        };
        uri.render();
        uri
    }

    #[cfg(test)]
    /// `normalize()`.
    pub(crate) fn normalize(&self) -> Self {
        let Some(path) = self.path.as_ref().filter(|path| !path.is_empty()) else {
            return self.clone();
        };
        let normalized = normalize_path(path);
        if normalized == *path {
            return self.clone();
        }
        Self::constructed(
            self.scheme.clone(),
            (self.authority.clone(), self.server.clone()),
            normalized,
            self.query.clone(),
            self.fragment.clone(),
        )
    }

    /// `this.resolve(child)`.
    pub(crate) fn resolve(&self, child: &Self) -> Self {
        if child.opaque || child.scheme.is_some() || self.opaque {
            return child.clone();
        }
        let child_path = child.path.as_deref().unwrap_or_default();
        let fragment_only = child.fragment.is_some()
            && child_path.is_empty()
            && child.authority.is_none()
            && child.query.is_none();
        if fragment_only {
            if self.fragment == child.fragment {
                return self.clone();
            }
            return Self::constructed(
                self.scheme.clone(),
                (self.authority.clone(), self.server.clone()),
                self.path.clone().unwrap_or_default(),
                self.query.clone(),
                child.fragment.clone(),
            );
        }
        let (authority, path) = if child.authority.is_some() {
            (
                (child.authority.clone(), child.server.clone()),
                child_path.to_vec(),
            )
        } else {
            let path = if child_path.first() == Some(&SLASH) {
                child_path.to_vec()
            } else {
                merge(
                    self.path.as_deref().unwrap_or_default(),
                    child_path,
                    self.is_absolute(),
                )
            };
            ((self.authority.clone(), self.server.clone()), path)
        };
        Self::constructed(
            self.scheme.clone(),
            authority,
            path,
            child.query.clone(),
            child.fragment.clone(),
        )
    }

    #[cfg(test)]
    /// `getSchemeSpecificPart()`.
    pub(crate) fn decoded_scheme_specific_part(&self) -> Vec<u16> {
        decode(&self.scheme_specific_part, true)
    }

    #[cfg(test)]
    /// `getAuthority()`.
    pub(crate) fn decoded_authority(&self) -> Option<Vec<u16>> {
        self.authority.as_ref().map(|raw| decode(raw, true))
    }

    #[cfg(test)]
    /// `getUserInfo()`.
    pub(crate) fn decoded_user_info(&self) -> Option<Vec<u16>> {
        self.user_info().map(|raw| decode(raw, false))
    }

    /// `getPath()`.
    pub(crate) fn decoded_path(&self) -> Option<Vec<u16>> {
        self.path.as_ref().map(|raw| decode(raw, false))
    }

    #[cfg(test)]
    /// `getQuery()`.
    pub(crate) fn decoded_query(&self) -> Option<Vec<u16>> {
        self.query.as_ref().map(|raw| decode(raw, false))
    }

    #[cfg(test)]
    /// `getFragment()`.
    pub(crate) fn decoded_fragment(&self) -> Option<Vec<u16>> {
        self.fragment.as_ref().map(|raw| decode(raw, false))
    }

    #[cfg(test)]
    /// `toASCIIString()`.
    pub(crate) fn to_ascii_string(&self) -> Result<Vec<u16>, UnpairedSurrogate> {
        to_ascii(&self.text)
    }
}

/// The path a relative `child` path takes against the `base` path: all of
/// `base` up to its last `/` followed by `child`, normalised. When `base`
/// has no `/`, the merge is `child` itself, rooted when the base has a
/// scheme.
fn merge(base: &[u16], child: &[u16], absolute: bool) -> Vec<u16> {
    let mut merged = Vec::with_capacity(base.len() + child.len() + 1);
    match base.iter().rposition(|&unit| unit == SLASH) {
        Some(slash) => merged.extend_from_slice(&base[..=slash]),
        None if absolute && !child.is_empty() => merged.push(SLASH),
        None => {}
    }
    merged.extend_from_slice(child);
    normalize_path(&merged)
}
