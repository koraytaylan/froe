//! Tika 1.28.5's `HtmlEncodingDetector` (`org.apache.tika.parser.html`), as
//! the image runs it: the only encoding detector a parser's
//! `AutoDetectReader` gets an answer from there. ICU4J and juniversalchardet
//! are absent, so the other two detectors of the default chain
//! (`Icu4jEncodingDetector`, `UniversalEncodingDetector`) never answer.
//!
//! `detect` reads the first 8192 bytes as US-ASCII (every byte above 0x7F
//! becomes U+FFFD) and looks for a `<meta …charset=…>`:
//!
//! 1. first in the head with its comments replaced by a space
//!    (`replaceAll("<!--.*?(-->|$)", " ")`), then, if that finds nothing,
//!    in the head as it is;
//! 2. `findCharset` walks every match of `(?is)<\s*meta(?:/|\s+)([^<>]+)`
//!    and, in its attributes, every match of
//!    `(?is)\bcharset\s*=\s*(?:['"]\s*)?([-_:\.a-z0-9]+)`;
//! 3. it skips a candidate listed in `StandardCharsets_unsupported_by_IANA.txt`,
//!    reads `x-user-defined` as `windows-1252`, and takes the first one
//!    `CharsetUtils.isSupported` accepts and `CharsetUtils.forName`
//!    resolves.
//!
//! The patterns are matched by hand, following `java.util.regex`'s
//! backtracking where it can change a group. The text only holds ASCII and
//! U+FFFD, so the patterns' ASCII-only case folding and `\s`, `\b` and `.`
//! need nothing beyond ASCII.

mod iana;
mod names;

#[cfg(test)]
pub(crate) use names::SUPPORTED;

/// `DEFAULT_MARK_LIMIT`: the bytes the detector reads.
const MARK_LIMIT: usize = 8192;

/// Stands for U+FFFD, the US-ASCII decoder's replacement: no pattern
/// matches it except `[^<>]` and `.`.
const REPLACED: u8 = 0xFF;

/// `HtmlEncodingDetector.detect` over `content`: the canonical name (as the
/// image's JDK spells it) of the charset found, or `None` when the detector
/// answers `null`.
pub(crate) fn detect(content: &[u8]) -> Option<&'static str> {
    let head: Vec<u8> = content
        .iter()
        .take(MARK_LIMIT)
        .map(|&byte| if byte.is_ascii() { byte } else { REPLACED })
        .collect();
    find_charset(&strip_comments(&head)).or_else(|| find_charset(&head))
}

/// `head.replaceAll("<!--.*?(-->|$)", " ")`.
fn strip_comments(head: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(head.len());
    let mut index = 0;
    while index < head.len() {
        if head[index..].starts_with(b"<!--")
            && let Some(end) = comment_end(head, index + 4)
        {
            out.push(b' ');
            index = end;
            continue;
        }
        out.push(head[index]);
        index += 1;
    }
    out
}

/// Where the reluctant `.*?(-->|$)` from `from` ends, if it matches: `.`
/// stops at a line terminator, and `$` (neither `MULTILINE` nor
/// `UNIX_LINES`) matches at the end, before a final terminator, or before
/// a final `\r\n`.
fn comment_end(head: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    loop {
        let rest = &head[index..];
        if rest.starts_with(b"-->") {
            return Some(index + 3);
        }
        if matches!(rest, [] | [b'\n' | b'\r'] | [b'\r', b'\n']) {
            return Some(index);
        }
        if matches!(rest[0], b'\n' | b'\r') {
            return None;
        }
        index += 1;
    }
}

/// `findCharset`.
fn find_charset(head: &[u8]) -> Option<&'static str> {
    let mut position = 0;
    while let Some(offset) = head[position..].iter().position(|&byte| byte == b'<') {
        let start = position + offset;
        match meta_attributes(head, start) {
            Some((from, to)) => {
                if let Some(found) = charset_in(&head[from..to]) {
                    return Some(found);
                }
                position = to;
            }
            None => position = start + 1,
        }
    }
    None
}

/// `\s`: `[ \t\n\x0B\f\r]`.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// The length of the run of bytes from `from` that `keep` accepts.
fn run(bytes: &[u8], from: usize, keep: impl Fn(u8) -> bool) -> usize {
    bytes[from..].iter().take_while(|&&byte| keep(byte)).count()
}

