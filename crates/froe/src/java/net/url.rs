//! `new java.net.URL(String)` for the JDK 21 built-in protocols (`file`,
//! `ftp`, `http`, `https`, `jar`, `jmod`, `jrt`, `mailto`): the parts it
//! splits a spec into, `toExternalForm()`, and the exceptions it throws.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §3; references: the
//! Javadoc of `java.net.URL` (`URL(String)`, `toExternalForm`) and
//! `java.net.JarURLConnection` (the `jar:<url>!/{entry}` syntax), RFC
//! 2732 and RFC 2373. Probe corpus:
//! `tests/fixtures/clean-room/wp12-java-net/` (`url*.tsv.gz`). Written
//! clean-room; no JDK or prior-port source consulted.

use super::integer::parse_int;
use crate::java::to_lower_case;
use crate::java::unicode::character::{is_letter, is_letter_or_digit, is_whitespace};

const COLON: u16 = b':' as u16;
const SLASH: u16 = b'/' as u16;
const QUESTION: u16 = b'?' as u16;
const HASH: u16 = b'#' as u16;
const AT: u16 = b'@' as u16;
const OPEN: u16 = b'[' as u16;
const CLOSE: u16 = b']' as u16;
const PERCENT: u16 = b'%' as u16;
const DOT: u16 = b'.' as u16;

const MALFORMED: &str = "java.net.MalformedURLException";
const ILLEGAL_ARGUMENT: &str = "java.lang.IllegalArgumentException";
const NULL_POINTER: &str = "java.lang.NullPointerException";

/// An exception `new URL(spec)` throws, with its cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UrlError {
    /// The exception class.
    pub(crate) class: &'static str,
    /// The message.
    pub(crate) message: Vec<u16>,
    /// The cause.
    pub(crate) cause: Option<Box<UrlError>>,
    /// The protocol, when the error is `unknown protocol`: one the JVM
    /// has no built-in handler for (in the Sling process, a framework
    /// bundle may serve it).
    pub(crate) unknown_protocol: Option<String>,
}

impl UrlError {
    fn new(class: &'static str, message: Vec<u16>) -> Self {
        Self {
            class,
            message,
            cause: None,
            unknown_protocol: None,
        }
    }

    fn text(class: &'static str, message: &str) -> Self {
        Self::new(class, message.encode_utf16().collect())
    }

    /// What `URL` makes of an exception its protocol handler threw: a
    /// `MalformedURLException` with the same message, caused by it.
    fn wrapped(self) -> Self {
        Self {
            class: MALFORMED,
            message: self.message.clone(),
            cause: Some(Box::new(self)),
            unknown_protocol: None,
        }
    }

    /// `toString()`: the class, and `: message` (there always is one).
    pub(crate) fn to_units(&self) -> Vec<u16> {
        let mut out: Vec<u16> = self.class.encode_utf16().collect();
        out.extend(": ".encode_utf16());
        out.extend_from_slice(&self.message);
        out
    }
}

/// A parsed URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Url {
    /// `getProtocol()`, lower-cased.
    pub(crate) protocol: String,
    /// `getAuthority()`.
    pub(crate) authority: Option<Vec<u16>>,
    /// `getUserInfo()`.
    pub(crate) user_info: Option<Vec<u16>>,
    /// `getHost()`.
    pub(crate) host: Vec<u16>,
    /// `getPort()`.
    pub(crate) port: i32,
    /// `getPath()`.
    pub(crate) path: Option<Vec<u16>>,
    /// `getQuery()`.
    pub(crate) query: Option<Vec<u16>>,
    /// `getRef()`.
    pub(crate) reference: Option<Vec<u16>>,
}

fn find(text: &[u16], from: usize, to: usize, unit: u16) -> Option<usize> {
    (from..to).find(|&index| text[index] == unit)
}

fn starts_with_ignoring_case(text: &[u16], prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.iter().zip(prefix.bytes()).all(|(&unit, byte)| {
            u8::try_from(unit).is_ok_and(|unit| unit.eq_ignore_ascii_case(&byte))
        })
}

