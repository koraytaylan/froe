//! Xerces' own `com.sun.org.apache.xerces.internal.util.URI`: the parse
//! of `new URI(spec, true)`, `new URI(spec)` and `new URI(base, spec)`,
//! `absolutize` and `toString`, with the messages of its
//! `MalformedURIException`. IP-address authorities are refused.

/// Why a spec does not parse.
#[derive(Debug)]
pub(super) enum UriError {
    /// `MalformedURIException` with this message.
    Malformed(String),
    /// What the port does not reproduce.
    Refused(String),
}

/// A parsed URI.
#[derive(Clone, Debug)]
pub(super) struct XercesUri {
    /// `m_scheme`, lower-cased.
    pub(super) scheme: Option<String>,
    /// `m_userinfo`.
    userinfo: Option<String>,
    /// `m_host`.
    host: Option<String>,
    /// `m_port`, -1 when absent.
    port: i64,
    /// `m_regAuthority`.
    registry: Option<String>,
    /// `m_path`.
    path: String,
    /// `m_queryString`.
    query: Option<String>,
    /// `m_fragment`.
    fragment: Option<String>,
}

/// `isAlpha`.
fn is_alpha(unit: char) -> bool {
    unit.is_ascii_alphabetic()
}

/// `isAlphanum`.
fn is_alphanumeric(unit: char) -> bool {
    unit.is_ascii_alphanumeric()
}

/// `isHex`.
fn is_hex(unit: char) -> bool {
    unit.is_ascii_hexdigit()
}

/// `isUnreservedCharacter`.
fn is_unreserved(unit: char) -> bool {
    is_alphanumeric(unit) || "-_.!~*'()".contains(unit)
}

/// `isURICharacter`.
fn is_uri_character(unit: char) -> bool {
    is_unreserved(unit) || ";/?:@&=+$,[]".contains(unit)
}

/// `isPathCharacter`.
fn is_path_character(unit: char) -> bool {
    is_unreserved(unit) || ";/:@&=+$,".contains(unit)
}

/// `isUserinfoCharacter`.
fn is_userinfo_character(unit: char) -> bool {
    is_unreserved(unit) || ";:&=+$,".contains(unit)
}

/// `isSchemeCharacter`.
fn is_scheme_character(unit: char) -> bool {
    is_alphanumeric(unit) || "+-.".contains(unit)
}

/// Whether `chars` from `at` hold an escape `%XX` that Xerces accepts:
/// it wants a character after the two digits' first (`index+2 >= end`).
fn valid_escape(chars: &[char], at: usize) -> bool {
    at + 2 < chars.len() && is_hex(chars[at + 1]) && is_hex(chars[at + 2])
}

/// Whether every character of `chars` passes `valid`, `%` escapes apart.
fn all_valid(chars: &[char], valid: fn(char) -> bool) -> bool {
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '%' {
            if !valid_escape(chars, index) {
                return false;
            }
            index += 2;
        } else if !valid(chars[index]) {
            return false;
        }
        index += 1;
    }
    true
}

/// `Integer.parseInt` as the port reads it: an optional sign and decimal
/// digits; anything else, or an overflow, is the `-2` Xerces stores.
fn parse_port(text: &str) -> i64 {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return -2;
    }
    match text.parse::<i32>() {
        Ok(port) if port != -1 => i64::from(port),
        _ => -2,
    }
}