/// `(?is)<\s*meta(?:/|\s+)([^<>]+)` matched at `start` (a `<`): the
/// group's span, whose end is the match's.
fn meta_attributes(head: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut index = start + 1;
    index += run(head, index, is_space);
    if !head.get(index..index + 4)?.eq_ignore_ascii_case(b"meta") {
        return None;
    }
    index += 4;
    let attribute = |byte: u8| byte != b'<' && byte != b'>';
    if head.get(index) == Some(&b'/') {
        // The `/` branch; `\s+` cannot match a `/`, so it is the only one.
        let length = run(head, index + 1, attribute);
        return (length > 0).then_some((index + 1, index + 1 + length));
    }
    let spaces = run(head, index, is_space);
    if spaces == 0 {
        return None;
    }
    let from = index + spaces;
    let length = run(head, from, attribute);
    if length > 0 {
        return Some((from, from + length));
    }
    // `\s+` gives back its last space, which alone makes the group.
    (spaces > 1).then_some((from - 1, from))
}

/// `(?is)\bcharset\s*=\s*(?:['"]\s*)?([-_:\.a-z0-9]+)` found over the
/// attributes, each candidate judged in turn.
fn charset_in(attributes: &[u8]) -> Option<&'static str> {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut index = 0;
    while index < attributes.len() {
        let boundary = index == 0 || !word(attributes[index - 1]);
        match boundary.then(|| charset_value(attributes, index)).flatten() {
            Some((from, to)) => {
                if let Some(found) = judge(&attributes[from..to]) {
                    return Some(found);
                }
                index = to;
            }
            None => index += 1,
        }
    }
    None
}

/// The value's span when `charset\s*=\s*(?:['"]\s*)?` and at least one
/// name character follow `index`. Backtracking never helps: the name
/// cannot start on a space or a quote.
fn charset_value(attributes: &[u8], index: usize) -> Option<(usize, usize)> {
    if !attributes
        .get(index..index + 7)?
        .eq_ignore_ascii_case(b"charset")
    {
        return None;
    }
    let mut at = index + 7;
    at += run(attributes, at, is_space);
    if attributes.get(at) != Some(&b'=') {
        return None;
    }
    at += 1;
    at += run(attributes, at, is_space);
    if matches!(attributes.get(at), Some(b'\'' | b'"')) {
        at += 1;
        at += run(attributes, at, is_space);
    }
    let name = |byte: u8| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte);
    let length = run(attributes, at, name);
    (length > 0).then_some((at, at + length))
}

/// One candidate: skipped when IANA does not register it, else the
/// charset `CharsetUtils.forName` gives when `CharsetUtils.isSupported`
/// accepts it (both ignore case; a name the JDK does not know is skipped).
fn judge(candidate: &[u8]) -> Option<&'static str> {
    let lower = String::from_utf8_lossy(candidate).to_ascii_lowercase();
    if iana::UNSUPPORTED_BY_IANA
        .binary_search(&lower.as_str())
        .is_ok()
    {
        return None;
    }
    let lower = if lower == "x-user-defined" {
        "windows-1252"
    } else {
        lower.as_str()
    };
    names::SUPPORTED
        .binary_search_by(|(name, _)| name.cmp(&lower))
        .ok()
        .map(|index| names::SUPPORTED[index].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_first_usable_meta_charset() {
        assert_eq!(detect(b"<meta charset=\"UTF-8\">"), Some("UTF-8"));
        assert_eq!(
            detect(b"<META HTTP-EQUIV=x CONTENT='text/html; CHARSET=latin1'>"),
            Some("ISO-8859-1")
        );
        assert_eq!(
            detect(b"<meta charset=x-user-defined>"),
            Some("windows-1252")
        );
        assert_eq!(
            detect(b"<meta charset=unicode charset=koi8-r>"),
            Some("KOI8-R")
        );
        assert_eq!(detect(b"<meta charset=nonsense>"), None);
        assert_eq!(detect(b"<meta/charset=utf-8>"), Some("UTF-8"));
        assert_eq!(detect(b"<meta xcharset=utf-8>"), None);
        assert_eq!(detect(b"charset=utf-8"), None);
    }

    #[test]
    fn comments_are_stripped_then_kept() {
        // Stripping joins `<meta` and the attributes across the comment.
        assert_eq!(detect(b"<meta<!-- x -->charset=utf-8>"), Some("UTF-8"));
        // A comment cut by a newline is not one.
        assert_eq!(detect(b"<!-- <meta charset=utf-8>\n"), Some("UTF-8"));
        let mut far = vec![b'x'; MARK_LIMIT];
        far.extend_from_slice(b"<meta charset=utf-8>");
        assert_eq!(detect(&far), None);
    }
}