/// Whether `name` (as written) may be a protocol: a letter, then letters,
/// digits, `.`, `+` or `-`.
fn is_valid_protocol(name: &[u16]) -> bool {
    let Some((&first, rest)) = name.split_first() else {
        return false;
    };
    is_letter(u32::from(first))
        && rest.iter().all(|&unit| {
            is_letter_or_digit(u32::from(unit))
                || [DOT, u16::from(b'+'), u16::from(b'-')].contains(&unit)
        })
}

impl Url {
    /// `new URL(spec)`.
    pub(crate) fn parse(spec: &[u16]) -> Result<Self, UrlError> {
        let mut limit = spec.len();
        while limit > 0 && spec[limit - 1] <= 0x20 {
            limit -= 1;
        }
        let mut start = 0;
        while start < limit && spec[start] <= 0x20 {
            start += 1;
        }
        if starts_with_ignoring_case(&spec[start..limit], "url:") {
            start += 4;
        }
        let no_protocol = || {
            let mut message: Vec<u16> = "no protocol: ".encode_utf16().collect();
            message.extend_from_slice(spec);
            UrlError::new(MALFORMED, message)
        };
        if spec.get(start) == Some(&HASH) {
            return Err(no_protocol());
        }
        let mut protocol = None;
        let scan_from = start;
        for index in scan_from..limit {
            let unit = spec[index];
            if unit == SLASH {
                break;
            }
            if unit == COLON {
                // The name is lower-cased first, then checked.
                let name = to_lower_case(&spec[scan_from..index]);
                if is_valid_protocol(&name) {
                    protocol = Some(String::from_utf16_lossy(&name));
                    start = index + 1;
                }
                break;
            }
        }
        let protocol = protocol.ok_or_else(no_protocol)?;
        if !matches!(
            protocol.as_str(),
            "file" | "ftp" | "http" | "https" | "jar" | "jmod" | "jrt" | "mailto"
        ) {
            return Err(UrlError {
                unknown_protocol: Some(protocol.clone()),
                ..UrlError::text(MALFORMED, &format!("unknown protocol: {protocol}"))
            });
        }
        let mut reference = None;
        if let Some(hash) = find(spec, start, limit, HASH) {
            reference = Some(spec[hash + 1..limit].to_vec());
            limit = hash;
        }
        let mut url = Self {
            protocol,
            authority: None,
            user_info: None,
            host: Vec::new(),
            port: -1,
            path: None,
            query: None,
            reference,
        };
        let parsed = match url.protocol.as_str() {
            "mailto" => url.parse_mailto(&spec[start..limit]),
            "jar" => url.parse_jar(spec, start, limit),
            _ => url.parse_hierarchical(&spec[start..limit]),
        };
        parsed.map_err(UrlError::wrapped)?;
        url.check_characters().map_err(UrlError::wrapped)?;
        Ok(url)
    }

    /// `new URL(spec)` of Rust text.
    pub(crate) fn parse_str(spec: &str) -> Result<Self, UrlError> {
        let units: Vec<u16> = spec.encode_utf16().collect();
        Self::parse(&units)
    }

    /// Splits `file` into the path and the query, after its first `?` (or
    /// its last, for `mailto:` and `jar:`).
    fn set_file(&mut self, file: &[u16]) {
        let question = if self.protocol == "mailto" || self.protocol == "jar" {
            file.iter().rposition(|&unit| unit == QUESTION)
        } else {
            find(file, 0, file.len(), QUESTION)
        };
        match question {
            Some(question) => {
                self.path = Some(file[..question].to_vec());
                self.query = Some(file[question + 1..].to_vec());
            }
            None => self.path = Some(file.to_vec()),
        }
    }

    /// The `mailto:` handler: the address is all of the part, which may
    /// not be blank; the reference is dropped.
    fn parse_mailto(&mut self, part: &[u16]) -> Result<(), UrlError> {
        if part.iter().all(|&unit| is_whitespace(u32::from(unit))) {
            return Err(UrlError::text(
                "java.lang.RuntimeException",
                "No email address",
            ));
        }
        self.reference = None;
        self.set_file(part);
        Ok(())
    }

