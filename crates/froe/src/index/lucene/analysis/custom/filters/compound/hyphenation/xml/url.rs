//! `new URL(expanded).openConnection()` as JDK 21 runs it for the
//! protocols it builds in, up to where the opening leaves what the grammar
//! decides: the spec's parse (`java.net.URL`, `URLStreamHandler.parseURL`
//! and the `jar`, `mailto` handlers), the exceptions it throws, and what a
//! connection does before it reads.
//!
//! What follows a parse is decided by the protocol:
//! * `file:` without a host opens a `java.io.File` path (its `%` escapes
//!   decoded by `ParseUtil.decode`), which the caller reads from the image;
//! * `mailto:` has no input (`UnknownServiceException`), `jmod:` never
//!   connects;
//! * `file:` with a host (an FTP connection), `http:`, `https:` and `ftp:`
//!   reach the network: decided;
//! * any other protocol is served, in Sling, by Felix's `URLHandlers` from
//!   the `URLStreamHandlerService`s the running framework's bundles
//!   register: decided (the deployment's classes);
//! * `jrt:` reads the image JDK's module image (`super::jrt`);
//! * `jar:` opens its jar file as `super::jar` says: a local file on the
//!   image's file system, then the archive's entry, which the image data
//!   does not carry.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::jdk_character;
use super::jrt::{self, Resource};
use super::{Unsupported, XmlError};

