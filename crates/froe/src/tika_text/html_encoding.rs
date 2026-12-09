//! `org.apache.tika.parser.html.HtmlEncodingDetector` (tika-parsers
//! 1.28.5) and the `org.apache.tika.utils.CharsetUtils` it resolves names
//! with (tika-core 1.28.5; ICU4J is not in the image, so its branches are
//! dead).
//!
//! The detector's two patterns are matched by hand, over the head of the
//! stream decoded as US-ASCII (each byte from `0x80` a U+FFFD):
//!
//! * `HTTP_META_PATTERN` `(?is)<\s*meta(?:/|\s+)([^<>]+)`;
//! * `FLEXIBLE_CHARSET_ATTR_PATTERN`
//!   `(?is)\bcharset\s*=\s*(?:['"]\s*)?([-_:\.a-z0-9]+)`;
//!
//! first over the head with `<!--.*?(-->|$)` replaced by a space, then over
//! the head as read.

use crate::java_charset::Charset;

/// `DEFAULT_MARK_LIMIT`: how many bytes the detector reads.
pub(crate) const MARK_LIMIT: usize = 8192;

/// `StandardCharsets_unsupported_by_IANA.txt` from the image's
/// tika-parsers jar, lower-cased: names the detector skips.
const UNSUPPORTED_BY_IANA: &[&str] = &[
    "646",
    "737",
    "775",
    "813",
    "819",
    "858",
    "874",
    "8859_1",
    "8859_13",
    "8859_15",
    "8859_2",
    "8859_4",
    "8859_5",
    "8859_7",
    "8859_9",
    "912",
    "914",
    "915",
    "920",
    "923",
    "ansi-1251",
    "ascii",
    "ascii7",
    "cesu8",
    "cp1250",
    "cp1251",
    "cp1252",
    "cp1253",
    "cp1254",
    "cp1257",
    "cp5346",
    "cp5347",
    "cp5348",
    "cp5349",
    "cp5350",
    "cp5353",
    "cp737",
    "cp813",
    "cp858",
    "cp874",
    "cp912",
    "cp914",
    "cp915",
    "cp920",
    "cp923",
    "csibm862",
    "csisolatin0",
    "csisolatin9",
    "cspcp855",
    "default",
    "ibm-437",
    "ibm-737",
    "ibm-775",
    "ibm-813",
    "ibm-819",
    "ibm-850",
    "ibm-852",
    "ibm-855",
    "ibm-857",
    "ibm-862",
    "ibm-866",
    "ibm-874",
    "ibm-912",
    "ibm-914",
    "ibm-915",
    "ibm-920",
    "ibm-923",
    "ibm737",
    "ibm813",
    "ibm874",
    "ibm912",
    "ibm914",
    "ibm915",
    "ibm920",
    "ibm923",
    "iso8859-1",
    "iso8859-13",
    "iso8859-15",
    "iso8859-2",
    "iso8859-4",
    "iso8859-5",
    "iso8859-7",
    "iso8859-9",
    "iso8859_1",
    "iso8859_13",
    "iso8859_15",
    "iso8859_15_fdis",
    "iso8859_2",
    "iso8859_4",
    "iso8859_5",
    "iso8859_7",
    "iso8859_9",
    "iso_8859-13",
    "iso_8859_1",
    "koi8",
    "koi8_r",
    "koi8_u",
    "l9",
    "latin0",
    "latin9",
    "sun_eu_greek",
    "unicode",
    "unicode-1-1-utf-8",
    "unicodebig",
    "unicodebigunmarked",
    "unicodelittle",
    "unicodelittleunmarked",
    "utf-32be-bom",
    "utf-32le-bom",
    "utf16",
    "utf32",
    "utf8",
    "utf_16",
    "utf_16be",
    "utf_16le",
    "utf_32",
    "utf_32be",
    "utf_32be_bom",
    "utf_32le",
    "utf_32le_bom",
    "windows-437",
    "x-utf-16be",
    "x-utf-16le",
    "x-utf-32be",
    "x-utf-32le",
];

/// The names `CharsetUtils` initialises `COMMON_CHARSETS` from.
const COMMON: &[&str] = &[
    "Big5",
    "EUC-JP",
    "EUC-KR",
    "x-EUC-TW",
    "GB18030",
    "IBM855",
    "IBM866",
    "ISO-2022-CN",
    "ISO-2022-JP",
    "ISO-2022-KR",
    "ISO-8859-1",
    "ISO-8859-2",
    "ISO-8859-3",
    "ISO-8859-4",
    "ISO-8859-5",
    "ISO-8859-6",
    "ISO-8859-7",
    "ISO-8859-8",
    "ISO-8859-9",
    "ISO-8859-11",
    "ISO-8859-13",
    "ISO-8859-15",
    "KOI8-R",
    "x-MacCyrillic",
    "SHIFT_JIS",
    "UTF-8",
    "UTF-16BE",
    "UTF-16LE",
    "windows-1251",
    "windows-1252",
    "windows-1253",
    "windows-1255",
];

