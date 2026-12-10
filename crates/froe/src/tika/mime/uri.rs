//! The name `MimeTypes.detect` takes from `resourceName`: the last segment
//! of `new URI(resourceName).getPath()` — the image's JDK 21 RFC 2396
//! parser, authority (server or registry) included — or, where the parser
//! throws `URISyntaxException`, the whole name.
//!
//! The parser is followed as far as it decides whether the name parses
//! and where its path lies; the components `detect` never reads (user
//! info, host, port, query, fragment) are only checked. Positions count
//! characters: every test the parser makes is on one character at a time,
//! and a supplementary character's two UTF-16 units pass or fail the same
//! tests (non-ASCII, not a space, not a control).

/// What `MimeTypes.detect` makes of `resourceName`: the name it matches
/// (if any) and whether the URI's scheme starts with `http`.
pub(super) fn resource_file_name(resource: &str) -> (Option<String>, bool) {
    let units: Vec<char> = resource.chars().collect();
    let Some(uri) = parse(&units) else {
        // `URISyntaxException`: the whole resource name.
        return (Some(resource.to_owned()), false);
    };
    let is_http = uri
        .scheme
        .is_some_and(|(start, end)| units[start..end].starts_with(&['h', 't', 't', 'p']));
    let name = uri.path.and_then(|(start, end)| {
        // `getPath()` decodes the escapes; the name follows the last `/`
        // of the decoded path, if anything does.
        let path = decode(&units[start..end].iter().collect::<String>());
        let after = path.rfind('/').map_or(0, |slash| slash + 1);
        (after < path.len()).then(|| path[after..].to_owned())
    });
    (name, is_http)
}

/// The spans of a parsed URI `detect` reads.
struct Uri {
    scheme: Option<(usize, usize)>,
    path: Option<(usize, usize)>,
}

/// `new URI(s)` (`Parser.parse(false)`); `None` for `URISyntaxException`.
fn parse(units: &[char]) -> Option<Uri> {
    let n = units.len();
    let mut scheme = None;
    let path;
    let mut p;
    // `scan(0, n, "/?#", ":")`: a `:` before any of `/?#` ends a scheme.
    match units
        .iter()
        .position(|&c| matches!(c, '/' | '?' | '#' | ':'))
    {
        Some(colon) if units[colon] == ':' => {
            if colon == 0
                || !units[0].is_ascii_alphabetic()
                || scan(units, 1, colon, SCHEME)? != colon
            {
                return None;
            }
            scheme = Some((0, colon));
            p = colon + 1;
            if at(units, p, '/') {
                let (start, end, next) = hierarchical(units, p)?;
                path = Some((start, end));
                p = next;
            } else {
                // Opaque: no path.
                path = None;
                let q = stop(units, p, n, "#");
                if q <= p || scan(units, p, q, URIC)? != q {
                    return None;
                }
                p = q;
            }
        }
        _ => {
            let (start, end, next) = hierarchical(units, 0)?;
            path = Some((start, end));
            p = next;
        }
    }
    if at(units, p, '#') {
        if scan(units, p + 1, n, URIC)? != n {
            return None;
        }
        p = n;
    }
    (p == n).then_some(Uri { scheme, path })
}

/// `parseHierarchical(start, n)`: the path's span and where parsing goes
/// on.
fn hierarchical(units: &[char], start: usize) -> Option<(usize, usize, usize)> {
    let n = units.len();
    let mut p = start;
    if at(units, p, '/') && at(units, p + 1, '/') {
        p += 2;
        let q = stop(units, p, n, "/?#");
        if q > p {
            authority(&units[..q], p)?;
            p = q;
        } else if q >= n {
            // `failExpecting("authority")`; an empty authority before a
            // path, query or fragment is allowed.
            return None;
        }
    }
    let q = stop(units, p, n, "?#");
    if scan(units, p, q, PATH)? != q {
        return None;
    }
    let path = (p, q);
    let mut next = q;
    if at(units, next, '?') {
        next += 1;
        let q = stop(units, next, n, "#");
        if scan(units, next, q, URIC)? != q {
            return None;
        }
        next = q;
    }
    Some((path.0, path.1, next))
}

/// `parseAuthority(start, n)` over `units[start..]` with
/// `requireServerAuthority` false: a registry name always parses (a server
/// parse that fails falls back on it); anything else must parse whole as
/// a server.
fn authority(units: &[char], start: usize) -> Option<()> {
    let n = units.len();
    // `scan(p, n, "]") > p`: unless the authority starts with `]`, a bare
    // `%` counts as a server character (an IPv6 zone).
    let server = if stop(units, start, n, "]") > start {
        SERVER_PERCENT
    } else {
        SERVER
    };
    let server_chars = scan(units, start, n, server)? == n;
    let registry_chars = scan(units, start, n, REG_NAME)? == n;
    if registry_chars {
        return Some(());
    }
    if !server_chars {
        return None;
    }
    (self::server(units, start)? == n).then_some(())
}