/// `isWellFormedAddress` for a host name; an IP address is refused.
fn is_well_formed_host(address: &[char]) -> Result<bool, UriError> {
    let Some(&first) = address.first() else {
        return Ok(false);
    };
    if first == '[' {
        return Err(UriError::Refused("an IPv6 authority".to_owned()));
    }
    if first == '.' || first == '-' || address.last() == Some(&'-') {
        return Ok(false);
    }
    let mut last_dot = address.iter().rposition(|&unit| unit == '.');
    if address.last() == Some(&'.') {
        last_dot = last_dot.and_then(|at| address[..at].iter().rposition(|&unit| unit == '.'));
    }
    let after = last_dot.map_or(0, |at| at + 1);
    if address.get(after).is_some_and(char::is_ascii_digit) {
        return Err(UriError::Refused("an IPv4 authority".to_owned()));
    }
    if address.len() > 255 {
        return Ok(false);
    }
    let mut label = 0;
    for (index, &unit) in address.iter().enumerate() {
        if unit == '.' {
            let next_bad = address
                .get(index + 1)
                .is_some_and(|&next| !is_alphanumeric(next));
            if !is_alphanumeric(address[index - 1]) || next_bad {
                return Ok(false);
            }
            label = 0;
        } else if !is_alphanumeric(unit) && unit != '-' {
            return Ok(false);
        } else {
            label += 1;
            if label > 63 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

impl XercesUri {
    /// A URI with nothing set.
    fn empty() -> Self {
        Self {
            scheme: None,
            userinfo: None,
            host: None,
            port: -1,
            registry: None,
            path: String::new(),
            query: None,
            fragment: None,
        }
    }

    /// `initialize(base, spec, allowNonAbsoluteURI)` when `allow`, else
    /// `initialize(base, spec)`.
    pub(super) fn parse(base: Option<&Self>, spec: &str, allow: bool) -> Result<Self, UriError> {
        let chars: Vec<char> = spec.chars().collect();
        if chars.is_empty() {
            return match base {
                Some(base) => Ok(base.clone()),
                None if allow => Ok(Self::empty()),
                None => Err(UriError::Malformed(
                    "Cannot initialize URI with empty parameters.".to_owned(),
                )),
            };
        }
        let mut uri = Self::empty();
        let mut index = uri.scheme_part(&chars, base.is_some(), allow)?;
        if chars.get(index) == Some(&'/') && chars.get(index + 1) == Some(&'/') {
            index += 2;
            let start = index;
            while index < chars.len() && !matches!(chars[index], '/' | '?' | '#') {
                index += 1;
            }
            if index > start {
                if !uri.authority(&chars[start..index])? {
                    index = start - 2;
                }
            } else if allow || index < chars.len() {
                uri.host = Some(String::new());
            } else {
                return Err(UriError::Malformed("Expected authority.".to_owned()));
            }
        }
        uri.path_part(&chars, index)?;
        if let Some(base) = base {
            uri.absolutize(base);
        }
        Ok(uri)
    }

    /// The scheme, when a colon ends one; where the rest starts.
    fn scheme_part(
        &mut self,
        chars: &[char],
        has_base: bool,
        allow: bool,
    ) -> Result<usize, UriError> {
        let no_scheme = || UriError::Malformed("No scheme found in URI.".to_owned());
        let Some(colon) = chars.iter().position(|&unit| unit == ':') else {
            if !has_base && chars.first() != Some(&'#') && !allow {
                return Err(no_scheme());
            }
            return Ok(0);
        };
        let before = &chars[..colon];
        let fragment = before.iter().rposition(|&unit| unit == '#');
        if colon == 0 || before.iter().any(|&unit| matches!(unit, '/' | '?' | '#')) {
            if colon == 0 || (!has_base && fragment != Some(0) && !allow) {
                return Err(no_scheme());
            }
            return Ok(0);
        }
        let conformant = before.iter().any(|&unit| unit > ' ')
            && is_alpha(before[0])
            && before[1..].iter().all(|&unit| is_scheme_character(unit));
        if !conformant {
            return Err(UriError::Malformed(
                "The scheme is not conformant.".to_owned(),
            ));
        }
        self.scheme = Some(before.iter().collect::<String>().to_ascii_lowercase());
        if colon == chars.len() - 1 || chars[colon + 1] == '#' {
            return Err(UriError::Malformed(
                "Scheme specific part cannot be empty.".to_owned(),
            ));
        }
        Ok(colon + 1)
    }

    /// `initializeAuthority`: whether `text` is a server or registry
    /// authority.
    fn authority(&mut self, text: &[char]) -> Result<bool, UriError> {
        let end = text.len();
        let mut index = 0;
        let mut userinfo = None;
        if let Some(at) = text.iter().position(|&unit| unit == '@') {
            userinfo = Some(&text[..at]);
            index = at + 1;
        }
        let start = index;
        let mut has_port = false;
        if index < end {
            if text[start] == '[' {
                return Err(UriError::Refused("an IPv6 authority".to_owned()));
            }
            let colon = text.iter().rposition(|&unit| unit == ':');
            index = colon.filter(|&colon| colon > start).unwrap_or(end);
            has_port = index != end;
        }
        let host = &text[start..index];
        let mut port = -1;
        if !host.is_empty() && has_port {
            let digits: String = text[index + 1..].iter().collect();
            if !digits.is_empty() {
                port = parse_port(&digits);
            }
        }
        let userinfo_valid = userinfo.is_none_or(|info| all_valid(info, is_userinfo_character));
        if is_well_formed_host(host)? && (-1..=65535).contains(&port) && userinfo_valid {
            self.host = Some(host.iter().collect());
            self.port = port;
            self.userinfo = userinfo.map(|info| info.iter().collect());
            return Ok(true);
        }
        if all_valid(text, is_path_character) {
            self.registry = Some(text.iter().collect());
            return Ok(true);
        }
        Ok(false)
    }

    /// `initializePath`: the path, query and fragment from `start`.
    fn path_part(&mut self, chars: &[char], start: usize) -> Result<(), UriError> {
        let hierarchical = self.scheme.is_none() || chars.get(start) == Some(&'/');
        let (valid, what): (fn(char) -> bool, &str) = if hierarchical {
            (is_path_character, "Path")
        } else {
            (is_uri_character, "Opaque part")
        };
        let mut index = start;
        let mut last = '\0';
        while index < chars.len() {
            last = chars[index];
            if last == '?' || last == '#' {
                break;
            }
            if last == '%' {
                if !valid_escape(chars, index) {
                    return Err(UriError::Malformed(format!(
                        "{what} contains invalid escape sequence!"
                    )));
                }
                index += 2;
            } else if !valid(last) {
                return Err(UriError::Malformed(format!(
                    "{what} contains invalid character: {last}"
                )));
            }
            index += 1;
        }
        self.path = chars[start..index].iter().collect();
        if last == '?' {
            let (query, end, stop) = Self::component(chars, index + 1, true, "Query string")?;
            self.query = Some(query);
            index = end;
            last = stop;
        }
        if last == '#' {
            let (fragment, _, _) = Self::component(chars, index + 1, false, "Fragment")?;
            self.fragment = Some(fragment);
        }
        Ok(())
    }

    /// A query (ending at `#` when `query`) or a fragment from `start`:
    /// its text, its end and the last character looked at.
    fn component(
        chars: &[char],
        start: usize,
        query: bool,
        what: &str,
    ) -> Result<(String, usize, char), UriError> {
        let mut index = start;
        let mut last = chars[start - 1];
        while index < chars.len() {
            last = chars[index];
            if query && last == '#' {
                break;
            }
            if last == '%' {
                if !valid_escape(chars, index) {
                    return Err(UriError::Malformed(format!(
                        "{what} contains invalid escape sequence!"
                    )));
                }
                index += 2;
            } else if !is_uri_character(last) {
                return Err(UriError::Malformed(format!(
                    "{what} contains invalid character: {last}"
                )));
            }
            index += 1;
        }
        Ok((chars[start..index].iter().collect(), index, last))
    }

    /// `absolutize(base)`.
    pub(super) fn absolutize(&mut self, base: &Self) {
        if self.path.is_empty()
            && self.scheme.is_none()
            && self.host.is_none()
            && self.registry.is_none()
        {
            self.scheme.clone_from(&base.scheme);
            self.copy_authority(base);
            self.path.clone_from(&base.path);
            if self.query.is_none() {
                self.query.clone_from(&base.query);
                if self.fragment.is_none() {
                    self.fragment.clone_from(&base.fragment);
                }
            }
            return;
        }
        if self.scheme.is_some() {
            return;
        }
        self.scheme.clone_from(&base.scheme);
        if self.host.is_some() || self.registry.is_some() {
            return;
        }
        self.copy_authority(base);
        if self.path.starts_with('/') {
            return;
        }
        let mut path = match base.path.rfind('/') {
            Some(slash) => base.path[..=slash].to_owned(),
            None if base.path.is_empty() && !self.path.is_empty() => "/".to_owned(),
            None => String::new(),
        };
        path.push_str(&self.path);
        self.path = remove_dot_segments(path);
    }

    /// The base's authority, taken over.
    fn copy_authority(&mut self, base: &Self) {
        self.userinfo.clone_from(&base.userinfo);
        self.host.clone_from(&base.host);
        self.port = base.port;
        self.registry.clone_from(&base.registry);
    }

    /// `toString()`.
    pub(super) fn render(&self) -> String {
        let mut out = String::new();
        if let Some(scheme) = &self.scheme {
            out.push_str(scheme);
            out.push(':');
        }
        if let Some(host) = &self.host {
            out.push_str("//");
            if let Some(userinfo) = &self.userinfo {
                out.push_str(userinfo);
                out.push('@');
            }
            out.push_str(host);
            if self.port != -1 {
                out.push(':');
                out.push_str(&self.port.to_string());
            }
        } else if let Some(registry) = &self.registry {
            out.push_str("//");
            out.push_str(registry);
        }
        out.push_str(&self.path);
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = &self.fragment {
            out.push('#');
            out.push_str(fragment);
        }
        out
    }
}

/// The `/./`, `<segment>/../` and trailing `/.` and `<segment>/..`
/// removals of `absolutize`, as Xerces writes them.
fn remove_dot_segments(mut path: String) -> String {
    while let Some(index) = path.find("/./") {
        path.replace_range(index + 1..index + 3, "");
    }
    if path.ends_with("/.") {
        path.pop();
    }
    let mut index = 1;
    while let Some(found) = path
        .get(index..)
        .and_then(|rest| rest.find("/../"))
        .map(|found| found + index)
        .filter(|&found| found > 0)
    {
        let first = path.find("/../").unwrap_or(found);
        match path[..first].rfind('/') {
            Some(segment) if &path[segment..first] != ".." => {
                path.replace_range(segment + 1..found + 4, "");
                index = segment;
            }
            _ => index = found + 4,
        }
    }
    if let Some(segment) = path
        .strip_suffix("/..")
        .and_then(|stripped| stripped.rfind('/'))
    {
        path.truncate(segment + 1);
    }
    path
}