    /// The `jar:` handler: `<url>!/{entry}`, the URL before the last `!/`
    /// parsing itself.
    fn parse_jar(&mut self, spec: &[u16], start: usize, limit: usize) -> Result<(), UrlError> {
        let part = &spec[start..limit];
        // The jar handler takes the reference from the spec as given,
        // trailing controls and spaces included.
        if let Some(hash) = find(spec, start, spec.len(), HASH) {
            self.reference = Some(spec[hash + 1..].to_vec());
        }
        if starts_with_ignoring_case(part, "jar:") {
            return Err(UrlError::text(
                NULL_POINTER,
                "Nested JAR URLs are not supported",
            ));
        }
        // The whole spec, as given (untrimmed, any `url:` prefix kept),
        // decides whether this is a jar URL or one relative to none.
        if !starts_with_ignoring_case(spec, "jar:") {
            if part.is_empty() && self.reference.is_some() {
                return Ok(());
            }
            let message = if part.first() == Some(&SLASH) {
                "Cannot invoke \"String.length()\" because \"spec\" is null"
            } else {
                "Cannot invoke \"String.lastIndexOf(int)\" because \"ctxFile\" is null"
            };
            return Err(UrlError::text(NULL_POINTER, message));
        }
        let separator = part
            .windows(2)
            .rposition(|pair| pair == [u16::from(b'!'), SLASH])
            .ok_or_else(|| UrlError::text(NULL_POINTER, "no !/ in spec"))?;
        if let Err(inner) = Self::parse(&part[..separator]) {
            if inner.class != MALFORMED {
                return Err(inner);
            }
            let mut message: Vec<u16> = "invalid url: ".encode_utf16().collect();
            message.extend_from_slice(part);
            message.extend(" (".encode_utf16());
            message.extend(inner.to_units());
            message.push(u16::from(b')'));
            return Err(UrlError::new(NULL_POINTER, message));
        }
        self.set_file(part);
        Ok(())
    }

    /// The hierarchical protocols' parse: the query after the first `?`,
    /// a `//` authority (not `////`), the path.
    fn parse_hierarchical(&mut self, part: &[u16]) -> Result<(), UrlError> {
        let mut limit = part.len();
        if let Some(question) = find(part, 0, limit, QUESTION) {
            self.query = Some(part[question + 1..].to_vec());
            limit = question;
        }
        let mut start = 0;
        let unc = part[..limit].starts_with(&[SLASH; 4]);
        if !unc && part[..limit].starts_with(&[SLASH; 2]) {
            start = 2;
            let end = find(part, start, limit, SLASH).unwrap_or(limit);
            let authority = &part[start..end];
            self.authority = Some(authority.to_vec());
            self.server(authority)?;
            start = end;
            if !authority.is_empty() {
                self.path = Some(Vec::new());
            }
        }
        if start < limit || self.path.is_none() {
            self.path = Some(part[start..limit].to_vec());
        }
        Ok(())
    }

    /// The authority's user information, host and port.
    fn server(&mut self, authority: &[u16]) -> Result<(), UrlError> {
        let signs: Vec<usize> = (0..authority.len())
            .filter(|&index| authority[index] == AT)
            .collect();
        let host = match signs.as_slice() {
            [] => authority,
            [sign] => {
                self.user_info = Some(authority[..*sign].to_vec());
                &authority[sign + 1..]
            }
            _ => return Ok(()),
        };
        let invalid_authority = || {
            let mut message: Vec<u16> = "Invalid authority field: ".encode_utf16().collect();
            message.extend_from_slice(authority);
            UrlError::new(ILLEGAL_ARGUMENT, message)
        };
        let mut port_text = None;
        if host.first() == Some(&OPEN) {
            let close = find(host, 0, host.len(), CLOSE)
                .filter(|&close| close > 2)
                .ok_or_else(invalid_authority)?;
            let literal = &host[..=close];
            if !is_ipv6_literal(&host[1..close]) {
                let mut message: Vec<u16> = "Invalid host: ".encode_utf16().collect();
                message.extend_from_slice(literal);
                return Err(UrlError::new(ILLEGAL_ARGUMENT, message));
            }
            self.host = literal.to_vec();
            match host.get(close + 1) {
                None => {}
                Some(&COLON) => port_text = Some(&host[close + 2..]),
                Some(_) => return Err(invalid_authority()),
            }
        } else if let Some(colon) = find(host, 0, host.len(), COLON) {
            self.host = host[..colon].to_vec();
            port_text = Some(&host[colon + 1..]);
        } else {
            self.host = host.to_vec();
        }
        if let Some(text) = port_text.filter(|text| !text.is_empty()) {
            let port = parse_int(text)
                .map_err(|error| UrlError::new("java.lang.NumberFormatException", error.message))?;
            if port < -1 {
                return Err(UrlError::text(
                    ILLEGAL_ARGUMENT,
                    &format!("Invalid port number :{port}"),
                ));
            }
            self.port = port;
        }
        Ok(())
    }

