//! The regular expressions of `tika-mimetypes.xml`, as `MagicDetector`
//! runs them: `Pattern.compile(new String(pattern, UTF_8))` over the
//! ISO-8859-1 decoding of an 8 KiB window that starts at the match offset
//! and is zero-filled past the data, with `lookingAt` on the region
//! `[0, 8192)` (anchoring and opaque bounds, so `^` is the window's start
//! and nothing past its end is seen).
//!
//! froe matches each of the fourteen expressions (twelve distinct) by
//! hand. Java's `.` without `DOTALL` stops at `\n`, `\r` and `\u0085` (the
//! line terminators ISO-8859-1 can hold), `\s` is `[ \t\n\x0B\f\r]`, and
//! `\d` and the word characters `\b` tests are ASCII.

/// The width of the window a regex sees (`8 * 1024`).
pub(super) const WINDOW: usize = 8 * 1024;

/// One of the table's regular expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Regex {
    /// `application/x-dbf`.
    Dbase,
    /// `image/x-tga`'s footer test at offset 8.
    Targa,
    /// `application/x-ms-owner`.
    OwnerFile,
    /// `application/x-ms-nls`, the long form.
    NationalLanguageLong,
    /// `application/x-ms-nls`, the `DC` form.
    NationalLanguageShort,
    /// `text/vnd.graphviz` after up to ten `//` comment lines.
    GraphvizLineComments,
    /// `text/vnd.graphviz` after one `/* */` comment.
    GraphvizBlockComment,
    /// `text/vnd.graphviz`.
    Graphviz,
    /// `message/rfc822`'s `(X|DKIM|ARC)-`.
    MailHeader,
    /// `application/vnd.java.hprof`.
    HeapProfile,
    /// `application/vnd.java.hprof.text`.
    HeapProfileText,
    /// `text/x-matlab`.
    Matlab,
}

/// The expressions' sources, as the table holds them.
const SOURCES: &[(&str, Regex)] = &[
    (
        "(?s)^[\\x02\\x03\\x30\\x31\\x32\\x43\\x63\\x83\\x8B\\xCB\\xF5\\xE5\\xFB].[\\x01-\\x0C]\
         [\\x01-\\x1F].{4}(?:.[^\\x00]|[\\x41-\\xFF].)(?:[^\\x00\\x01].|.[^\\x00]).{31}\
         (?<=[\\x00][^\\x00]{0,10})[A-Z@+]",
        Regex::Dbase,
    ),
    (
        ".*[\\x54\\x52\\x55\\x45\\x56\\x49\\x53\\x49\\x4F\\x4E\\x2D\\x58\\x46\\x49\\x4C\\x45\
         \\x2E\\x00]",
        Regex::Targa,
    ),
    (
        "(?s)^([\\x05-\\x0F])[\\x00\\x20-\\x7E]{10}.{43}\\1\u{0}",
        Regex::OwnerFile,
    ),
    (
        "(?s)^\\x0D.{51}\\x0C\\x00\\x0D\\x00\\x0E",
        Regex::NationalLanguageLong,
    ),
    ("(?s)^\\x44\\x43.\\x01", Regex::NationalLanguageShort),
    (
        "(?s)^(?:\\s*//[^\\n]*\n){1,10}\\s*(?:strict\\s+)?(?:di)?graph\\b",
        Regex::GraphvizLineComments,
    ),
    (
        "(?s)^\\s*/\\*.{0,1024}?\\*/\\s*(?:strict\\s+)?(?:di)?graph\\b",
        Regex::GraphvizBlockComment,
    ),
    ("(?s)^\\s*(?:strict\\s+)?(?:di)?graph\\b", Regex::Graphviz),
    ("(X|DKIM|ARC)-", Regex::MailHeader),
    ("JAVA PROFILE \\d\\.\\d\\.\\d\\u0000", Regex::HeapProfile),
    ("JAVA PROFILE \\d\\.\\d\\.\\d,", Regex::HeapProfileText),
    ("function [a-zA-Z][A-Za-z0-9_]{0,5}", Regex::Matlab),
];

/// The window a regex reads: the bytes from the match offset, zero past
/// the data, nothing past [`WINDOW`].
#[derive(Clone, Copy)]
pub(super) struct Window<'a> {
    /// The data from the match offset on.
    pub(super) data: &'a [u8],
}

