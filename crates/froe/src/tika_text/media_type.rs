//! Tika 1.28.5's `org.apache.tika.mime.MediaType`, as far as the text path
//! parses and prints it: `parse` (its simple-name fast path and
//! `TYPE_PATTERN`), the parameter map and `toString`.

use std::collections::BTreeMap;

/// A parsed media type: lower-cased type and subtype, and its parameters
/// with lower-cased names (a `TreeMap`, printed in key order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MediaType {
    kind: String,
    subtype: String,
    parameters: BTreeMap<String, String>,
}

/// `\s` in a Java pattern.
fn java_space(unit: char) -> bool {
    matches!(unit, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// `VALID_CHARS`: anything but control-`\`, the specials and `\s`.
fn valid(unit: char) -> bool {
    !java_space(unit)
        && !matches!(
            unit,
            '\u{1c}'
                | '('
                | ')'
                | '<'
                | '>'
                | '@'
                | ','
                | ';'
                | ':'
                | '\\'
                | '"'
                | '/'
                | '['
                | ']'
                | '?'
                | '='
        )
}

/// `SPECIAL`.
fn special(unit: char) -> bool {
    matches!(
        unit,
        '(' | ')' | '<' | '>' | '@' | ',' | ';' | ':' | '\\' | '"' | '/' | '[' | ']' | '?' | '='
    )
}

/// `isSimpleName`.
fn simple_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|unit| matches!(unit, '-' | '+' | '.' | '_' | '0'..='9' | 'a'..='z'))
}

/// `String.trim()`: every char up to U+0020 off both ends.
pub(crate) fn java_trim(text: &str) -> &str {
    text.trim_matches(|unit: char| unit <= ' ')
}

/// `unquote`.
fn unquote(mut text: &str) -> &str {
    while let Some(rest) = text.strip_prefix(['"', '\'']) {
        text = rest;
    }
    while let Some(rest) = text.strip_suffix(['"', '\'']) {
        text = rest;
    }
    text
}

/// `parseParameters`.
fn parse_parameters(mut text: &str) -> Vec<(String, String)> {
    let mut parameters = Vec::new();
    while !text.is_empty() {
        let mut key = text;
        if let Some(semicolon) = text.find(';') {
            key = &text[..semicolon];
            text = &text[semicolon + 1..];
        } else {
            text = "";
        }
        let mut value = "";
        if let Some(equals) = key.find('=') {
            value = &key[equals + 1..];
            key = &key[..equals];
        }
        let key = java_trim(key);
        if !key.is_empty() {
            // `MediaType::new` collects into a `BTreeMap`, so a repeated key
            // keeps its last value in O(P log P).
            parameters.push((key.to_owned(), unquote(java_trim(value)).to_owned()));
        }
    }
    parameters
}

/// Skips Java `\s` from `at`.
fn skip_space(text: &[char], mut at: usize) -> usize {
    while at < text.len() && java_space(text[at]) {
        at += 1;
    }
    at
}

/// A run of `VALID_CHARS` from `at`, if non-empty: its end.
fn valid_run(text: &[char], at: usize) -> Option<usize> {
    let mut end = at;
    while end < text.len() && valid(text[end]) {
        end += 1;
    }
    (end > at).then_some(end)
}

impl MediaType {
    /// `new MediaType(type, subtype, parameters)`.
    fn new(kind: &str, subtype: &str, parameters: Vec<(String, String)>) -> Self {
        let parameters = parameters
            .into_iter()
            .map(|(key, value)| (java_trim(&key).to_lowercase(), value))
            .collect();
        Self {
            kind: java_trim(kind).to_lowercase(),
            subtype: java_trim(subtype).to_lowercase(),
            parameters,
        }
    }