/// Where a URL leads.
#[derive(Debug)]
pub(super) enum Target {
    /// A `file:` URL's `java.io.File` path (decoded, not yet normalized).
    File(String),
    /// The module image resource a `jrt:` URL found.
    Jrt(&'static Resource),
}

/// A `java.net.URL` as far as opening it needs.
#[derive(Debug, Default)]
pub(super) struct Url {
    protocol: String,
    authority: Option<Vec<u16>>,
    host: Option<Vec<u16>>,
    path: Vec<u16>,
    query: Option<Vec<u16>>,
    reference: Option<Vec<u16>>,
    /// A relative `jar:` spec holding only a reference: its file is the
    /// missing context's, `null`.
    null_file: bool,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn find(haystack: &[u16], needle: u16, from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .iter()
        .position(|&unit| unit == needle)
        .map(|at| at + from)
}

/// An exception `new URL` throws: `MalformedURLException`, wrapping the
/// handler's own when it threw another (`initCause`).
fn malformed(message: String, cause: Option<&str>) -> XmlError {
    let mut exception = JavaException::new("java.net.MalformedURLException", message.clone());
    if let Some(class) = cause {
        exception = exception.caused_by(JavaException::new(class, message));
    }
    XmlError::Handler(exception)
}

fn exception(class: &str, message: impl Into<String>) -> XmlError {
    XmlError::Handler(JavaException::new(class, message))
}

/// A decided refusal: what follows depends on the deployment.
fn decided(location: &str, why: &str) -> XmlError {
    XmlError::Unsupported(Unsupported(format!("the external URL {location}: {why}")))
}

/// `Character.digit(c, radix)` for radix 10 and 16.
fn java_digit(unit: u16, radix: u32) -> Option<u32> {
    let point = u32::from(unit);
    let value = match point {
        0x41..=0x5A => point - 0x41 + 10,
        0x61..=0x7A => point - 0x61 + 10,
        0xFF21..=0xFF3A => point - 0xFF21 + 10,
        0xFF41..=0xFF5A => point - 0xFF41 + 10,
        _ => u32::from(jdk_character::decimal_digit_value(point)?),
    };
    (value < radix).then_some(value)
}

/// `Integer.parseInt(s, begin, end, radix)` over a non-empty range: the
/// value, or `NumberFormatException.forCharSequence`'s message.
pub(super) fn parse_int(units: &[u16], radix: u32) -> Result<i32, String> {
    let error = |at: usize| format!("Error at index {at} in: \"{}\"", text(units));
    let mut negative = false;
    let mut limit = -i64::from(i32::MAX);
    let mut at = 0;
    if units[0] < u16::from(b'0') {
        if units[0] == u16::from(b'-') {
            negative = true;
            limit = i64::from(i32::MIN);
        } else if units[0] != u16::from(b'+') {
            return Err(error(0));
        }
        at = 1;
        if at == units.len() {
            return Err(error(at));
        }
    }
    let radix = i64::from(radix);
    let multiplier_minimum = limit / radix;
    let mut result: i64 = 0;
    while at < units.len() {
        let Some(digit) = java_digit(units[at], u32::try_from(radix).unwrap_or(10)) else {
            return Err(error(at));
        };
        let digit = i64::from(digit);
        if result < multiplier_minimum {
            return Err(error(at));
        }
        result *= radix;
        if result < limit + digit {
            return Err(error(at));
        }
        result -= digit;
        at += 1;
    }
    let value = if negative { result } else { -result };
    i32::try_from(value).map_err(|_| error(at))
}

/// `IPAddressUtil.textToNumericFormatV4` (ASCII digits, as
/// `jdk.net.allowAmbiguousIPAddressLiterals` leaves them by default).
fn is_ipv4(source: &[u16]) -> bool {
    if source.is_empty() || source.len() > 15 {
        return false;
    }
    let (mut value, mut byte, mut fresh) = (0_i64, 0, true);
    for &unit in source {
        if unit == u16::from(b'.') {
            if fresh || !(0..=0xff).contains(&value) || byte == 3 {
                return false;
            }
            byte += 1;
            value = 0;
            fresh = true;
        } else {
            let Some(digit) = ascii_digit(unit, 10) else {
                return false;
            };
            value = value * 10 + i64::from(digit);
            fresh = false;
        }
    }
    !fresh && value < (1_i64 << ((4 - byte) * 8))
}

fn ascii_digit(unit: u16, radix: u32) -> Option<u32> {
    char::from_u32(u32::from(unit))
        .filter(char::is_ascii)
        .and_then(|unit| unit.to_digit(radix))
}

/// `IPAddressUtil.isIPv6LiteralAddress` (`textToNumericFormatV6`).
fn is_ipv6(source: &[u16]) -> bool {
    const SIZE: usize = 16;
    if source.len() < 2 {
        return false;
    }
    let percent = find(source, u16::from(b'%'), 0);
    if percent == Some(source.len() - 1) {
        return false;
    }
    let length = percent.unwrap_or(source.len());
    let colon = u16::from(b':');
    let (mut i, mut j) = (0, 0);
    let mut gap: Option<usize> = None;
    if source[0] == colon {
        i += 1;
        if source[i] != colon {
            return false;
        }
    }
    let mut token = i;
    let mut saw_digit = false;
    let mut value: u32 = 0;
    while i < length {
        let unit = source[i];
        i += 1;
        if let Some(digit) = ascii_digit(unit, 16) {
            value = (value << 4) | digit;
            if value > 0xffff {
                return false;
            }
            saw_digit = true;
            continue;
        }
        if unit == colon {
            token = i;
            if !saw_digit {
                if gap.is_some() {
                    return false;
                }
                gap = Some(j);
                continue;
            } else if i == length {
                return false;
            }
            if j + 2 > SIZE {
                return false;
            }
            j += 2;
            saw_digit = false;
            value = 0;
            continue;
        }
        if unit == u16::from(b'.') && j + 4 <= SIZE {
            let v4 = &source[token..length];
            if v4.iter().filter(|&&unit| unit == u16::from(b'.')).count() != 3 || !is_ipv4(v4) {
                return false;
            }
            j += 4;
            saw_digit = false;
            break;
        }
        return false;
    }
    if saw_digit {
        if j + 2 > SIZE {
            return false;
        }
        j += 2;
    }
    if gap.is_some() {
        if j == SIZE {
            return false;
        }
        j = SIZE;
    }
    j == SIZE
}

/// `URLStreamHandler.parseURL(u, spec, start, limit)` for a URL without
/// context; its `IllegalArgumentException`s and `NumberFormatException`s
/// as `new URL` wraps them.
fn parse_hierarchical(
    url: &mut Url,
    spec: &[u16],
    start: usize,
    limit: usize,
) -> Result<(), XmlError> {
    let (mut start, mut limit) = (start, limit);
    let mut spec = spec.to_vec();
    if start < limit
        && let Some(query) = find(&spec, u16::from(b'?'), 0)
        && query < limit
    {
        url.query = Some(spec[query + 1..limit].to_vec());
        limit = query;
        spec.truncate(query);
    }
    let slash = u16::from(b'/');
    let unc = start + 4 <= limit && spec[start..start + 4].iter().all(|&unit| unit == slash);
    let mut path: Option<Vec<u16>> = None;
    if !unc && start + 2 <= limit && spec[start] == slash && spec[start + 1] == slash {
        start += 2;
        let mut end = find(&spec, slash, start).filter(|&at| at <= limit);
        if end.is_none() {
            end = find(&spec, u16::from(b'?'), start).filter(|&at| at <= limit);
        }
        let end = end.unwrap_or(limit);
        let authority = spec[start..end].to_vec();
        let at_signs: Vec<usize> = authority
            .iter()
            .enumerate()
            .filter(|(_, unit)| **unit == u16::from(b'@'))
            .map(|(at, _)| at)
            .collect();
        let mut host = match at_signs.as_slice() {
            [] => Some(authority.clone()),
            [one] => Some(authority[one + 1..].to_vec()),
            _ => None,
        };
        if let Some(name) = host.as_mut() {
            let invalid = || {
                malformed(
                    format!("Invalid authority field: {}", text(&authority)),
                    Some("java.lang.IllegalArgumentException"),
                )
            };
            let mut port: i32 = -1;
            if name.first() == Some(&u16::from(b'[')) {
                let Some(close) = find(name, u16::from(b']'), 0).filter(|&at| at > 2) else {
                    return Err(invalid());
                };
                let whole = name.clone();
                *name = whole[..=close].to_vec();
                if !is_ipv6(&whole[1..close]) {
                    return Err(malformed(
                        format!("Invalid host: {}", text(name)),
                        Some("java.lang.IllegalArgumentException"),
                    ));
                }
                if whole.len() > close + 1 {
                    if whole[close + 1] != u16::from(b':') {
                        return Err(invalid());
                    }
                    if whole.len() > close + 2 {
                        port = parse_int(&whole[close + 2..], 10).map_err(|message| {
                            malformed(message, Some("java.lang.NumberFormatException"))
                        })?;
                    }
                }
            } else if let Some(colon) = find(name, u16::from(b':'), 0) {
                if name.len() > colon + 1 {
                    port = parse_int(&name[colon + 1..], 10).map_err(|message| {
                        malformed(message, Some("java.lang.NumberFormatException"))
                    })?;
                }
                name.truncate(colon);
            }
            if port < -1 {
                return Err(malformed(
                    format!("Invalid port number :{port}"),
                    Some("java.lang.IllegalArgumentException"),
                ));
            }
        }
        url.host = Some(host.unwrap_or_default());
        start = end;
        if !authority.is_empty() {
            path = Some(Vec::new());
        }
        url.authority = Some(authority);
    }
    if start < limit {
        let rest = spec[start..limit].to_vec();
        path = Some(if spec[start] == slash {
            rest
        } else if url.authority.is_some() {
            let mut rooted = vec![slash];
            rooted.extend(rest);
            rooted
        } else {
            rest
        });
    }
    url.path = path.unwrap_or_default();
    Ok(())
}

/// `ParseUtil.decode`: `%` escapes as UTF-8, the escape's two characters
/// read by `Integer.parseInt(s, i + 1, i + 3, 16)` (a sign included).
pub(super) fn decode(source: &[u16]) -> Result<Vec<u16>, XmlError> {
    let malformed_pair = || {
        exception(
            "java.lang.IllegalArgumentException",
            format!("Malformed escape pair: {}", text(source)),
        )
    };
    if !source.contains(&u16::from(b'%')) {
        return Ok(source.to_vec());
    }
    let mut out = Vec::with_capacity(source.len());
    let mut at = 0;
    while at < source.len() {
        if source[at] != u16::from(b'%') {
            out.push(source[at]);
            at += 1;
            continue;
        }
        let mut bytes = Vec::new();
        while at < source.len() && source[at] == u16::from(b'%') {
            let pair = source.get(at + 1..at + 3).ok_or_else(malformed_pair)?;
            let value = parse_int(pair, 16).map_err(|_| malformed_pair())?;
            bytes.push(value.to_le_bytes()[0]);
            at += 3;
        }
        let Ok(decoded) = std::str::from_utf8(&bytes) else {
            return Err(exception(
                "java.lang.IllegalArgumentException",
                "Error decoding percent encoded characters",
            ));
        };
        out.extend(decoded.encode_utf16());
    }
    Ok(out)
}

/// `URL.toExternalForm()`.
fn external_form(url: &Url) -> String {
    let mut out = format!("{}:", url.protocol);
    if let Some(authority) = url
        .authority
        .as_ref()
        .filter(|authority| !authority.is_empty())
    {
        out.push_str("//");
        out.push_str(&text(authority));
    }
    out.push_str(&text(&url.path));
    if let Some(query) = &url.query {
        out.push('?');
        out.push_str(&text(query));
    }
    if let Some(reference) = &url.reference {
        out.push('#');
        out.push_str(&text(reference));
    }
    out
}

/// The built-in protocols of the image's JDK.
const BUILT_IN: [&str; 8] = [
    "file", "ftp", "http", "https", "jar", "jmod", "jrt", "mailto",
];

/// `new URL(spec)`.
pub(super) fn parse(spec: &[u16], original: &str) -> Result<Url, XmlError> {
    let space = |unit: &u16| *unit <= 0x20;
    let mut limit = spec.len();
    while limit > 0 && space(&spec[limit - 1]) {
        limit -= 1;
    }
    let mut start = 0;
    while start < limit && space(&spec[start]) {
        start += 1;
    }
    if spec.len() >= start + 4 && text(&spec[start..start + 4]).eq_ignore_ascii_case("url:") {
        start += 4;
    }
    let reference_only = spec.get(start) == Some(&u16::from(b'#'));
    let mut protocol = None;
    if !reference_only {
        let mut at = start;
        while at < limit && spec[at] != u16::from(b'/') {
            if spec[at] == u16::from(b':') {
                let name = text(&spec[start..at]).to_lowercase();
                let mut points = name.chars().map(u32::from);
                let valid = points.next().is_some_and(jdk_character::is_letter)
                    && points.all(|point| {
                        jdk_character::is_letter_or_digit(point)
                            || matches!(point, 0x2B | 0x2D | 0x2E)
                    });
                if valid {
                    protocol = Some(name);
                    start = at + 1;
                }
                break;
            }
            at += 1;
        }
    }
    let Some(protocol) = protocol else {
        return Err(exception(
            "java.net.MalformedURLException",
            format!("no protocol: {original}"),
        ));
    };
    if !BUILT_IN.contains(&protocol.as_str()) {
        return Err(decided(
            original,
            &format!(
                "the protocol {protocol}, which Felix's URLHandlers serve in Sling from the URL handler services the running framework's bundles register"
            ),
        ));
    }
    let mut url = Url {
        protocol: protocol.clone(),
        ..Url::default()
    };
    if let Some(hash) = find(spec, u16::from(b'#'), start) {
        url.reference = Some(spec[hash + 1..limit.max(hash + 1)].to_vec());
        limit = hash;
    }
    match protocol.as_str() {
        "mailto" => {
            let file = spec.get(start..limit).unwrap_or_default();
            let blank = char::decode_utf16(file.iter().copied()).all(|point| {
                point.is_ok_and(|point| jdk_character::is_whitespace(u32::from(point)))
            });
            if blank {
                return Err(malformed(
                    "No email address".to_owned(),
                    Some("java.lang.RuntimeException"),
                ));
            }
            url.path = file.to_vec();
        }
        "jar" => parse_jar(&mut url, spec, start, limit)?,
        _ => parse_hierarchical(&mut url, spec, start, limit)?,
    }
    Ok(url)
}

/// The index of the `/` of the last `!/`.
fn bang_slash(spec: &[u16]) -> Option<usize> {
    (1..spec.len())
        .rev()
        .find(|&at| spec[at] == u16::from(b'/') && spec[at - 1] == u16::from(b'!'))
}

/// `sun.net.www.protocol.jar.Handler.parseURL` without context: an
/// absolute spec must hold a `!/` and an inner URL `new URL` takes; a
/// relative one (`url:jar:…`) meets the missing context's `null` file.
fn parse_jar(url: &mut Url, spec: &[u16], start: usize, limit: usize) -> Result<(), XmlError> {
    let absolute = spec.len() >= 4 && text(&spec[..4]).eq_ignore_ascii_case("jar:");
    let file = &spec[start..limit.max(start)];
    let null_pointer = |message: String| malformed(message, Some("java.lang.NullPointerException"));
    if file.len() >= 4 && text(&file[..4]).eq_ignore_ascii_case("jar:") {
        return Err(null_pointer("Nested JAR URLs are not supported".to_owned()));
    }
    if !absolute {
        // `parseContextSpec` against `new URL`'s own, still empty, URL: its
        // file is `null`. A spec of only a reference keeps that file.
        if url.reference.is_some() && limit == start {
            url.null_file = true;
            return Ok(());
        }
        let message = if file.first() == Some(&u16::from(b'/')) {
            "Cannot invoke \"String.length()\" because \"spec\" is null"
        } else {
            "Cannot invoke \"String.lastIndexOf(int)\" because \"ctxFile\" is null"
        };
        return Err(null_pointer(message.to_owned()));
    }
    let Some(slash) = bang_slash(file) else {
        return Err(null_pointer("no !/ in spec".to_owned()));
    };
    let inner = &file[..slash - 1];
    match parse(inner, &text(inner)) {
        Ok(_) => {}
        Err(XmlError::Handler(error)) if error.class_name == "java.net.MalformedURLException" => {
            return Err(null_pointer(format!(
                "invalid url: {} ({}: {})",
                text(file),
                error.class_name,
                error.message.clone().unwrap_or_default()
            )));
        }
        Err(other) => return Err(other),
    }
    url.path = file.to_vec();
    Ok(())
}

/// `new URL(location).openConnection()` and what connecting does before
/// the first read: the `java.io.File` path a local `file:` URL opens, or
/// the exception or decided refusal.
pub(super) fn open(location: &str) -> Result<Target, XmlError> {
    let spec = units(location);
    let url = parse(&spec, location)?;
    match url.protocol.as_str() {
        "mailto" => Err(exception(
            "java.net.UnknownServiceException",
            "protocol doesn't support input",
        )),
        "jmod" => {
            let form = external_form(&url);
            if form.contains("!/") {
                Err(exception(
                    "java.io.IOException",
                    "Can't connect to jmod URL",
                ))
            } else {
                Err(exception(
                    "java.net.MalformedURLException",
                    format!("no !/ found in url spec:{form}"),
                ))
            }
        }
        "file" => {
            if local_file(&url).is_none() {
                return Err(decided(
                    location,
                    "a file URL with a host, which opens an FTP connection",
                ));
            }
            Ok(Target::File(text(&decode(&url.path)?)))
        }
        "jrt" => open_jrt(&url),
        "jar" if url.null_file => Err(exception(
            "java.lang.NullPointerException",
            "Cannot invoke \"String.indexOf(String)\" because \"spec\" is null",
        )),
        "jar" => super::jar::open(location, &url.path),
        _ => Err(decided(location, "a connection over the network")),
    }
}

/// `URLJarFile.isFileURL`: for a `file:` URL without a host (or `~`,
/// `localhost`), its `getFile()`, the path and `?` query.
pub(super) fn local_file(url: &Url) -> Option<Vec<u16>> {
    let host = url.host.clone().unwrap_or_default();
    let local = url.protocol == "file"
        && (host.is_empty() || host == units("~") || text(&host).eq_ignore_ascii_case("localhost"));
    local.then(|| {
        let mut file = url.path.clone();
        if let Some(query) = &url.query {
            file.push(u16::from(b'?'));
            file.extend(query);
        }
        file
    })
}

/// `JavaRuntimeURLConnection`: its constructor's split of the path into
/// the module and the `ParseUtil.decode`d name, then `connect`'s lookup in
/// the image JDK's module image.
fn open_jrt(url: &Url) -> Result<Target, XmlError> {
    let path = &url.path;
    if path.first() != Some(&u16::from(b'/')) {
        return Err(exception(
            "java.net.MalformedURLException",
            format!("{} missing path or /", external_form(url)),
        ));
    }
    let (module, name) = match find(path, u16::from(b'/'), 1) {
        _ if path.len() == 1 => (String::new(), None),
        None => (text(&path[1..]), None),
        Some(slash) => (
            text(&path[1..slash]),
            Some(text(&decode(&path[slash + 1..])?)),
        ),
    };
    let Some(name) = name else {
        return Err(exception(
            "java.io.IOException",
            format!("cannot connect to jrt:/{module}"),
        ));
    };
    jrt::find(&module, &name)
        .map(Target::Jrt)
        .ok_or_else(|| exception("java.io.IOException", format!("{module}/{name} not found")))
}

#[cfg(test)]
mod tests {
    use super::super::system_id::expand_system_id;
    use super::{Target, XmlError, open};