    /// The characters `URL` refuses in the host, then the user
    /// information, or (when two `@` left no host) the authority.
    fn check_characters(&self) -> Result<(), UrlError> {
        if self.authority.is_none() {
            return Ok(());
        }
        if self.host.first() == Some(&OPEN) {
            if let Some(percent) = self.host.iter().position(|&unit| unit == PERCENT) {
                let scope = &self.host[percent + 1..self.host.len() - 1];
                check_part(scope, "IPv6 scoped address", b"[\\]", false)?;
            }
        } else {
            check_part(&self.host, "host", HOST_REFUSED, true)?;
        }
        if let Some(user_info) = &self.user_info {
            check_part(user_info, "user-info", b"[\\]", false)?;
        }
        let two_signs = self
            .authority
            .as_ref()
            .is_some_and(|authority| authority.iter().filter(|&&unit| unit == AT).count() > 1);
        if let Some(authority) = self.authority.as_ref().filter(|_| two_signs) {
            check_part(authority, "authority", b"\\", false)?;
        }
        Ok(())
    }

    /// `getFile()`: the path and `?query`.
    pub(crate) fn file(&self) -> Option<Vec<u16>> {
        let mut file = self.path.clone()?;
        if let Some(query) = &self.query {
            file.push(QUESTION);
            file.extend_from_slice(query);
        }
        Some(file)
    }

    #[cfg(test)]
    /// `getDefaultPort()`.
    pub(crate) fn default_port(&self) -> i32 {
        match self.protocol.as_str() {
            "http" => 80,
            "https" => 443,
            "ftp" => 21,
            _ => -1,
        }
    }

    /// `toExternalForm()`.
    pub(crate) fn external_form(&self) -> Vec<u16> {
        let mut out: Vec<u16> = self.protocol.encode_utf16().collect();
        out.push(COLON);
        if let Some(authority) = self
            .authority
            .as_ref()
            .filter(|authority| !authority.is_empty())
        {
            out.extend_from_slice(&[SLASH, SLASH]);
            out.extend_from_slice(authority);
        }
        if let Some(file) = self.file() {
            out.extend(file);
        }
        if let Some(reference) = &self.reference {
            out.push(HASH);
            out.extend_from_slice(reference);
        }
        out
    }
}

/// The printable ASCII characters refused in a host.
const HOST_REFUSED: &[u8] = b" \"<>[\\]^`{|}";

/// The characters refused in a host besides ASCII: those whose
/// compatibility form (as IDNA's Unicode 3.2 tables give it) holds a
/// `#`, `/`, `:`, `?` or `@`. Settled by `url-sweep` over the whole BMP.
const HOST_COMPATIBILITY_REFUSED: [u16; 17] = [
    0x2047, 0x2048, 0x2049, 0x2100, 0x2101, 0x2105, 0x2106, 0x2A74, 0xFE55, 0xFE56, 0xFE5F, 0xFE6B,
    0xFF03, 0xFF0F, 0xFF1A, 0xFF1F, 0xFF20,
];

/// Whether `URL` refuses `unit`: a control, one of `also`, or (in a host)
/// one of [`HOST_COMPATIBILITY_REFUSED`].
fn is_refused(unit: u16, also: &[u8], compatibility: bool) -> bool {
    unit < 0x20
        || unit == 0x7F
        || u8::try_from(unit).is_ok_and(|byte| also.contains(&byte))
        || (compatibility && HOST_COMPATIBILITY_REFUSED.contains(&unit))
}