/// `parseServer(start, n, false)`: `[userinfo@]host[:port]`, the position
/// it ends at.
fn server(units: &[char], start: usize) -> Option<usize> {
    let n = units.len();
    let mut p = start;
    // The authority holds none of `/?#`, so this is the first `@`, if any.
    let q = stop(units, p, n, "@");
    if at(units, q, '@') {
        if scan(units, p, q, USERINFO)? != q {
            return None;
        }
        p = q + 1;
    }
    if at(units, p, '[') {
        p += 1;
        let q = stop(units, p, n, "]");
        if q <= p || !at(units, q, ']') {
            return None;
        }
        let r = stop(units, p, q, "%");
        if r > p {
            ipv6(&units[..r], p)?;
            if r + 1 == q {
                // "scope id expected"
                return None;
            }
            if r < q && scan(units, r + 1, q, SCOPE_ID)? != q {
                return None;
            }
        } else {
            ipv6(&units[..q], p)?;
        }
        p = q + 1;
    } else {
        p = match ipv4_address(units, p) {
            Some(q) if q > p => q,
            _ => hostname(units, p)?,
        };
    }
    if at(units, p, ':') {
        p += 1;
        // The authority holds no `/`: the port runs to its end.
        if p < n {
            if scan(units, p, n, DIGIT)? != n || digits_value(&units[p..n]) > i32::MAX as u64 {
                return None;
            }
            p = n;
        }
    }
    (p == n).then_some(p)
}

/// `parseIPv4Address(start, n)`: the address's end where the interval
/// starts with an IPv4 address followed by nothing or `:`, else `None`
/// (its exceptions are caught).
fn ipv4_address(units: &[char], start: usize) -> Option<usize> {
    let p = scan_ipv4(units, start, false).ok()??;
    if p > start && p < units.len() && units[p] != ':' {
        return None;
    }
    Some(p)
}

/// `scanIPv4Address(start, n, strict)`: `Ok(None)` where the interval
/// does not start with (or, `strict`, is not wholly) digits and dots,
/// `Err` for a malformed address, else its end.
fn scan_ipv4(units: &[char], start: usize, strict: bool) -> Result<Option<usize>, ()> {
    let n = units.len();
    let m = scan(units, start, n, DIGIT_DOT).ok_or(())?;
    if m <= start || (strict && m != n) {
        return Ok(None);
    }
    let mut p = start;
    for index in 0..7 {
        let q = if index % 2 == 0 {
            scan_byte(&units[..m], p)
        } else {
            single(&units[..m], p, '.')
        };
        if q <= p {
            return Err(());
        }
        p = q;
    }
    if p < m { Err(()) } else { Ok(Some(p)) }
}

/// `takeIPv4Address(start, n)`: the whole interval as an IPv4 address.
fn take_ipv4(units: &[char], start: usize) -> Option<usize> {
    scan_ipv4(units, start, true).ok()?.filter(|&p| p > start)
}

/// `scanByte`: the digits at `start` if their value fits in a byte, else
/// `start` (a value past `int`'s range does too, as the image's JDK
/// answers "Malformed IPv4 address" for it).
fn scan_byte(units: &[char], start: usize) -> usize {
    let q = units[start..]
        .iter()
        .position(|c| !c.is_ascii_digit())
        .map_or(units.len(), |end| start + end);
    if q > start && digits_value(&units[start..q]) > 255 {
        return start;
    }
    q
}

/// The value of ASCII digits, saturating.
fn digits_value(digits: &[char]) -> u64 {
    digits.iter().fold(0_u64, |value, &c| {
        value
            .saturating_mul(10)
            .saturating_add(u64::from(c.to_digit(10).unwrap_or(0)))
    })
}

/// `parseHostname(start, n, false)`: labels of letters, digits and inner
/// dashes separated by dots, the last starting with a letter, followed by
/// nothing or `:`.
fn hostname(units: &[char], start: usize) -> Option<usize> {
    let n = units.len();
    let mut p = start;
    let mut last = None;
    loop {
        let q = scan(units, p, n, ALPHANUM)?;
        if q <= p {
            break;
        }
        last = Some(p);
        p = q;
        let q = scan(units, p, n, ALPHANUM_DASH)?;
        if q > p {
            if units[q - 1] == '-' {
                return None;
            }
            p = q;
        }
        let q = single(units, p, '.');
        if q <= p {
            break;
        }
        p = q;
        if p >= n {
            break;
        }
    }
    if p < n && !at(units, p, ':') {
        return None;
    }
    let last = last?;
    if last > start && !units[last].is_ascii_alphabetic() {
        return None;
    }
    Some(p)
}