    /// What opening a DOCTYPE's system identifier gives: expanded against
    /// the grammar's, then opened.
    fn outcome(location: &str) -> String {
        let units: Vec<u16> = location.encode_utf16().collect();
        let expanded = match expand_system_id(&units, "file:///opt/sling/hyph.xml") {
            Ok(expanded) => expanded,
            Err(error) => return format!("expansion failed: {error:?}"),
        };
        match open(&expanded) {
            Ok(Target::File(path)) => format!("file {path}"),
            Ok(Target::Jrt(resource)) => format!("jrt {}", resource.size),
            Err(XmlError::Handler(exception)) => exception.to_string(),
            Err(XmlError::Unsupported(_)) => "unsupported".to_owned(),
            Err(XmlError::Fatal(fatal)) => fatal.message,
            Err(XmlError::Rerun) => "rerun".to_owned(),
        }
    }

    /// Each answer is what the image's JDK gave (`Probe.java`): the
    /// exception escaping `HyphenationTree.loadPatterns`, or, for an opened
    /// file, its path.
    const IMAGE_CASES: &[(&str, &str)] = &[
        (
            "mailto:a@b",
            "java.net.UnknownServiceException: protocol doesn't support input",
        ),
        (
            "mailto: ",
            "java.net.UnknownServiceException: protocol doesn't support input",
        ),
        (
            "mailto:a#",
            "java.net.UnknownServiceException: protocol doesn't support input",
        ),
        (
            "mailto:",
            "java.net.MalformedURLException: No email address | java.lang.RuntimeException: No email address",
        ),
        (
            "mailto:#x",
            "java.net.MalformedURLException: No email address | java.lang.RuntimeException: No email address",
        ),
        (
            "jmod:/x!/y",
            "java.io.IOException: Can't connect to jmod URL",
        ),
        (
            "jmod:x",
            "java.net.MalformedURLException: no !/ found in url spec:jmod:x",
        ),
        (
            "jmod://h:5/p?q#r",
            "java.net.MalformedURLException: no !/ found in url spec:jmod://h:5/p?q#r",
        ),
        (
            "jar:x",
            "java.net.MalformedURLException: no !/ in spec | java.lang.NullPointerException: no !/ in spec",
        ),
        (
            "jar:jar:file:/x!/y",
            "java.net.MalformedURLException: Nested JAR URLs are not supported | java.lang.NullPointerException: Nested JAR URLs are not supported",
        ),
        (
            "jar:!/x",
            "java.net.MalformedURLException: invalid url: !/x (java.net.MalformedURLException: no protocol: ) | java.lang.NullPointerException: invalid url: !/x (java.net.MalformedURLException: no protocol: )",
        ),
        (
            "file://a:b/x",
            "java.net.MalformedURLException: Error at index 0 in: \"b\" | java.lang.NumberFormatException: Error at index 0 in: \"b\"",
        ),
        (
            "http://a:x/",
            "java.net.MalformedURLException: Error at index 0 in: \"x\" | java.lang.NumberFormatException: Error at index 0 in: \"x\"",
        ),
        (
            "file:///opt/java/openjdk/%zz",
            "java.lang.IllegalArgumentException: Malformed escape pair: /opt/java/openjdk/%zz",
        ),
        (
            "file:///opt/java/openjdk/%C3",
            "java.lang.IllegalArgumentException: Error decoding percent encoded characters",
        ),
        (
            "file:///opt/java/openjdk/%-1",
            "java.lang.IllegalArgumentException: Error decoding percent encoded characters",
        ),
        (
            "file:///opt/java/openjdk/%+41",
            "file /opt/java/openjdk/\u{4}1",
        ),
        (
            "file:///opt/java/openjdk/rel%65ase",
            "file /opt/java/openjdk/release",
        ),
        (
            "file:/opt/java/openjdk/release?x/y",
            "file /opt/java/openjdk/release",
        ),
        (
            "file:/opt/java/openjdk/rel?ease",
            "file /opt/java/openjdk/rel",
        ),
        (
            "file://u@h@k/opt/java/openjdk/release",
            "file /opt/java/openjdk/release",
        ),
        (
            "file://u@/opt/java/openjdk/release",
            "file /opt/java/openjdk/release",
        ),
        (
            "file://LOCALHOST/opt/java/openjdk/release",
            "file /opt/java/openjdk/release",
        ),
        (
            "file://~/opt/java/openjdk/release",
            "file /opt/java/openjdk/release",
        ),
        (
            "file:////opt/java/openjdk/release",
            "file ////opt/java/openjdk/release",
        ),
        (
            "file://:5/opt/java/openjdk/release",
            "file /opt/java/openjdk/release",
        ),
        ("foo:bar", "unsupported"),
        ("http://localhost/x", "unsupported"),
        ("file://host/x", "unsupported"),
        (
            "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/META-INF/MANIFEST.MF",
            "unsupported",
        ),
        ("jrt:/java.base/java/lang/Object.class", "jrt 2487"),
    ];

