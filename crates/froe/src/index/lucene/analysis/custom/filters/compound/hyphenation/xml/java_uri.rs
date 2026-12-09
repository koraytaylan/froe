//! `java.net.URI`, as far as `expandSystemIdStrictOff1` uses it: the
//! RFC 2396 parse (which, unlike Xerces' `URI`, takes non-ASCII
//! characters), `resolve` against a base, `normalize`'s path rewriting and
//! `toString`. Authorities other than a plain host name are refused.

use super::super::super::super::super::jdk_character;

/// Why a spec does not parse.
#[derive(Debug)]
pub(super) enum JavaUriError {
    /// `URISyntaxException`.
    Syntax,
    /// What the port does not reproduce.
    Refused(String),
}

/// A parsed URI.
#[derive(Debug)]
pub(super) struct JavaUri {
    /// The scheme.
    pub(super) scheme: Option<String>,
    /// A plain host-name authority (`None` also for the empty one).
    authority: Option<String>,
    /// Whether the scheme-specific part does not start with `/`.
    opaque: bool,
    /// The path.
    path: String,
    /// The query.
    query: Option<String>,
    /// The fragment.
    fragment: Option<String>,
    /// The spec parsed, which `toString` returns unchanged.
    input: String,
}

/// RFC 2396 `unreserved`.
fn is_unreserved(unit: char) -> bool {
    unit.is_ascii_alphanumeric() || "-_.!~*'()".contains(unit)
}

/// `pchar` and `/`, `;`.
fn is_path(unit: char) -> bool {
    is_unreserved(unit) || ":@&=+$,;/".contains(unit)
}

/// `uric`.
fn is_uric(unit: char) -> bool {
    is_unreserved(unit) || ";/?:@&=+$,[]".contains(unit)
}

/// `scanEscape`'s "other" category: above U+0080, neither a space
/// separator nor an ISO control.
fn is_other(unit: char) -> bool {
    let point = u32::from(unit);
    point > 0x80
        && !(0x7F..=0x9F).contains(&point)
        && !matches!(jdk_character::general_category(point), 12..=14)
}

/// Whether `chars` hold only characters `valid` takes, escapes or others.
fn check(chars: &[char], valid: fn(char) -> bool) -> Result<(), JavaUriError> {
    let mut index = 0;
    while index < chars.len() {
        let unit = chars[index];
        if unit == '%' {
            let pair = chars.get(index + 1..index + 3);
            if !pair.is_some_and(|pair| pair.iter().all(char::is_ascii_hexdigit)) {
                return Err(JavaUriError::Syntax);
            }
            index += 3;
        } else if valid(unit) || is_other(unit) {
            index += 1;
        } else {
            return Err(JavaUriError::Syntax);
        }
    }
    Ok(())
}

/// The first index at or after `start` holding one of `stops`.
fn find(chars: &[char], start: usize, stops: &str) -> usize {
    chars[start..]
        .iter()
        .position(|&unit| stops.contains(unit))
        .map_or(chars.len(), |at| at + start)
}

impl JavaUri {
    /// `new URI(spec)`.
    pub(super) fn parse(spec: &str) -> Result<Self, JavaUriError> {
        let chars: Vec<char> = spec.chars().collect();
        let mut uri = Self {
            scheme: None,
            authority: None,
            opaque: false,
            path: String::new(),
            query: None,
            fragment: None,
            input: spec.to_owned(),
        };
        let first_stop = find(&chars, 0, "/?#:");
        let mut at = 0;
        if chars.get(first_stop) == Some(&':') {
            let scheme = &chars[..first_stop];
            let valid = scheme.first().is_some_and(char::is_ascii_alphabetic)
                && scheme[1..]
                    .iter()
                    .all(|&unit| unit.is_ascii_alphanumeric() || "+-.".contains(unit));
            if !valid {
                return Err(JavaUriError::Syntax);
            }
            uri.scheme = Some(scheme.iter().collect());
            at = first_stop + 1;
            if chars.get(at) != Some(&'/') {
                let end = find(&chars, at, "#");
                if end <= at {
                    return Err(JavaUriError::Syntax);
                }
                check(&chars[at..end], is_uric)?;
                uri.opaque = true;
                uri.path = chars[at..end].iter().collect();
                at = end;
            }
        }
        if !uri.opaque {
            at = uri.hierarchical(&chars, at)?;
        }
        if chars.get(at) == Some(&'#') {
            check(&chars[at + 1..], is_uric)?;
            uri.fragment = Some(chars[at + 1..].iter().collect());
        }
        Ok(uri)
    }

