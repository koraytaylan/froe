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
    /// (`\s*TOKEN\s*/\s*TOKEN\s*($|;.*)`), else `CHARSET_FIRST_PATTERN`
    /// (`(?is)\s*(charset\s*=\s*[^\c;\s]+)\s*;\s*TOKEN\s*/\s*TOKEN\s*`,
    /// whose class reads `\c;` as U+007B).
    pub(super) fn parse(name: &str) -> Option<Self> {
        let slash = name.find('/')?;
        if is_simple(&name[..slash]) && is_simple(&name[slash + 1..]) {
            return Some(Self {
                base: name.to_owned(),
                parameters: BTreeMap::new(),
            });
        }
        Self::parse_type_first(name).or_else(|| Self::parse_charset_first(name))
    }

    /// `TYPE_PATTERN`.
    fn parse_type_first(name: &str) -> Option<Self> {
        let (kind, subtype, rest) = type_and_subtype(name.trim_start_matches(is_space))?;
        let parameters = if rest.is_empty() {
            Vec::new()
        } else {
            parse_parameters(rest.strip_prefix(';')?)
        };
        Some(Self::new(kind, subtype, parameters))
    }

    /// `CHARSET_FIRST_PATTERN`. The greedy value runs to the first `{` or
    /// space; backtracking tries the whole run, then each `;` inside it
    /// from the last.
    fn parse_charset_first(name: &str) -> Option<Self> {
        let whole = name.trim_start_matches(is_space);
        if !whole
            .get(..7)
            .is_some_and(|head| head.eq_ignore_ascii_case("charset"))
        {
            return None;
        }
        let value = whole[7..]
            .trim_start_matches(is_space)
            .strip_prefix('=')?
            .trim_start_matches(is_space);
        let run = value
            .find(|c: char| c == '{' || is_space(c))
            .unwrap_or(value.len());
        let mut ends = vec![run];
        ends.extend(
            value[..run]
                .match_indices(';')
                .map(|(at, _)| at)
                .filter(|&at| at > 0)
                .rev(),
        );
        ends.into_iter()
            .filter(|&end| end > 0)
            .find_map(|end| Self::charset_then_type(whole, value, end))
    }

    /// The charset-first match whose value (`value`, a suffix of `whole`)
    /// ends at `end`.
    fn charset_then_type(whole: &str, value: &str, end: usize) -> Option<Self> {
        let parameter = &whole[..whole.len() - value.len() + end];
        let rest = value[end..]
            .trim_start_matches(is_space)
            .strip_prefix(';')?
            .trim_start_matches(is_space);
        let (kind, subtype, rest) = type_and_subtype(rest)?;
        if !rest.is_empty() {
            return None;
        }
        Some(Self::new(kind, subtype, parse_parameters(parameter)))
    }

    /// `new MediaType(type, subtype, parameters)`: the names trimmed and
    /// lower-cased, the parameters taken in the `HashMap`'s iteration
    /// order by their trimmed lower-cased names, a later one replacing an
    /// earlier.
    fn new(kind: &str, subtype: &str, parameters: Vec<(String, String)>) -> Self {
        Self {
            base: format!(
                "{}/{}",
                java_trim(kind).to_lowercase(),
                java_trim(subtype).to_lowercase()
            ),
            parameters: parameters
                .into_iter()
                .map(|(key, value)| (java_trim(&key).to_lowercase(), value))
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

/// `TOKEN\s*/\s*TOKEN\s*` at the start of `rest`: the type, the subtype
/// and what follows the spaces after it.
fn type_and_subtype(rest: &str) -> Option<(&str, &str, &str)> {
    let type_end = rest.find(|c| !is_token(c)).unwrap_or(rest.len());
    let (kind, rest) = rest.split_at(type_end);
    let rest = rest.trim_start_matches(is_space).strip_prefix('/')?;
    let rest = rest.trim_start_matches(is_space);
    let subtype_end = rest.find(|c| !is_token(c)).unwrap_or(rest.len());
    let (subtype, rest) = rest.split_at(subtype_end);
    if kind.is_empty() || subtype.is_empty() {
        return None;
    }
    Some((kind, subtype, rest.trim_start_matches(is_space)))
}

/// `MediaType.parseParameters`: its `HashMap`'s entries, in iteration
/// order.
fn parse_parameters(mut rest: &str) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut order = crate::tika::jlang::HashMapOrder::default();
    while !rest.is_empty() {
        let (mut key, next) = rest.split_once(';').unwrap_or((rest, ""));
        rest = next;
        let mut value = "";
        if let Some((name, after)) = key.split_once('=') {
            key = name;
            value = after;
        }
        let key = java_trim(key);
        if !key.is_empty() {
            let value = unquote(java_trim(value)).to_owned();
            let units: Vec<u16> = key.encode_utf16().collect();
            match order.put(&units, entries.len(), |other| entries[other].0 == key) {
                Some(existing) => entries[existing].1 = value,
                None => entries.push((key.to_owned(), value)),
            }
        }
    }
    order.order().map_or(entries.clone(), |indices| {
        indices
            .into_iter()
            .map(|index| entries[index].clone())
            .collect()
    })
}

/// `String.trim`: every character at or below U+0020.
fn java_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c <= ' ')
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
