//! `new java.net.URI(String)`: the RFC 2396 parse with the deviations the
//! `java.net.URI` Javadoc documents, over UTF-16 code units, with the
//! `URISyntaxException` reason and index the pinned image reports.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §2; references: RFC
//! 2396 (§3, Appendix A), RFC 2732, RFC 2373 §2.2 and the `java.net.URI`
//! Javadoc. Probe corpus: `tests/fixtures/clean-room/wp12-java-net/`
//! (`uri*.tsv.gz`). Written clean-room; no JDK or prior-port source
//! consulted.
//!
//! The parse reads the string left to right: a scheme when a `:` comes
//! before any `/`, `?` or `#`; an opaque part when the scheme is not
//! followed by `/`; otherwise an optional `//` authority, a path and a
//! query; then a fragment. An authority is parsed as a server
//! (`[userinfo@]host[:port]`) and, when that fails, accepted as a registry
//! name if every character allows it.

use super::chars::{Class, is_alpha, is_digit, is_hex};

/// `java.net.URISyntaxException`: why and where a string failed to parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UriSyntaxError {
    /// `getReason()`.
    pub(crate) reason: &'static str,
    /// `getIndex()`, `None` for -1.
    pub(crate) index: Option<usize>,
    /// `getInput()`.
    pub(crate) input: Vec<u16>,
}

impl UriSyntaxError {
    #[cfg(test)]
    /// `getMessage()`: the reason, ` at index N` when there is an index,
    /// then `: ` and the input.
    pub(crate) fn message(&self) -> Vec<u16> {
        let mut out: Vec<u16> = self.reason.encode_utf16().collect();
        if let Some(index) = self.index {
            out.extend(format!(" at index {index}").encode_utf16());
        }
        out.extend(": ".encode_utf16());
        out.extend_from_slice(&self.input);
        out
    }
}

/// The parts of a server-based authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Server {
    /// The raw user information, without its `@`.
    pub(crate) user_info: Option<Vec<u16>>,
    /// The host; an IPv6 literal keeps its brackets.
    pub(crate) host: Vec<u16>,
    /// The port, -1 when none was given (an empty port included).
    pub(crate) port: i32,
}

/// A parsed or constructed URI, its components raw (escapes kept).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Uri {
    /// The scheme as written.
    pub(crate) scheme: Option<Vec<u16>>,
    /// The raw scheme-specific part.
    pub(crate) scheme_specific_part: Vec<u16>,
    /// Whether the URI is opaque (a scheme not followed by `/`).
    pub(crate) opaque: bool,
    /// The raw authority; `None` when absent or empty.
    pub(crate) authority: Option<Vec<u16>>,
    /// The server parts when the authority is server-based.
    pub(crate) server: Option<Server>,
    /// The raw path; `None` for an opaque URI.
    pub(crate) path: Option<Vec<u16>>,
    /// The raw query.
    pub(crate) query: Option<Vec<u16>>,
    /// The raw fragment.
    pub(crate) fragment: Option<Vec<u16>>,
    /// The text: the input of a parsed URI, the rendering of a
    /// constructed one.
    pub(crate) text: Vec<u16>,
}

impl Uri {
    /// `new URI(text)`.
    pub(crate) fn parse(text: &[u16]) -> Result<Self, UriSyntaxError> {
        Parser::new(text).parse()
    }

    /// `new URI(text)` for Rust text.
    pub(crate) fn parse_str(text: &str) -> Result<Self, UriSyntaxError> {
        let units: Vec<u16> = text.encode_utf16().collect();
        Self::parse(&units)
    }

    #[cfg(test)]
    /// `getHost()`.
    pub(crate) fn host(&self) -> Option<&[u16]> {
        self.server.as_ref().map(|server| server.host.as_slice())
    }

    #[cfg(test)]
    /// `getPort()`.
    pub(crate) fn port(&self) -> i32 {
        self.server.as_ref().map_or(-1, |server| server.port)
    }

    #[cfg(test)]
    /// `getRawUserInfo()`.
    pub(crate) fn user_info(&self) -> Option<&[u16]> {
        self.server
            .as_ref()
            .and_then(|server| server.user_info.as_deref())
    }

    /// `isAbsolute()`.
    pub(crate) fn is_absolute(&self) -> bool {
        self.scheme.is_some()
    }
}