    #[test]
    fn urls_parse_and_open_as_in_the_image() {
        for (location, expected) in IMAGE_CASES {
            assert_eq!(outcome(location), *expected, "{location}");
        }
    }

    /// Bracketed authorities, opened as the image's `new URL` read them
    /// (their expansion is refused before: `super::super::xerces_uri`).
    #[test]
    fn bracketed_authorities_fail_as_in_the_image() {
        let cases = [
            (
                "file://[x]/x",
                "java.net.MalformedURLException: Invalid authority field: [x] | java.lang.IllegalArgumentException: Invalid authority field: [x]",
            ),
            (
                "file://[::1]x/x",
                "java.net.MalformedURLException: Invalid authority field: [::1]x | java.lang.IllegalArgumentException: Invalid authority field: [::1]x",
            ),
            (
                "http://[::1",
                "java.net.MalformedURLException: Invalid authority field: [::1 | java.lang.IllegalArgumentException: Invalid authority field: [::1",
            ),
            (
                "http://[x/",
                "java.net.MalformedURLException: Invalid authority field: [x | java.lang.IllegalArgumentException: Invalid authority field: [x",
            ),
            ("file://[::1]/x", "unsupported"),
        ];
        for (location, expected) in cases {
            let answer = match open(location) {
                Ok(Target::File(path)) => format!("file {path}"),
                Ok(Target::Jrt(resource)) => format!("jrt {}", resource.size),
                Err(XmlError::Handler(exception)) => exception.to_string(),
                Err(_) => "unsupported".to_owned(),
            };
            assert_eq!(answer, expected, "{location}");
        }
    }
}