    /// `MediaType.parse(string)`, but for `CHARSET_FIRST_PATTERN`
    /// (`charset=…; type/subtype`), whose result always carries a
    /// charset and so is never a type the text path takes: `None` for it
    /// as for a string that does not parse.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let slash = text.find('/')?;
        if simple_name(&text[..slash]) && simple_name(&text[slash + 1..]) {
            return Some(Self::new(&text[..slash], &text[slash + 1..], Vec::new()));
        }
        // `(?s)\s*(V+)\s*/\s*(V+)\s*($|;.*)`, matched whole.
        let chars: Vec<char> = text.chars().collect();
        let start = skip_space(&chars, 0);
        let kind_end = valid_run(&chars, start)?;
        let at = skip_space(&chars, kind_end);
        if chars.get(at) != Some(&'/') {
            return None;
        }
        let subtype_start = skip_space(&chars, at + 1);
        let subtype_end = valid_run(&chars, subtype_start)?;
        let rest = skip_space(&chars, subtype_end);
        if rest < chars.len() && chars[rest] != ';' {
            return None;
        }
        let kind: String = chars[start..kind_end].iter().collect();
        let subtype: String = chars[subtype_start..subtype_end].iter().collect();
        let parameters: String = chars[rest..].iter().collect();
        Some(Self::new(&kind, &subtype, parse_parameters(&parameters)))
    }

    /// `MediaType.parse(string)`, `CHARSET_FIRST_PATTERN` included:
    /// `(?is)\s*(charset\s*=\s*[^\c;\s]+)\s*;\s*(V+)\s*/\s*(V+)\s*`, matched
    /// whole, whose `[^\c;\s]` excludes `\c;` (U+007B) and `\s` but not
    /// `;`, so the greedy value backtracks to the last `;` the rest
    /// matches after.
    pub(crate) fn parse_any(text: &str) -> Option<Self> {
        if let Some(parsed) = Self::parse(text) {
            return Some(parsed);
        }
        let chars: Vec<char> = text.chars().collect();
        let start = skip_space(&chars, 0);
        let keyword: Vec<char> = "charset".chars().collect();
        let word = chars.get(start..start + keyword.len())?;
        if !word
            .iter()
            .zip(&keyword)
            .all(|(unit, expected)| unit.eq_ignore_ascii_case(expected))
        {
            return None;
        }
        let at = skip_space(&chars, start + keyword.len());
        if chars.get(at) != Some(&'=') {
            return None;
        }
        let value_start = skip_space(&chars, at + 1);
        let mut longest = value_start;
        while longest < chars.len() && chars[longest] != '{' && !java_space(chars[longest]) {
            longest += 1;
        }
        // The rest after the group: `\s*;\s*(V+)\s*/\s*(V+)\s*` to the end.
        let rest = |from: usize| -> Option<(usize, usize, usize, usize)> {
            let at = skip_space(&chars, from);
            if chars.get(at) != Some(&';') {
                return None;
            }
            let kind_start = skip_space(&chars, at + 1);
            let kind_end = valid_run(&chars, kind_start)?;
            let at = skip_space(&chars, kind_end);
            if chars.get(at) != Some(&'/') {
                return None;
            }
            let subtype_start = skip_space(&chars, at + 1);
            let subtype_end = valid_run(&chars, subtype_start)?;
            (skip_space(&chars, subtype_end) == chars.len()).then_some((
                kind_start,
                kind_end,
                subtype_start,
                subtype_end,
            ))
        };
        (value_start + 1..=longest).rev().find_map(|end| {
            let (kind_start, kind_end, subtype_start, subtype_end) = rest(end)?;
            let group: String = chars[start..end].iter().collect();
            let kind: String = chars[kind_start..kind_end].iter().collect();
            let subtype: String = chars[subtype_start..subtype_end].iter().collect();
            Some(Self::new(&kind, &subtype, parse_parameters(&group)))
        })
    }

    /// Whether this is `kind/subtype` with no parameters.
    pub(crate) fn is(&self, kind: &str, subtype: &str) -> bool {
        self.kind == kind && self.subtype == subtype && self.parameters.is_empty()
    }

    /// Whether `getBaseType()` is `kind/subtype`, whatever the parameters.
    pub(crate) fn has_base(&self, kind: &str, subtype: &str) -> bool {
        self.kind == kind && self.subtype == subtype
    }

    /// `getParameters().get(name)`.
    pub(crate) fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters.get(name).map(String::as_str)
    }

    /// `new MediaType(this, Map.of(name, value))`.
    pub(crate) fn with_parameter(&self, name: &str, value: &str) -> Self {
        let mut parameters = self.parameters.clone();
        parameters.insert(name.to_lowercase(), value.to_owned());
        Self {
            kind: self.kind.clone(),
            subtype: self.subtype.clone(),
            parameters,
        }
    }
}

impl std::fmt::Display for MediaType {
    /// `toString()`: parameters in key order, a value with a special
    /// character or whitespace quoted with its specials escaped.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}/{}", self.kind, self.subtype)?;
        for (key, value) in &self.parameters {
            write!(out, "; {key}=")?;
            if value.chars().any(|unit| special(unit) || java_space(unit)) {
                out.write_str("\"")?;
                for unit in value.chars() {
                    if special(unit) {
                        out.write_str("\\")?;
                    }
                    write!(out, "{unit}")?;
                }
                out.write_str("\"")?;
            } else {
                out.write_str(value)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::MediaType;

    #[test]
    fn parses_and_prints_as_tika_does() {
        let parsed =
            MediaType::parse(" Text/Plain ; Charset = \"UTF-8\" ;delimiter=comma").expect("parses");
        assert_eq!(
            parsed.to_string(),
            "text/plain; charset=UTF-8; delimiter=comma"
        );
        assert_eq!(parsed.parameter("charset"), Some("UTF-8"));
        assert!(
            MediaType::parse("Text/Plain")
                .expect("parses")
                .is("text", "plain")
        );
        assert_eq!(
            MediaType::parse("text/plain").expect("parses").to_string(),
            "text/plain"
        );
        assert_eq!(MediaType::parse("text"), None);
        assert_eq!(MediaType::parse("text/plain x"), None);
        let quoted = MediaType::parse("text/plain")
            .expect("parses")
            .with_parameter("x", "a b;c");
        assert_eq!(quoted.to_string(), "text/plain; x=\"a b\\;c\"");
    }

    #[test]
    fn many_parameters_parse_quickly_with_last_wins_duplicates() {
        use std::fmt::Write as _;

        let count = 10_000_usize;
        let mut raw = String::from("text/plain");
        for i in 0..count {
            let _ = write!(raw, "; k{i}=v{i}");
        }
        raw.push_str("; k0=override; K1=\"override1\"");

        let parsed = MediaType::parse(&raw).expect("parses");
        assert_eq!(parsed.parameters.len(), count);
        assert_eq!(parsed.parameter("k0"), Some("override"));
        assert_eq!(parsed.parameter("k1"), Some("override1"));
        assert_eq!(parsed.parameter("k9999"), Some("v9999"));
    }
}