const COLON: u16 = b':' as u16;
const SLASH: u16 = b'/' as u16;
const QUESTION: u16 = b'?' as u16;
const HASH: u16 = b'#' as u16;
const AT: u16 = b'@' as u16;
const PERCENT: u16 = b'%' as u16;
const DOT: u16 = b'.' as u16;
const OPEN: u16 = b'[' as u16;
const CLOSE: u16 = b']' as u16;
const HYPHEN: u16 = b'-' as u16;

/// One parse of one string.
struct Parser<'input> {
    input: &'input [u16],
    uri: Uri,
}

impl<'input> Parser<'input> {
    fn new(input: &'input [u16]) -> Self {
        Self {
            input,
            uri: Uri {
                scheme: None,
                scheme_specific_part: Vec::new(),
                opaque: false,
                authority: None,
                server: None,
                path: None,
                query: None,
                fragment: None,
                text: input.to_vec(),
            },
        }
    }

    fn fail(&self, reason: &'static str, index: usize) -> UriSyntaxError {
        UriSyntaxError {
            reason,
            index: Some(index),
            input: self.input.to_vec(),
        }
    }

    fn fail_without_index(&self, reason: &'static str) -> UriSyntaxError {
        UriSyntaxError {
            reason,
            index: None,
            input: self.input.to_vec(),
        }
    }

    fn at(&self, index: usize, end: usize, unit: u16) -> bool {
        index < end && self.input[index] == unit
    }

    /// The first index in `from..end` holding one of `stops`, else `end`.
    fn find(&self, from: usize, end: usize, stops: &[u16]) -> usize {
        (from..end)
            .find(|&index| stops.contains(&self.input[index]))
            .unwrap_or(end)
    }

    /// Advances over `from..end` while the units belong to `class`,
    /// escapes included when the class takes them; a `%` not followed by
    /// two hex digits there fails the parse.
    fn scan(&self, from: usize, end: usize, class: Class) -> Result<usize, UriSyntaxError> {
        let mut index = from;
        while index < end {
            let unit = self.input[index];
            if unit == PERCENT && class.takes_escapes() {
                let escaped = index + 2 < end
                    && is_hex(self.input[index + 1])
                    && is_hex(self.input[index + 2]);
                if !escaped {
                    return Err(self.fail("Malformed escape pair", index));
                }
                index += 3;
            } else if class.contains(unit) {
                index += 1;
            } else {
                break;
            }
        }
        Ok(index)
    }

    /// Requires every unit of `from..end` to belong to `class`.
    fn check(
        &self,
        from: usize,
        end: usize,
        class: Class,
        what: &'static str,
    ) -> Result<(), UriSyntaxError> {
        let stop = self.scan(from, end, class)?;
        if stop < end {
            return Err(self.fail(what, stop));
        }
        Ok(())
    }

    fn parse(mut self) -> Result<Uri, UriSyntaxError> {
        let end = self.input.len();
        let colon = self.find(0, end, &[COLON, SLASH, QUESTION, HASH]);
        let mut at = if self.at(colon, end, COLON) {
            self.scheme(colon)?;
            let start = colon + 1;
            if start == end {
                return Err(self.fail("Expected scheme-specific part", start));
            }
            if self.at(start, end, SLASH) {
                self.hierarchical(start, end)?
            } else {
                let stop = self.find(start, end, &[HASH]);
                if stop == start {
                    return Err(self.fail("Expected scheme-specific part", start));
                }
                self.check(start, stop, Class::Uric, "Illegal character in opaque part")?;
                self.uri.opaque = true;
                stop
            }
        } else {
            self.hierarchical(0, end)?
        };
        let ssp_start = self
            .uri
            .scheme
            .as_ref()
            .map_or(0, |scheme| scheme.len() + 1);
        self.uri.scheme_specific_part = self.input[ssp_start..at].to_vec();
        if self.at(at, end, HASH) {
            self.check(at + 1, end, Class::Uric, "Illegal character in fragment")?;
            self.uri.fragment = Some(self.input[at + 1..end].to_vec());
            at = end;
        }
        if at < end {
            return Err(self.fail("end of URI", at));
        }
        Ok(self.uri)
    }

    /// The scheme, ending at the `:` at `colon`.
    fn scheme(&mut self, colon: usize) -> Result<(), UriSyntaxError> {
        if colon == 0 {
            return Err(self.fail("Expected scheme name", 0));
        }
        if !is_alpha(self.input[0]) {
            return Err(self.fail("Illegal character in scheme name", 0));
        }
        let stop = self.scan(1, colon, Class::Scheme)?;
        if stop < colon {
            return Err(self.fail("Illegal character in scheme name", stop));
        }
        self.uri.scheme = Some(self.input[..colon].to_vec());
        Ok(())
    }

