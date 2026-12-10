//! `java.net.URI`, as far as `expandSystemIdStrictOff1` uses it: the
//! RFC 2396 parse (which, unlike Xerces' `URI`, takes non-ASCII
//! characters), `resolve` against a base, `normalize`'s path rewriting and
//! `toString`, server-based and registry-based authorities alike.

use super::super::super::super::super::jdk_character;

/// Why a spec does not parse: `URISyntaxException`.
#[derive(Debug)]
pub(super) enum JavaUriError {
    /// `URISyntaxException`.
    Syntax,
}

/// A server-based authority's parts.
#[derive(Clone, Debug)]
struct Server {
    /// `userInfo`.
    user_info: Option<String>,
    /// `host`, an IPv6 address with its brackets.
    host: String,
    /// `port`, -1 when absent.
    port: i32,
}

/// A parsed URI.
#[derive(Debug)]
pub(super) struct JavaUri {
    /// The scheme.
    pub(super) scheme: Option<String>,
    /// The authority as written (`None` also for the empty one).
    authority: Option<String>,
    /// The authority's parts, when it parsed as a server.
    server: Option<Server>,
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
            server: None,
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
                let parser = Parser { chars, end };
                self.server = parser.authority(at)?;
                self.authority = Some(chars[at..end].iter().collect());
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
                base.authority().as_deref(),
                &base.path,
                base.query.as_deref(),
                self.fragment.as_deref(),
            );
        }
        let (authority, path) = if self.authority.is_some() {
            (self.authority(), self.path.clone())
        } else if self.path.starts_with('/') {
            (base.authority(), self.path.clone())
        } else {
            (
                base.authority(),
                resolve_path(&base.path, &self.path, base.scheme.is_some()),
            )
        };
        render(
            base.scheme.as_deref(),
            authority.as_deref(),
            &path,
            self.query.as_deref(),
            self.fragment.as_deref(),
        )
    }
}

impl JavaUri {
    /// The authority as `defineString` writes it: a server's user
    /// information, host (bracketed when it holds a colon and is not) and
    /// port, else the registry name as written.
    fn authority(&self) -> Option<String> {
        let Some(server) = &self.server else {
            return self.authority.clone();
        };
        let mut out = String::new();
        if let Some(user_info) = &server.user_info {
            out.push_str(user_info);
            out.push('@');
        }
        let brackets = server.host.contains(':')
            && !server.host.starts_with('[')
            && !server.host.ends_with(']');
        if brackets {
            out.push('[');
        }
        out.push_str(&server.host);
        if brackets {
            out.push(']');
        }
        if server.port != -1 {
            out.push(':');
            out.push_str(&server.port.to_string());
        }
        Some(out)
    }
}

/// RFC 2396 `alphanum`.
fn is_alphanumeric(unit: char) -> bool {
    unit.is_ascii_alphanumeric()
}

/// `userinfo`'s characters, escapes apart.
fn is_user_info(unit: char) -> bool {
    is_unreserved(unit) || ";:&=+$,".contains(unit)
}

/// `reg_name`'s characters, escapes apart.
fn is_registry(unit: char) -> bool {
    is_unreserved(unit) || "$,;:@&=+".contains(unit)
}

/// `L_SERVER`: a server-based authority's characters, escapes apart.
fn is_server(unit: char) -> bool {
    is_user_info(unit) || is_alphanumeric(unit) || ".:@[]-".contains(unit)
}

/// `L_SERVER_PERCENT`: the same and `%`.
fn is_server_percent(unit: char) -> bool {
    is_server(unit) || unit == '%'
}

/// `scope_id`.
fn is_scope_id(unit: char) -> bool {
    is_alphanumeric(unit) || "_.".contains(unit)
}

/// The `Parser` of `java.net.URI` over an authority ending at `end`.
struct Parser<'a> {
    chars: &'a [char],
    end: usize,
}

type Parsed<T> = Result<T, JavaUriError>;