/// `parseIPv6Reference(start, n)` over `units[start..]` (the RFC 2373
/// forms, with the byte count checks).
fn ipv6(units: &[char], start: usize) -> Option<()> {
    let n = units.len();
    let mut count = 0;
    let mut compressed = false;
    let mut p = start;
    match hex_sequence(units, p, &mut count)? {
        HexSequence::To(q) => {
            p = q;
            if at(units, p, ':') && at(units, p + 1, ':') {
                compressed = true;
                p = hex_post(units, p + 2, &mut count)?;
            } else if at(units, p, ':') {
                p = take_ipv4(units, p + 1)?;
                count += 4;
            }
        }
        HexSequence::Absent => {
            if at(units, p, ':') && at(units, p + 1, ':') {
                compressed = true;
                p = hex_post(units, p + 2, &mut count)?;
            }
        }
    }
    let valid =
        p == n && count <= 16 && (compressed || count == 16) && !(compressed && count == 16);
    valid.then_some(())
}

/// `scanHexPost(start, n)`.
fn hex_post(units: &[char], start: usize, count: &mut u32) -> Option<usize> {
    if start == units.len() {
        return Some(start);
    }
    if let HexSequence::To(mut p) = hex_sequence(units, start, count)? {
        if at(units, p, ':') {
            p = take_ipv4(units, p + 1)?;
            *count += 4;
        }
        Some(p)
    } else {
        let p = take_ipv4(units, start)?;
        *count += 4;
        Some(p)
    }
}

/// What `scanHexSeq` finds.
enum HexSequence {
    /// No hex sequence starts (or an IPv4 address does).
    Absent,
    /// A sequence ending here.
    To(usize),
}

/// `scanHexSeq(start, n)`: `None` for a syntax error.
fn hex_sequence(units: &[char], start: usize, count: &mut u32) -> Option<HexSequence> {
    let n = units.len();
    let q = scan(units, start, n, HEX)?;
    if q <= start || at(units, q, '.') {
        return Some(HexSequence::Absent);
    }
    if q > start + 4 {
        return None;
    }
    *count += 2;
    let mut p = q;
    while p < n {
        if !at(units, p, ':') || at(units, p + 1, ':') {
            break;
        }
        p += 1;
        let q = scan(units, p, n, HEX)?;
        if q <= p {
            return None;
        }
        if at(units, q, '.') {
            p -= 1;
            break;
        }
        if q > p + 4 {
            return None;
        }
        *count += 2;
        p = q;
    }
    Some(HexSequence::To(p))
}

/// A character class of the parser: ASCII characters it takes, and
/// whether `%HH` escapes and visible non-ASCII characters count too.
#[derive(Clone, Copy)]
struct Mask {
    takes: fn(char) -> bool,
    escaped: bool,
}

/// `unreserved`: letters, digits and `-_.!~*'()`.
fn unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c)
}

const SCHEME: Mask = Mask {
    takes: |c| c.is_ascii_alphanumeric() || "+-.".contains(c),
    escaped: false,
};
const PATH: Mask = Mask {
    takes: |c| unreserved(c) || ":@&=+$,;/".contains(c),
    escaped: true,
};
const URIC: Mask = Mask {
    takes: |c| unreserved(c) || ";/?:@&=+$,[]".contains(c),
    escaped: true,
};
const USERINFO: Mask = Mask {
    takes: |c| unreserved(c) || ";:&=+$,".contains(c),
    escaped: true,
};
const REG_NAME: Mask = Mask {
    takes: |c| unreserved(c) || "$,;:@&=+".contains(c),
    escaped: true,
};
const SERVER: Mask = Mask {
    takes: |c| unreserved(c) || ";:&=+$,.@[]".contains(c),
    escaped: true,
};
const SERVER_PERCENT: Mask = Mask {
    takes: |c| unreserved(c) || ";:&=+$,.@[]%".contains(c),
    escaped: true,
};
const SCOPE_ID: Mask = Mask {
    takes: |c| c.is_ascii_alphanumeric() || "_.".contains(c),
    escaped: false,
};
const DIGIT: Mask = Mask {
    takes: |c| c.is_ascii_digit(),
    escaped: false,
};
const DIGIT_DOT: Mask = Mask {
    takes: |c| c.is_ascii_digit() || c == '.',
    escaped: false,
};
const HEX: Mask = Mask {
    takes: |c| c.is_ascii_hexdigit(),
    escaped: false,
};
const ALPHANUM: Mask = Mask {
    takes: |c| c.is_ascii_alphanumeric(),
    escaped: false,
};
const ALPHANUM_DASH: Mask = Mask {
    takes: |c| c.is_ascii_alphanumeric() || c == '-',
    escaped: false,
};