    /// `[//authority] path [?query]` from `start`; where it stops.
    fn hierarchical(&mut self, start: usize, end: usize) -> Result<usize, UriSyntaxError> {
        let mut at = start;
        if self.at(at, end, SLASH) && self.at(at + 1, end, SLASH) {
            at += 2;
            let stop = self.find(at, end, &[SLASH, QUESTION, HASH]);
            if stop > at {
                self.authority(at, stop)?;
            } else if stop >= end {
                return Err(self.fail("Expected authority", at));
            }
            at = stop;
        }
        let stop = self.find(at, end, &[QUESTION, HASH]);
        self.check(at, stop, Class::Path, "Illegal character in path")?;
        self.uri.path = Some(self.input[at..stop].to_vec());
        at = stop;
        if self.at(at, end, QUESTION) {
            let stop = self.find(at + 1, end, &[HASH]);
            self.check(at + 1, stop, Class::Uric, "Illegal character in query")?;
            self.uri.query = Some(self.input[at + 1..stop].to_vec());
            at = stop;
        }
        Ok(at)
    }

    /// The non-empty authority `start..end`: a server when it parses as
    /// one, else a registry name when its characters allow.
    fn authority(&mut self, start: usize, end: usize) -> Result<(), UriSyntaxError> {
        if self.scan(start, end, Class::Authority)? < end {
            // Escapes are checked as far as a registry name runs (across
            // brackets when it starts with `]`); the failure is reported
            // where it stops, or at an earlier bracket.
            let stop = self.registry_or_bracket(start, end)?;
            let at = self.find(start, stop, &[OPEN, CLOSE]);
            return Err(self.fail("Illegal character in authority", at));
        }
        self.uri.authority = Some(self.input[start..end].to_vec());
        match self.server(start, end) {
            Ok(server) => {
                self.uri.server = Some(server);
                Ok(())
            }
            Err(error) => {
                self.registry_or_bracket(start, end)?;
                if self.scan(start, end, Class::Registry)? == end {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    /// Advances over registry characters and escapes, and over brackets
    /// too when the authority starts with `]`; a `%` not followed
    /// by two hex digits fails the parse.
    fn registry_or_bracket(&self, start: usize, end: usize) -> Result<usize, UriSyntaxError> {
        if !self.at(start, end, CLOSE) {
            return self.scan(start, end, Class::Registry);
        }
        let mut at = start;
        loop {
            at = self.scan(at, end, Class::Registry)?;
            if self.at(at, end, OPEN) || self.at(at, end, CLOSE) {
                at += 1;
            } else {
                return Ok(at);
            }
        }
    }

    /// `[userinfo@]host[:port]`, which must take all of `start..end`.
    fn server(&self, start: usize, end: usize) -> Result<Server, UriSyntaxError> {
        let mut at = start;
        let mut user_info = None;
        let sign = self.find(start, end, &[AT]);
        if sign < end {
            self.check(
                start,
                sign,
                Class::UserInfo,
                "Illegal character in user info",
            )?;
            user_info = Some(self.input[start..sign].to_vec());
            at = sign + 1;
        }
        let host_start = at;
        if self.at(at, end, OPEN) {
            let close = self.find(at + 1, end, &[CLOSE]);
            if close <= at + 1 || close >= end {
                return Err(self.fail("Expected closing bracket for IPv6 address", close));
            }
            self.ipv6_reference(at + 1, close)?;
            at = close + 1;
            if at < end && self.input[at] != COLON {
                return Err(self.fail("Expected port number", at));
            }
        } else {
            let stop = self.ipv4(at, end, false)?;
            at = if stop > at {
                stop
            } else {
                self.hostname(at, end)?
            };
        }
        let host = self.input[host_start..at].to_vec();
        let mut port = -1;
        if self.at(at, end, COLON) {
            at += 1;
            let digits = (at..end)
                .find(|&index| !is_digit(self.input[index]))
                .unwrap_or(end);
            if digits < end {
                return Err(self.fail("Illegal character in port number", digits));
            }
            if digits > at {
                port = self.port(at, digits)?;
            }
            at = digits;
        }
        if at < end {
            return Err(self.fail("Illegal character in port number", at));
        }
        Ok(Server {
            user_info,
            host,
            port,
        })
    }

    /// The decimal port `start..end`, which must fit an `int`.
    fn port(&self, start: usize, end: usize) -> Result<i32, UriSyntaxError> {
        let mut value: i64 = 0;
        for &unit in &self.input[start..end] {
            value = value * 10 + i64::from(unit - u16::from(b'0'));
            if value > i64::from(i32::MAX) {
                return Err(self.fail("Malformed port number", start));
            }
        }
        i32::try_from(value).map_err(|_| self.fail("Malformed port number", start))
    }

    /// An IPv6 literal between brackets, `start..end`, with an optional
    /// `%scope`.
    fn ipv6_reference(&self, start: usize, end: usize) -> Result<(), UriSyntaxError> {
        let percent = self.find(start, end, &[PERCENT]);
        self.ipv6(start, percent)?;
        if percent < end {
            if percent + 1 == end {
                return Err(self.fail_without_index("scope id expected"));
            }
            self.check(
                percent + 1,
                end,
                Class::Scope,
                "Illegal character in scope id",
            )?;
        }
        Ok(())
    }

    fn at_gap(&self, index: usize, end: usize) -> bool {
        self.at(index, end, COLON) && self.at(index + 1, end, COLON)
    }

    /// RFC 2373 `IPv6address`, which must take all of `start..end`.
    fn ipv6(&self, start: usize, end: usize) -> Result<(), UriSyntaxError> {
        let mut bytes = 0;
        let mut compressed = false;
        let at = match self.hex_sequence(start, end, &mut bytes)? {
            Some(stop) if self.at_gap(stop, end) => {
                compressed = true;
                self.after_gap(stop + 2, end, &mut bytes)?
            }
            Some(stop) if self.at(stop, end, COLON) => {
                bytes += 4;
                self.dotted_quad(stop + 1, end, "Expected IPv4 address")?
            }
            Some(stop) => stop,
            None if self.at_gap(start, end) => {
                compressed = true;
                self.after_gap(start + 2, end, &mut bytes)?
            }
            None => return Err(self.fail("Malformed IPv6 address", start)),
        };
        if at < end {
            return Err(self.fail("Malformed IPv6 address", start));
        }
        if bytes > 16 {
            return Err(self.fail("IPv6 address too long", start));
        }
        if !compressed && bytes < 16 {
            return Err(self.fail("IPv6 address too short", start));
        }
        if compressed && bytes == 16 {
            return Err(self.fail("Malformed IPv6 address", start));
        }
        Ok(())
    }

    /// What follows `::`: nothing, hex pieces, hex pieces and an IPv4
    /// address, or an IPv4 address.
    fn after_gap(
        &self,
        start: usize,
        end: usize,
        bytes: &mut usize,
    ) -> Result<usize, UriSyntaxError> {
        const EXPECTED: &str = "Expected hex digits or IPv4 address";
        if start == end {
            return Ok(start);
        }
        match self.hex_sequence(start, end, bytes)? {
            Some(stop) if self.at(stop, end, COLON) => {
                *bytes += 4;
                self.dotted_quad(stop + 1, end, EXPECTED)
            }
            Some(stop) => Ok(stop),
            None => {
                *bytes += 4;
                self.dotted_quad(start, end, EXPECTED)
            }
        }
    }

    /// The end of the hex digits from `start`.
    fn hex_digits(&self, start: usize, end: usize) -> usize {
        (start..end)
            .find(|&index| !is_hex(self.input[index]))
            .unwrap_or(end)
    }

    /// `hex4 *(":" hex4)` from `start`, stopping before `::` and before a
    /// `:` that introduces an IPv4 address; `None` when `start` holds no
    /// hex piece (or the first piece is an IPv4 address). Counts two bytes
    /// a piece.
    fn hex_sequence(
        &self,
        start: usize,
        end: usize,
        bytes: &mut usize,
    ) -> Result<Option<usize>, UriSyntaxError> {
        let stop = self.hex_digits(start, end);
        if stop == start || self.at(stop, end, DOT) {
            return Ok(None);
        }
        if stop - start > 4 {
            return Err(self.fail("IPv6 hexadecimal digit sequence too long", start));
        }
        *bytes += 2;
        let mut at = stop;
        while self.at(at, end, COLON) && !self.at_gap(at, end) {
            let piece = at + 1;
            let stop = self.hex_digits(piece, end);
            if stop == piece {
                return Err(self.fail("Expected digits for an IPv6 address", piece));
            }
            if self.at(stop, end, DOT) {
                break;
            }
            if stop - piece > 4 {
                return Err(self.fail("IPv6 hexadecimal digit sequence too long", piece));
            }
            *bytes += 2;
            at = stop;
        }
        Ok(Some(at))
    }

    /// A dotted quad that must take all of `start..end`: when the units
    /// there are not all digits and dots, `reason` at `start`; otherwise
    /// a missing part or separator, or a part over 255, is a malformed
    /// IPv4 address.
    fn dotted_quad(
        &self,
        start: usize,
        end: usize,
        reason: &'static str,
    ) -> Result<usize, UriSyntaxError> {
        let stop = (start..end)
            .find(|&index| !(is_digit(self.input[index]) || self.input[index] == DOT))
            .unwrap_or(end);
        if stop == start || stop != end {
            return Err(self.fail(reason, start));
        }
        let mut at = start;
        for part in 0..4 {
            if part > 0 {
                if !self.at(at, end, DOT) {
                    return Err(self.fail("Malformed IPv4 address", at));
                }
                at += 1;
            }
            let digits = (at..end)
                .find(|&index| !is_digit(self.input[index]))
                .unwrap_or(end);
            if digits == at {
                return Err(self.fail("Malformed IPv4 address", at));
            }
            let mut value: u64 = 0;
            for &unit in &self.input[at..digits] {
                value = value
                    .saturating_mul(10)
                    .saturating_add(u64::from(unit - u16::from(b'0')));
            }
            if value > 255 {
                return Err(self.fail("Malformed IPv4 address", at));
            }
            at = digits;
        }
        if at < end {
            return Err(self.fail("Malformed IPv4 address", at));
        }
        Ok(at)
    }

    /// A dotted-quad IPv4 address from `start`. Outside brackets
    /// (`strict` false) it counts only when it is followed by the end or
    /// `:` and every part fits a byte; otherwise nothing is taken
    /// (`start` is returned). Inside brackets anything else fails.
    fn ipv4(&self, start: usize, end: usize, strict: bool) -> Result<usize, UriSyntaxError> {
        let mut at = start;
        let mut values = [0u64; 4];
        for (part, value) in values.iter_mut().enumerate() {
            if part > 0 {
                if !self.at(at, end, DOT) {
                    return self.not_ipv4(start, at, strict);
                }
                at += 1;
            }
            let digits = (at..end)
                .find(|&index| !is_digit(self.input[index]))
                .unwrap_or(end);
            if digits == at {
                return self.not_ipv4(start, at, strict);
            }
            for &unit in &self.input[at..digits] {
                *value = value
                    .saturating_mul(10)
                    .saturating_add(u64::from(unit - u16::from(b'0')));
            }
            at = digits;
        }
        let follows_well = at == end || (!strict && self.input[at] == COLON);
        if !follows_well {
            return self.not_ipv4(start, at, strict);
        }
        if values.iter().any(|&value| value > 255) {
            return self.not_ipv4(start, start, strict);
        }
        Ok(at)
    }

    fn not_ipv4(&self, start: usize, at: usize, strict: bool) -> Result<usize, UriSyntaxError> {
        if strict {
            Err(self.fail("Malformed IPv4 address", at))
        } else {
            Ok(start)
        }
    }

    /// RFC 2396 `hostname` from `start`; where it stops (the end or `:`).
    fn hostname(&self, start: usize, end: usize) -> Result<usize, UriSyntaxError> {
        let mut at = start;
        let mut last_label = None;
        while at < end && super::chars::is_alphanum(self.input[at]) {
            let label = at;
            let stop = (at + 1..end)
                .find(|&index| {
                    let unit = self.input[index];
                    !(super::chars::is_alphanum(unit) || unit == HYPHEN)
                })
                .unwrap_or(end);
            if self.input[stop - 1] == HYPHEN {
                return Err(self.fail("Illegal character in hostname", stop - 1));
            }
            last_label = Some(label);
            at = stop;
            if !self.at(at, end, DOT) {
                break;
            }
            at += 1;
        }
        if at < end && self.input[at] != COLON {
            return Err(self.fail("Illegal character in hostname", at));
        }
        let Some(last) = last_label else {
            return Err(self.fail("Expected hostname", start));
        };
        if last > start && !is_alpha(self.input[last]) {
            return Err(self.fail("Illegal character in hostname", last));
        }
        Ok(at)
    }
}