impl Window<'_> {
    /// The character at `index`, `None` past the region.
    fn at(self, index: usize) -> Option<u8> {
        (index < WINDOW).then(|| self.data.get(index).copied().unwrap_or(0))
    }

    /// Whether `literal` is at `index`.
    fn has(self, index: usize, literal: &[u8]) -> bool {
        literal
            .iter()
            .enumerate()
            .all(|(offset, byte)| self.at(index + offset) == Some(*byte))
    }

    /// Whether the character at `index` satisfies `test`.
    fn is(self, index: usize, test: impl Fn(u8) -> bool) -> bool {
        self.at(index).is_some_and(test)
    }

    /// The index after the `\s*` run at `index`.
    fn skip_spaces(self, mut index: usize) -> usize {
        while self.is(index, is_space) {
            index += 1;
        }
        index
    }
}

impl Regex {
    /// The expression whose source is `source`, `None` for one froe does
    /// not know.
    pub(super) fn recognise(source: &str) -> Option<Self> {
        SOURCES
            .iter()
            .find(|(known, _)| *known == source)
            .map(|(_, regex)| *regex)
    }

    /// `lookingAt` on the window.
    pub(super) fn looking_at(self, window: Window<'_>) -> bool {
        match self {
            Self::Dbase => dbase(window),
            Self::Targa => targa(window),
            Self::OwnerFile => owner_file(window),
            Self::NationalLanguageLong => {
                window.has(0, b"\x0d") && window.has(52, b"\x0c\x00\x0d\x00\x0e")
            }
            Self::NationalLanguageShort => window.has(0, b"DC") && window.has(3, b"\x01"),
            Self::GraphvizLineComments => graphviz_line_comments(window),
            Self::GraphvizBlockComment => graphviz_block_comment(window),
            Self::Graphviz => graphviz_tail(window, 0),
            Self::MailHeader => [&b"X-"[..], b"DKIM-", b"ARC-"]
                .iter()
                .any(|literal| window.has(0, literal)),
            Self::HeapProfile => heap_profile(window, 0),
            Self::HeapProfileText => heap_profile(window, b','),
            Self::Matlab => {
                window.has(0, b"function ") && window.is(9, |byte| byte.is_ascii_alphabetic())
            }
        }
    }
}