impl Parser<'_> {
    /// `at(p, n, c)` with this parser's end.
    fn at(&self, at: usize, unit: char) -> bool {
        at < self.end && self.chars[at] == unit
    }

    /// `at(p, n, c)` with an end of its own.
    fn at_before(&self, at: usize, end: usize, unit: char) -> bool {
        at < end && self.chars[at] == unit
    }

    /// `scan(start, n, lowMask, highMask)`; `escaped` when the mask holds
    /// `L_ESCAPED`, whose malformed pair fails the parse.
    fn scan(
        &self,
        start: usize,
        end: usize,
        valid: fn(char) -> bool,
        escaped: bool,
    ) -> Parsed<usize> {
        let mut at = start;
        while at < end {
            let unit = self.chars[at];
            if unit != '\0' && valid(unit) {
                at += 1;
                continue;
            }
            if escaped {
                if unit == '%' {
                    let pair = at + 3 <= end
                        && self.chars[at + 1].is_ascii_hexdigit()
                        && self.chars[at + 2].is_ascii_hexdigit();
                    if !pair {
                        return Err(JavaUriError::Syntax);
                    }
                    at += 3;
                    continue;
                }
                if is_other(unit) {
                    at += 1;
                    continue;
                }
            }
            break;
        }
        Ok(at)
    }

    /// `scan(start, end, stop)`: the first index holding `stop`, or `end`.
    fn find(&self, start: usize, end: usize, stop: char) -> usize {
        self.chars[start..end]
            .iter()
            .position(|&unit| unit == stop)
            .map_or(end, |at| at + start)
    }

    /// `parseAuthority`: the server's parts, `None` for a registry name.
    fn authority(&self, start: usize) -> Parsed<Option<Server>> {
        let end = self.end;
        let server_chars = if self.find(start, end, ']') > start {
            self.scan(start, end, is_server_percent, true)? == end
        } else {
            self.scan(start, end, is_server, true)? == end
        };
        let registry_chars = self.scan(start, end, is_registry, true)? == end;
        if registry_chars && !server_chars {
            return Ok(None);
        }
        let skip = registry_chars;
        let mut reached = start;
        let mut server = None;
        let mut failed = false;
        if server_chars {
            match self.server(start, skip) {
                Ok((at, _)) if at < end => {
                    if !skip {
                        return Err(JavaUriError::Syntax);
                    }
                }
                Ok((at, parsed)) => {
                    reached = at;
                    server = parsed;
                }
                Err(error) => {
                    let _ = error;
                    failed = true;
                }
            }
        }
        if reached < end {
            if registry_chars {
                return Ok(None);
            }
            let _ = failed;
            return Err(JavaUriError::Syntax);
        }
        Ok(server)
    }

    /// `parseServer`: where it stopped, and the parts when it read a host.
    fn server(&self, start: usize, skip: bool) -> Parsed<(usize, Option<Server>)> {
        let end = self.end;
        let mut at = start;
        let mut user_info = None;
        let found = self.find(at, end, '@');
        if found < end {
            if self.scan(at, found, is_user_info, true)? < found {
                return Err(JavaUriError::Syntax);
            }
            user_info = Some(self.chars[at..found].iter().collect::<String>());
            at = found + 1;
        }
        let host;
        if self.at(at, '[') {
            at += 1;
            let close = self.find(at, end, ']');
            if !(close > at && self.at(close, ']')) {
                return Err(JavaUriError::Syntax);
            }
            let percent = self.find(at, close, '%');
            if percent > at {
                self.ipv6(at, percent)?;
                if percent + 1 == close {
                    return Err(JavaUriError::Syntax);
                }
                if percent + 1 < close && self.scan(percent + 1, close, is_scope_id, false)? < close
                {
                    return Err(JavaUriError::Syntax);
                }
            } else {
                self.ipv6(at, close)?;
            }
            host = Some(self.chars[at - 1..=close].iter().collect::<String>());
            at = close + 1;
        } else {
            match self.ipv4_address(at) {
                Some(reached) if reached > at => {
                    host = Some(self.chars[at..reached].iter().collect());
                    at = reached;
                }
                _ => match self.hostname(at, skip)? {
                    (reached, None) => return Ok((reached, None)),
                    (reached, Some(name)) => {
                        host = Some(name);
                        at = reached;
                    }
                },
            }
        }
        let mut port = -1;
        if self.at(at, ':') {
            at += 1;
            let stop = self.find(at, end, '/');
            if stop > at {
                if self.scan(at, stop, |unit| unit.is_ascii_digit(), false)? < stop {
                    return Err(JavaUriError::Syntax);
                }
                let digits: String = self.chars[at..stop].iter().collect();
                port = digits.parse::<i32>().map_err(|_| JavaUriError::Syntax)?;
                at = stop;
            }
        } else if at < end && skip {
            return Ok((at, None));
        }
        if at < end {
            return Err(JavaUriError::Syntax);
        }
        let server = host.map(|host| Server {
            user_info,
            host,
            port,
        });
        Ok((at, server))
    }

    /// `scanByte`.
    fn byte(&self, start: usize, end: usize) -> usize {
        let Ok(stop) = self.scan(start, end, |unit| unit.is_ascii_digit(), false) else {
            return start;
        };
        if stop <= start {
            return stop;
        }
        let mut first = start;
        while first < stop && self.chars[first] == '0' {
            first += 1;
        }
        let significant = stop - first;
        if significant < 3 {
            return stop;
        }
        if significant > 3 {
            return start;
        }
        let value: u32 = self.chars[first..stop]
            .iter()
            .fold(0, |value, unit| value * 10 + unit.to_digit(10).unwrap_or(0));
        if value > 255 { start } else { stop }
    }

    /// `scanIPv4Address`: `Ok(None)` for Java's -1.
    fn scan_ipv4(&self, start: usize, end: usize, strict: bool) -> Parsed<Option<usize>> {
        let digits_or_dots = self.scan(
            start,
            end,
            |unit| unit.is_ascii_digit() || unit == '.',
            false,
        )?;
        if digits_or_dots <= start || (strict && digits_or_dots != end) {
            return Ok(None);
        }
        let limit = digits_or_dots;
        let mut at = start;
        let mut complete = false;
        for part in 0..7 {
            let next = if part % 2 == 0 {
                self.byte(at, limit)
            } else if self.at_before(at, limit, '.') {
                at + 1
            } else {
                at
            };
            if next <= at {
                break;
            }
            at = next;
            if part == 6 {
                complete = next >= limit;
            }
        }
        if complete {
            return Ok(Some(at));
        }
        if strict {
            return Err(JavaUriError::Syntax);
        }
        Ok(None)
    }

    /// `takeIPv4Address`.
    fn take_ipv4(&self, start: usize, end: usize) -> Parsed<usize> {
        match self.scan_ipv4(start, end, true)? {
            Some(at) if at > start => Ok(at),
            _ => Err(JavaUriError::Syntax),
        }
    }

    /// `parseIPv4Address`: where the address ends, `None` for -1.
    fn ipv4_address(&self, start: usize) -> Option<usize> {
        let at = self.scan_ipv4(start, self.end, false).ok()??;
        if at > start && at < self.end && self.chars[at] != ':' {
            return None;
        }
        Some(at)
    }

    /// `parseHostname`: where it stopped, and the host when it read one
    /// (none when `skip` let an illegal character end it).
    fn hostname(&self, start: usize, skip: bool) -> Parsed<(usize, Option<String>)> {
        let end = self.end;
        let mut at = start;
        let mut last = None;
        loop {
            let stop = self.scan(at, end, is_alphanumeric, false)?;
            if stop <= at {
                break;
            }
            last = Some(at);
            at = stop;
            let stop = self.scan(at, end, |unit| is_alphanumeric(unit) || unit == '-', false)?;
            if stop > at {
                if self.chars[stop - 1] == '-' {
                    return Err(JavaUriError::Syntax);
                }
                at = stop;
            }
            if !self.at(at, '.') {
                break;
            }
            at += 1;
            if at >= end {
                break;
            }
        }
        if at < end && !self.at(at, ':') {
            if skip {
                return Ok((at, None));
            }
            return Err(JavaUriError::Syntax);
        }
        let Some(last) = last else {
            return Err(JavaUriError::Syntax);
        };
        if last > start && !self.chars[last].is_ascii_alphabetic() {
            return Err(JavaUriError::Syntax);
        }
        Ok((at, Some(self.chars[start..at].iter().collect())))
    }

    /// `parseIPv6Reference` over `start..end`.
    fn ipv6(&self, start: usize, end: usize) -> Parsed<usize> {
        let mut bytes = 0;
        let mut compressed = false;
        let mut at = start;
        let double = |at: usize| self.at_before(at, end, ':') && self.at_before(at + 1, end, ':');
        match self.hex_sequence(at, end, &mut bytes)? {
            Some(stop) if stop > at => {
                at = stop;
                if double(at) {
                    compressed = true;
                    at = self.hex_post(at + 2, end, &mut bytes)?;
                } else if self.at_before(at, end, ':') {
                    at = self.take_ipv4(at + 1, end)?;
                    bytes += 4;
                }
            }
            _ => {
                if double(at) {
                    compressed = true;
                    at = self.hex_post(at + 2, end, &mut bytes)?;
                }
            }
        }
        let malformed =
            at < end || bytes > 16 || (!compressed && bytes < 16) || (compressed && bytes == 16);
        if malformed {
            return Err(JavaUriError::Syntax);
        }
        Ok(at)
    }

    /// `scanHexPost`.
    fn hex_post(&self, start: usize, end: usize, bytes: &mut usize) -> Parsed<usize> {
        if start == end {
            return Ok(start);
        }
        let mut at = start;
        match self.hex_sequence(at, end, bytes)? {
            Some(stop) if stop > at => {
                at = stop;
                if self.at_before(at, end, ':') {
                    at = self.take_ipv4(at + 1, end)?;
                    *bytes += 4;
                }
            }
            _ => {
                at = self.take_ipv4(at, end)?;
                *bytes += 4;
            }
        }
        Ok(at)
    }

    /// `scanHexSeq`: `Ok(None)` for -1.
    fn hex_sequence(&self, start: usize, end: usize, bytes: &mut usize) -> Parsed<Option<usize>> {
        let hex = |unit: char| unit.is_ascii_hexdigit();
        let stop = self.scan(start, end, hex, false)?;
        if stop <= start || self.at_before(stop, end, '.') {
            return Ok(None);
        }
        if stop > start + 4 {
            return Err(JavaUriError::Syntax);
        }
        *bytes += 2;
        let mut at = stop;
        while at < end {
            if !self.at_before(at, end, ':') || self.at_before(at + 1, end, ':') {
                break;
            }
            at += 1;
            let stop = self.scan(at, end, hex, false)?;
            if stop <= at {
                return Err(JavaUriError::Syntax);
            }
            if self.at_before(stop, end, '.') {
                at -= 1;
                break;
            }
            if stop > at + 4 {
                return Err(JavaUriError::Syntax);
            }
            *bytes += 2;
            at = stop;
        }
        Ok(Some(at))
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