/// Fails on the first refused character of `part`, naming `what`.
fn check_part(part: &[u16], what: &str, also: &[u8], compatibility: bool) -> Result<(), UrlError> {
    let Some(&unit) = part
        .iter()
        .find(|&&unit| is_refused(unit, also, compatibility))
    else {
        return Ok(());
    };
    let mut message: Vec<u16> = format!("Illegal character found in {what}: ")
        .encode_utf16()
        .collect();
    match unit {
        0x0D => message.extend("CR".encode_utf16()),
        0x0A => message.extend("LF".encode_utf16()),
        _ if unit < 0x20 || unit == 0x7F => {
            message.extend(format!("control char (code={unit})").encode_utf16());
        }
        _ => message.extend([u16::from(b'\''), unit, u16::from(b'\'')]),
    }
    Err(UrlError::new(ILLEGAL_ARGUMENT, message))
}

/// Whether `text` (between the brackets) is an IPv6 literal URL accepts:
/// groups of one to four hex digits, at most one `::`, an optional final
/// dotted quad, and an optional non-empty `%scope`.
fn is_ipv6_literal(text: &[u16]) -> bool {
    let (address, scope) = match find(text, 0, text.len(), PERCENT) {
        Some(percent) => (&text[..percent], Some(&text[percent + 1..])),
        None => (text, None),
    };
    if scope.is_some_and(<[u16]>::is_empty) {
        return false;
    }
    ipv6_pieces(address).is_some()
}

/// The 16-bit pieces of an IPv6 address in text form, or `None`.
fn ipv6_pieces(address: &[u16]) -> Option<usize> {
    let gap = address.windows(2).position(|pair| pair == [COLON, COLON]);
    let (head, tail) = match gap {
        Some(gap) => (&address[..gap], Some(&address[gap + 2..])),
        None => (address, None),
    };
    if tail.is_some_and(|tail| tail.windows(2).any(|pair| pair == [COLON, COLON])) {
        return None;
    }
    let head_pieces = groups(head, tail.is_none())?;
    let tail_pieces = match tail {
        Some(tail) => groups(tail, true)?,
        None => 0,
    };
    let total = head_pieces + tail_pieces;
    match gap {
        Some(_) if total <= 7 => Some(total),
        None if total == 8 => Some(total),
        _ => None,
    }
}

/// The pieces of a `:`-separated run of groups (empty for none); the last
/// group may be a dotted quad when `may_end_in_quad`.
fn groups(text: &[u16], may_end_in_quad: bool) -> Option<usize> {
    if text.is_empty() {
        return Some(0);
    }
    let parts: Vec<&[u16]> = text.split(|&unit| unit == COLON).collect();
    let mut pieces = 0;
    for (index, part) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        if last && may_end_in_quad && part.contains(&DOT) {
            if !is_dotted_quad(part) {
                return None;
            }
            pieces += 2;
        } else if !part.is_empty()
            && part.iter().all(|&unit| super::chars::is_hex(unit))
            && hex_value(part) <= 0xFFFF
        {
            pieces += 1;
        } else {
            return None;
        }
    }
    Some(pieces)
}

/// The value of hex digits, saturating.
fn hex_value(digits: &[u16]) -> u32 {
    digits.iter().fold(0u32, |value, &unit| {
        let digit = char::from_u32(u32::from(unit))
            .and_then(|digit| digit.to_digit(16))
            .unwrap_or(0);
        value.saturating_mul(16).saturating_add(digit)
    })
}

/// Four decimal parts of at most three digits, each at most 255.
fn is_dotted_quad(text: &[u16]) -> bool {
    let parts: Vec<&[u16]> = text.split(|&unit| unit == DOT).collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            (1..=3).contains(&part.len())
                && part.iter().all(|&unit| super::chars::is_digit(unit))
                && String::from_utf16_lossy(part)
                    .parse::<u16>()
                    .is_ok_and(|value| value <= 255)
        })
}