/// `COMMON_CHARSETS.get(lower)`: a listed name or one of its aliases, or
/// the three extra keys.
fn common(lower: &str) -> Option<Charset> {
    let lower = match lower {
        "iso-8851-1" => "iso-8859-1",
        "windows" => "windows-1252",
        "koi8r" => "koi8-r",
        other => other,
    };
    COMMON.iter().find_map(|name| {
        let charset = Charset::for_name(name)?;
        let listed = name.eq_ignore_ascii_case(lower)
            || charset
                .aliases()
                .iter()
                .any(|alias| alias.to_lowercase() == lower);
        listed.then_some(charset)
    })
}

/// A Java line terminator, which `.` does not match.
fn line_terminator(unit: char) -> bool {
    matches!(unit, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// The digits after the last `8859-` when `.*8859-(\d+)` matches the
/// whole of `lower`.
fn iso_digits(lower: &str) -> Option<&str> {
    let at = lower.rfind("8859-")?;
    let digits = &lower[at + 5..];
    let prefix_ok = !lower[..at].chars().any(line_terminator);
    (prefix_ok && !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then_some(digits)
}

/// `CharsetUtils.forName(name)`: `None` where Java throws
/// `IllegalArgumentException`.
pub(crate) fn charset_for_name(name: &str) -> Option<Charset> {
    // `[ "]*([^ >,;"]+).*`, matched whole.
    let start = name.trim_start_matches([' ', '"']);
    let end = start.find([' ', '>', ',', ';', '"']).unwrap_or(start.len());
    if end == 0 || start[end..].chars().any(line_terminator) {
        return None;
    }
    let mut name = start[..end].to_owned();
    let lower = name.to_lowercase();
    if let Some(charset) = common(&lower) {
        return Some(charset);
    }
    if lower == "none" || lower == "no" {
        return None;
    }
    let renamed = if let Some(digits) = iso_digits(&lower) {
        Some(format!("iso-8859-{digits}"))
    } else if let Some(digits) = lower
        .strip_prefix("cp-")
        .filter(|digits| all_digits(digits))
    {
        Some(format!("cp{digits}"))
    } else {
        let digits = lower
            .strip_prefix("win")
            .map(|rest| rest.strip_prefix('-').unwrap_or(rest));
        digits
            .filter(|digits| all_digits(digits))
            .map(|digits| format!("windows-{digits}"))
    };
    if let Some(renamed) = renamed {
        if let Some(charset) = common(&renamed) {
            return Some(charset);
        }
        name = renamed;
    }
    Charset::for_name(&name)
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `\s`.
fn space(unit: char) -> bool {
    matches!(unit, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// Whether `text[at..]` starts with `word`, ASCII case ignored.
fn starts_with_ignoring_case(text: &[char], at: usize, word: &str) -> bool {
    let word: Vec<char> = word.chars().collect();
    text.len() >= at + word.len()
        && text[at..at + word.len()]
            .iter()
            .zip(&word)
            .all(|(unit, expected)| unit.eq_ignore_ascii_case(expected))
}

/// The end of the run of chars from `at` that `keep` accepts.
fn run(text: &[char], at: usize, keep: impl Fn(char) -> bool) -> usize {
    let mut end = at;
    while end < text.len() && keep(text[end]) {
        end += 1;
    }
    end
}

/// `HTTP_META_PATTERN` at `at`: the span of group 1.
fn meta_at(text: &[char], at: usize) -> Option<(usize, usize)> {
    if text[at] != '<' {
        return None;
    }
    let name = run(text, at + 1, space);
    if !starts_with_ignoring_case(text, name, "meta") {
        return None;
    }
    let after = name + 4;
    let attributes = |from: usize| run(text, from, |unit| unit != '<' && unit != '>');
    match text.get(after) {
        Some('/') => {
            let end = attributes(after + 1);
            (end > after + 1).then_some((after + 1, end))
        }
        Some(&unit) if space(unit) => {
            let spaces = run(text, after, space);
            let end = attributes(spaces);
            if end > spaces {
                Some((spaces, end))
            } else if spaces - after >= 2 {
                // `\s+` gives its last space back to `[^<>]+`.
                Some((spaces - 1, spaces))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// `[-_:\.a-z0-9]` under `CASE_INSENSITIVE`.
fn charset_char(unit: char) -> bool {
    unit.is_ascii_alphanumeric() || matches!(unit, '-' | '_' | ':' | '.')
}

/// `FLEXIBLE_CHARSET_ATTR_PATTERN` at `at`: the span of group 1.
fn charset_at(text: &[char], at: usize) -> Option<(usize, usize)> {
    let word = |unit: char| unit.is_ascii_alphanumeric() || unit == '_';
    if at > 0 && word(text[at - 1]) {
        return None;
    }
    if !starts_with_ignoring_case(text, at, "charset") {
        return None;
    }
    let equals = run(text, at + 7, space);
    if text.get(equals) != Some(&'=') {
        return None;
    }
    let mut value = run(text, equals + 1, space);
    if matches!(text.get(value), Some('\'' | '"')) {
        value = run(text, value + 1, space);
    }
    let end = run(text, value, charset_char);
    (end > value).then_some((value, end))
}

/// Every non-overlapping match `find` reports, as group spans.
fn find_all(
    text: &[char],
    at: impl Fn(&[char], usize) -> Option<(usize, usize)>,
) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut from = 0;
    while from < text.len() {
        if let Some(span) = at(text, from) {
            found.push(span);
            from = span.1;
        } else {
            from += 1;
        }
    }
    found
}

/// `findCharset(s)`.
fn find_charset(text: &[char]) -> Option<Charset> {
    for (start, end) in find_all(text, meta_at) {
        let attributes = &text[start..end];
        for (from, to) in find_all(attributes, charset_at) {
            let candidate: String = attributes[from..to].iter().collect();
            if UNSUPPORTED_BY_IANA.contains(&candidate.to_ascii_lowercase().as_str()) {
                continue;
            }
            let candidate = if candidate.eq_ignore_ascii_case("x-user-defined") {
                "windows-1252".to_owned()
            } else {
                candidate
            };
            // `CharsetUtils.isSupported`, then `forName`.
            let supported = Charset::for_name(&candidate).is_some();
            if let Some(charset) = charset_for_name(&candidate).filter(|_| supported) {
                return Some(charset);
            }
        }
    }
    None
}

/// `head.replaceAll("<!--.*?(-->|$)", " ")`.
fn strip_comments(head: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(head.len());
    let mut at = 0;
    while at < head.len() {
        let comment = starts_with_ignoring_case(head, at, "<!--")
            .then(|| comment_end(head, at + 4))
            .flatten();
        if let Some(end) = comment {
            out.push(' ');
            at = end;
            continue;
        }
        out.push(head[at]);
        at += 1;
    }
    out
}

/// Where `.*?(-->|$)` ends from `from`, if it matches.
fn comment_end(head: &[char], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        if starts_with_ignoring_case(head, at, "-->") {
            return Some(at + 3);
        }
        // `$`: the end, or before a line terminator that ends the input.
        let rest = &head[at..];
        if rest.is_empty() || rest == ['\n'] || rest == ['\r'] || rest == ['\r', '\n'] {
            return Some(at);
        }
        if line_terminator(head[at]) {
            return None;
        }
        at += 1;
    }
}

/// `HtmlEncodingDetector.detect` over the stream's first bytes.
pub(crate) fn detect(content: &[u8]) -> Option<Charset> {
    let head: Vec<char> = content[..content.len().min(MARK_LIMIT)]
        .iter()
        .map(|&byte| {
            if byte < 0x80 {
                char::from(byte)
            } else {
                '\u{fffd}'
            }
        })
        .collect();
    find_charset(&strip_comments(&head)).or_else(|| find_charset(&head))
}

#[cfg(test)]
mod tests {
    use super::{charset_for_name, detect};

    fn detected(content: &str) -> Option<&'static str> {
        detect(content.as_bytes()).map(crate::java_charset::Charset::name)
    }

    #[test]
    fn finds_the_charset_of_a_meta_element() {
        assert_eq!(detected("<meta charset=\"utf-8\">"), Some("UTF-8"));
        assert_eq!(detected("<META/Charset = ' Shift_JIS'>"), Some("Shift_JIS"));
        assert_eq!(
            detected("<meta http-equiv=content-type content='text/html;charset=koi8-r'>"),
            Some("KOI8-R")
        );
        assert_eq!(
            detected("<meta charset=utf8><meta charset=latin1>"),
            Some("ISO-8859-1")
        );
        assert_eq!(
            detected("<meta charset=x-user-defined>"),
            Some("windows-1252")
        );
        assert_eq!(
            detected("<!-- <meta charset=koi8-r> --><meta charset=big5>"),
            Some("Big5")
        );
        assert_eq!(detected("<!-- <meta charset=koi8-r>\n x"), Some("KOI8-R"));
        assert_eq!(detected("<meta xcharset=utf-8>"), None);
        assert_eq!(detected("<metacharset=utf-8>"), None);
        assert_eq!(detected("hello"), None);
    }

    #[test]
    fn resolves_names_as_charset_utils_does() {
        let name = |text: &str| charset_for_name(text).map(crate::java_charset::Charset::name);
        assert_eq!(name(" \"latin-8859-2\"; x"), Some("ISO-8859-2"));
        assert_eq!(name("cp-1252"), Some("windows-1252"));
        assert_eq!(name("win1251"), Some("windows-1251"));
        assert_eq!(name("koi8r"), Some("KOI8-R"));
        assert_eq!(name("none"), None);
        assert_eq!(name("UTF-16"), Some("UTF-16"));
        assert_eq!(name(""), None);
    }
}