/// `\s`.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// `Pattern.Bound.isWord` in the image's JDK 21: since JDK 19 `\b` uses
/// the ASCII `\w`, `[a-zA-Z0-9_]`, without `UNICODE_CHARACTER_CLASS`
/// (a vector with `graph` before `é` confirms it).
fn is_word(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

/// The dBASE header expression.
fn dbase(window: Window<'_>) -> bool {
    const FIRST: &[u8] = &[
        0x02, 0x03, 0x30, 0x31, 0x32, 0x43, 0x63, 0x83, 0x8B, 0xCB, 0xF5, 0xE5, 0xFB,
    ];
    let byte = |index: usize| window.at(index).unwrap_or(0);
    let first = FIRST.contains(&byte(0));
    let header = (0x01..=0x0C).contains(&byte(2)) && (0x01..=0x1F).contains(&byte(3));
    // `(?:.[^\x00]|[\x41-\xFF].)` and `(?:[^\x00\x01].|.[^\x00])`.
    let records = byte(9) != 0 || byte(8) >= 0x41;
    let header_length = !matches!(byte(10), 0 | 1) || byte(11) != 0;
    // `(?<=[\x00][^\x00]{0,10})` at index 43: a zero byte at most ten
    // non-zero bytes back.
    let terminated = (0..=10)
        .any(|count| byte(42 - count) == 0 && (43 - count..43).all(|index| byte(index) != 0));
    let name = matches!(byte(43), b'A'..=b'Z' | b'@' | b'+');
    first && header && records && header_length && terminated && name
}

/// `.*[TRUEVISION-XFILE.\x00]` without `DOTALL`.
fn targa(window: Window<'_>) -> bool {
    const SET: &[u8] = b"TRUEVISION-XFILE.\x00";
    let mut index = 0;
    while let Some(byte) = window.at(index) {
        if SET.contains(&byte) {
            return true;
        }
        if matches!(byte, b'\n' | b'\r' | 0x85) {
            return false;
        }
        index += 1;
    }
    false
}

/// `(?s)^([\x05-\x0F])[\x00\x20-\x7E]{10}.{43}\1\x00`.
fn owner_file(window: Window<'_>) -> bool {
    let Some(first) = window.at(0).filter(|byte| (0x05..=0x0F).contains(byte)) else {
        return false;
    };
    (1..=10).all(|index| window.is(index, |byte| byte == 0 || (0x20..=0x7E).contains(&byte)))
        && window.at(54) == Some(first)
        && window.at(55) == Some(0)
}

/// `JAVA PROFILE \d\.\d\.\d` and then `last`.
fn heap_profile(window: Window<'_>, last: u8) -> bool {
    let digit = |index| window.is(index, |byte: u8| byte.is_ascii_digit());
    window.has(0, b"JAVA PROFILE ")
        && digit(13)
        && window.has(14, b".")
        && digit(15)
        && window.has(16, b".")
        && digit(17)
        && window.at(18) == Some(last)
}

/// `\s*(?:strict\s+)?(?:di)?graph\b` from `index`.
fn graphviz_tail(window: Window<'_>, index: usize) -> bool {
    let start = window.skip_spaces(index);
    let keyword = |at: usize| {
        (window.has(at, b"digraph") && boundary(window, at + 7))
            || (window.has(at, b"graph") && boundary(window, at + 5))
    };
    if window.has(start, b"strict") && window.is(start + 6, is_space) {
        let after = window.skip_spaces(start + 6);
        if keyword(after) {
            return true;
        }
    }
    keyword(start)
}

/// `\b` at `index` (never zero here).
fn boundary(window: Window<'_>, index: usize) -> bool {
    let before = window.is(index - 1, is_word);
    let after = window.is(index, is_word);
    before != after
}

/// `(?:\s*//[^\n]*\n){1,10}` and then the tail.
fn graphviz_line_comments(window: Window<'_>) -> bool {
    let mut index = 0;
    for _ in 0..10 {
        index = window.skip_spaces(index);
        if !window.has(index, b"//") {
            return false;
        }
        index += 2;
        while window.is(index, |byte| byte != b'\n') {
            index += 1;
        }
        if window.at(index).is_none() {
            return false;
        }
        index += 1;
        if graphviz_tail(window, index) {
            return true;
        }
    }
    false
}

/// `\s*/\*.{0,1024}?\*/` and then the tail.
fn graphviz_block_comment(window: Window<'_>) -> bool {
    let start = window.skip_spaces(0);
    if !window.has(start, b"/*") {
        return false;
    }
    let body = start + 2;
    (0..=1024)
        .any(|length| window.has(body + length, b"*/") && graphviz_tail(window, body + length + 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `lookingAt` of `regex` on `data`.
    fn looking_at(regex: Regex, data: &[u8]) -> bool {
        regex.looking_at(Window { data })
    }

    /// The Graphviz forms, with and without comments and keywords.
    #[test]
    fn graphviz_forms() {
        assert!(looking_at(Regex::Graphviz, b" strict\tdigraph {"));
        assert!(looking_at(Regex::Graphviz, b"graph"));
        assert!(!looking_at(Regex::Graphviz, b"graphs"));
        assert!(!looking_at(Regex::Graphviz, b"strictgraph"));
        assert!(looking_at(
            Regex::GraphvizLineComments,
            b"// a\n//b\ngraph{"
        ));
        assert!(!looking_at(Regex::GraphvizLineComments, b"graph"));
        assert!(looking_at(
            Regex::GraphvizBlockComment,
            b"/* x */ */digraph x"
        ));
    }

    /// The zero-filled window past the data takes part in a match.
    #[test]
    fn padding_counts_as_zero_bytes() {
        assert!(looking_at(Regex::HeapProfile, b"JAVA PROFILE 1.0.2"));
        assert!(!looking_at(Regex::HeapProfileText, b"JAVA PROFILE 1.0.2"));
        assert!(looking_at(Regex::Targa, b"abc"));
        assert!(!looking_at(Regex::Targa, b"ab\rT"));
    }
}