    /// `parseHierarchical`: authority, path and query from `start`.
    fn hierarchical(&mut self, chars: &[char], start: usize) -> Result<usize, JavaUriError> {
        let mut at = start;
        if chars.get(at) == Some(&'/') && chars.get(at + 1) == Some(&'/') {
            at += 2;
            let end = find(chars, at, "/?#");
            if end > at {
                let authority: String = chars[at..end].iter().collect();
                let plain = authority.split('.').all(|label| {
                    !label.is_empty()
                        && label
                            .chars()
                            .all(|unit| unit.is_ascii_alphanumeric() || unit == '-')
                }) && !authority.starts_with('-')
                    && !authority.ends_with('-');
                let numeric = authority
                    .rsplit('.')
                    .next()
                    .is_some_and(|label| label.starts_with(|unit: char| unit.is_ascii_digit()));
                if !plain || numeric {
                    return Err(JavaUriError::Refused(format!("the authority {authority}")));
                }
                self.authority = Some(authority);
            } else if end >= chars.len() {
                return Err(JavaUriError::Syntax);
            }
            at = end;
        }
        let end = find(chars, at, "?#");
        check(&chars[at..end], is_path)?;
        self.path = chars[at..end].iter().collect();
        at = end;
        if chars.get(at) == Some(&'?') {
            let end = find(chars, at + 1, "#");
            check(&chars[at + 1..end], is_uric)?;
            self.query = Some(chars[at + 1..end].iter().collect());
            at = end;
        }
        Ok(at)
    }

    /// `base.resolve(this).toString()`.
    pub(super) fn resolve_against(&self, base: &Self) -> String {
        if self.opaque || base.opaque || self.scheme.is_some() {
            return self.input.clone();
        }
        let lone_fragment = self.authority.is_none()
            && self.path.is_empty()
            && self.fragment.is_some()
            && self.query.is_none();
        if lone_fragment {
            if base.fragment == self.fragment {
                return base.input.clone();
            }
            return render(
                base.scheme.as_deref(),
                base.authority.as_deref(),
                &base.path,
                base.query.as_deref(),
                self.fragment.as_deref(),
            );
        }
        let (authority, path) = if self.authority.is_some() {
            (self.authority.as_deref(), self.path.clone())
        } else if self.path.starts_with('/') {
            (base.authority.as_deref(), self.path.clone())
        } else {
            (
                base.authority.as_deref(),
                resolve_path(&base.path, &self.path, base.scheme.is_some()),
            )
        };
        render(
            base.scheme.as_deref(),
            authority,
            &path,
            self.query.as_deref(),
            self.fragment.as_deref(),
        )
    }
}

/// `defineString` for a hierarchical URI.
fn render(
    scheme: Option<&str>,
    authority: Option<&str>,
    path: &str,
    query: Option<&str>,
    fragment: Option<&str>,
) -> String {
    let mut out = String::new();
    if let Some(scheme) = scheme {
        out.push_str(scheme);
        out.push(':');
    }
    if let Some(authority) = authority {
        out.push_str("//");
        out.push_str(authority);
    }
    out.push_str(path);
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// `resolvePath`.
fn resolve_path(base: &str, child: &str, absolute: bool) -> String {
    let slash = base.rfind('/');
    let path = match slash {
        Some(slash) => format!("{}{child}", &base[..=slash]),
        None if child.is_empty() => String::new(),
        None if absolute => format!("/{child}"),
        None => child.to_owned(),
    };
    normalize(&path)
}

/// `normalize(String)`: redundant slashes, `.` segments and `..` after a
/// segment that is not `..` removed; a relative path whose first segment
/// holds a colon gets a leading `.` segment.
fn normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    // Each segment with whether a slash followed it.
    let mut segments: Vec<(&str, bool)> = Vec::new();
    let trimmed = path.trim_start_matches('/');
    let mut rest = trimmed;
    while !rest.is_empty() {
        let end = rest.find('/').unwrap_or(rest.len());
        let followed = end < rest.len();
        segments.push((&rest[..end], followed));
        rest = rest[end..].trim_start_matches('/');
    }
    let mut kept: Vec<Option<(&str, bool)>> = segments.iter().copied().map(Some).collect();
    for index in 0..kept.len() {
        match kept[index].map(|(text, _)| text) {
            Some(".") => kept[index] = None,
            Some("..") => {
                let previous = (0..index).rev().find(|&at| kept[at].is_some());
                if let Some(previous) = previous
                    && kept[previous].is_some_and(|(text, _)| text != "..")
                {
                    kept[previous] = None;
                    kept[index] = None;
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    if absolute {
        out.push('/');
    } else if segments
        .first()
        .is_some_and(|_| kept.first().is_some_and(Option::is_none))
    {
        let first = kept.iter().flatten().next();
        if first.is_some_and(|(text, _)| text.contains(':')) {
            out.push_str("./");
        }
    }
    for (text, followed) in kept.into_iter().flatten() {
        out.push_str(text);
        if followed {
            out.push('/');
        }
    }
    out
}