/// `scan(start, n, lowMask, highMask)`: how far `[start, end)` stays in
/// `mask`; `None` for a malformed escape (`URISyntaxException`).
fn scan(units: &[char], start: usize, end: usize, mask: Mask) -> Option<usize> {
    let mut p = start;
    while p < end {
        let c = units[p];
        if c.is_ascii() && (mask.takes)(c) {
            p += 1;
        } else if mask.escaped && c == '%' {
            let hex = |index: usize| index < end && units[index].is_ascii_hexdigit();
            if !(hex(p + 1) && hex(p + 2)) {
                return None;
            }
            p += 3;
        } else if mask.escaped && u32::from(c) > 128 && !is_space_char(c) && !c.is_control() {
            p += 1;
        } else {
            break;
        }
    }
    Some(p)
}

/// `scan(start, end, stop)`: the first of `stops` in `[start, end)`, or
/// `end`.
fn stop(units: &[char], start: usize, end: usize, stops: &str) -> usize {
    units[start..end]
        .iter()
        .position(|&c| stops.contains(c))
        .map_or(end, |at| start + at)
}

/// `scan(start, n, c)`: past `c` if it is at `start`.
fn single(units: &[char], start: usize, c: char) -> usize {
    if at(units, start, c) {
        start + 1
    } else {
        start
    }
}

/// `at(p, n, c)`.
fn at(units: &[char], p: usize, c: char) -> bool {
    units.get(p) == Some(&c)
}

/// `Character.isSpaceChar`: Zs, Zl and Zp.
fn is_space_char(c: char) -> bool {
    matches!(
        c,
        '\u{20}' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// `URI.decode(path)`: each run of `%HH` escapes decoded as UTF-8 by a
/// `REPLACE` decoder (the image's JDK decoder, which puts U+FFFD for each
/// malformed sequence and never answers a lone surrogate).
fn decode(path: &str) -> String {
    if !path.contains('%') {
        return path.to_owned();
    }
    let mut decoded = String::new();
    let mut rest = path;
    while let Some(at) = rest.find('%') {
        decoded.push_str(&rest[..at]);
        rest = &rest[at..];
        let mut bytes = Vec::new();
        // The parser let only `%HH` escapes into the path.
        while let Some(byte) = rest
            .strip_prefix('%')
            .and_then(|hex| hex.get(..2))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            bytes.push(byte);
            rest = &rest[3..];
        }
        if bytes.is_empty() {
            decoded.push('%');
            rest = &rest[1..];
            continue;
        }
        let units = crate::tika::charsets::decode_fixed("UTF-8", &bytes);
        decoded.push_str(&String::from_utf16_lossy(&units));
    }
    decoded.push_str(rest);
    decoded
}

#[cfg(test)]
mod tests {
    use super::resource_file_name;

    /// What `new URI(name)` gives in the image's JDK (`UriProbe`): the
    /// decoded path's last segment, or — for `URISyntaxException` — the
    /// whole name.
    #[test]
    fn names_parse_as_in_the_image() {
        let malformed = |name: &str| (Some(name.to_owned()), false);
        let named = |name: &str| (Some(name.to_owned()), false);
        for name in [
            "//[::99999999999.1.1.1]/a",
            "//[::256.1.1.1]/a",
            "//[::1.1.1.99999999999]/a",
            "//[1:2:3:4:5:6:99999999999.1.1.1]/a",
        ] {
            assert_eq!(resource_file_name(name), malformed(name), "{name}");
        }
        assert_eq!(resource_file_name("a%E2%82b"), named("a\u{FFFD}b"));
        assert_eq!(resource_file_name("%ED%A0%80"), named("\u{FFFD}"));
        assert_eq!(resource_file_name("%C3%28"), named("\u{FFFD}("));
        assert_eq!(
            resource_file_name("http://h/x.txt"),
            (Some("x.txt".to_owned()), true)
        );
        assert_eq!(resource_file_name("http://h/"), (None, true));
        assert_eq!(resource_file_name("mailto:a@b"), (None, false));
    }
}
