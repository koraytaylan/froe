//! `MediaType` (tika-core 1.28.5) as the type registry uses it: parsed
//! from the names `tika-mimetypes.xml` and the detectors give, and equal
//! exactly when their `toString` forms are.

use std::collections::BTreeMap;
use std::fmt;

/// A parsed media type: `type/subtype` lower-cased, and its parameters
/// sorted by their lower-cased names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MediaType {
    /// `type/subtype`.
    pub(super) base: String,
    /// The parameters, by name.
    pub(super) parameters: BTreeMap<String, String>,
}

impl MediaType {
    /// `MediaType.parse`: the simple-name fast path, else `TYPE_PATTERN`
    /// (`\s*TOKEN\s*/\s*TOKEN\s*($|;.*)`). `CHARSET_FIRST_PATTERN` is
    /// never needed: no name froe parses starts with a parameter.
    pub(super) fn parse(name: &str) -> Option<Self> {
        let slash = name.find('/')?;
        if is_simple(&name[..slash]) && is_simple(&name[slash + 1..]) {
            return Some(Self {
                base: name.to_owned(),
                parameters: BTreeMap::new(),
            });
        }
        let rest = name.trim_start_matches(is_space);
        let type_end = rest.find(|c| !is_token(c)).unwrap_or(rest.len());
        let (kind, rest) = rest.split_at(type_end);
        let rest = rest.trim_start_matches(is_space).strip_prefix('/')?;
        let rest = rest.trim_start_matches(is_space);
        let subtype_end = rest.find(|c| !is_token(c)).unwrap_or(rest.len());
        let (subtype, rest) = rest.split_at(subtype_end);
        if kind.is_empty() || subtype.is_empty() {
            return None;
        }
        let rest = rest.trim_start_matches(is_space);
        let parameters = if rest.is_empty() {
            BTreeMap::new()
        } else {
            parse_parameters(rest.strip_prefix(';')?)
        };
        Some(Self::new(kind, subtype, parameters))
    }

    /// `new MediaType(type, subtype, parameters)`.
    fn new(kind: &str, subtype: &str, parameters: BTreeMap<String, String>) -> Self {
        Self {
            base: format!(
                "{}/{}",
                kind.trim().to_ascii_lowercase(),
                subtype.trim().to_ascii_lowercase()
            ),
            parameters: parameters
                .into_iter()
                .map(|(key, value)| (key.trim().to_ascii_lowercase(), value))
                .collect(),
        }
    }

    /// `getType`.
    pub(super) fn kind(&self) -> &str {
        self.base.split_once('/').map_or("", |(kind, _)| kind)
    }

    /// `getSubtype`.
    pub(super) fn subtype(&self) -> &str {
        self.base.split_once('/').map_or("", |(_, subtype)| subtype)
    }

    /// `hasParameters`.
    pub(super) fn has_parameters(&self) -> bool {
        !self.parameters.is_empty()
    }

    /// `new MediaType(canonical, parameters)`: the canonical type with
    /// these parameters added to its own.
    pub(super) fn with_parameters(canonical: &Self, parameters: &BTreeMap<String, String>) -> Self {
        let mut union = canonical.parameters.clone();
        union.extend(
            parameters
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        Self {
            base: canonical.base.clone(),
            parameters: union,
        }
    }
}

impl fmt::Display for MediaType {
    /// `toString`: a quoted value escapes `SPECIAL` characters.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.base)?;
        for (key, value) in &self.parameters {
            write!(formatter, "; {key}=")?;
            if value.chars().any(|c| is_special(c) || is_space(c)) {
                formatter.write_str("\"")?;
                for c in value.chars() {
                    if is_special(c) {
                        formatter.write_str("\\")?;
                    }
                    write!(formatter, "{c}")?;
                }
                formatter.write_str("\"")?;
            } else {
                formatter.write_str(value)?;
            }
        }
        Ok(())
    }
}

/// `MediaType.parseParameters`.
fn parse_parameters(mut rest: &str) -> BTreeMap<String, String> {
    let mut parameters = BTreeMap::new();
    while !rest.is_empty() {
        let (mut key, next) = rest.split_once(';').unwrap_or((rest, ""));
        rest = next;
        let mut value = "";
        if let Some((name, after)) = key.split_once('=') {
            key = name;
            value = after;
        }
        let key = key.trim();
        if !key.is_empty() {
            parameters.insert(key.to_owned(), unquote(value.trim()).to_owned());
        }
    }
    parameters
}

/// `MediaType.unquote`.
fn unquote(value: &str) -> &str {
    value
        .trim_start_matches(['"', '\''])
        .trim_end_matches(['"', '\''])
}

/// `MediaType.isSimpleName`.
fn is_simple(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| matches!(b, b'-' | b'+' | b'.' | b'_' | b'0'..=b'9' | b'a'..=b'z'))
}

/// `\s`.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\u{B}' | '\u{C}' | '\r')
}

/// `SPECIAL`.
fn is_special(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '<' | '>' | '@' | ',' | ';' | ':' | '\\' | '"' | '/' | '[' | ']' | '?' | '='
    )
}

/// `VALID_CHARS`: neither special nor whitespace nor `\c\` (U+001C).
fn is_token(c: char) -> bool {
    !is_special(c) && !is_space(c) && c != '\u{1C}'
}
