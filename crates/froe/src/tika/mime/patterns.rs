//! Name detection: `Patterns` (tika-core 1.28.5), and the name
//! `MimeTypes.detect` takes from `resourceName` — the last segment of
//! `new URI(resourceName).getPath()` (JDK 21's RFC 2396 parser), or the
//! whole name where the URI is malformed.

use std::collections::HashMap;

use crate::regex::{Pattern, RegexError};

/// `Patterns`: what the `glob` elements register, by type index.
pub(super) struct Patterns {
    /// Whole names.
    names: HashMap<String, usize>,
    /// `*.ext` globs, by extension.
    extensions: HashMap<String, usize>,
    /// `minExtensionLength`, in UTF-16 units.
    min_extension: usize,
    /// `maxExtensionLength`, in UTF-16 units.
    max_extension: usize,
    /// Every other glob as a regex, longest first, then by text.
    globs: Vec<(String, Pattern, usize)>,
}

/// A conflicting pattern: `MimeTypeException` (the registry has none).
pub(super) struct Conflict;

impl Patterns {
    /// No patterns: `minExtensionLength` starts at `Integer.MAX_VALUE`.
    pub(super) fn new() -> Self {
        Self {
            names: HashMap::new(),
            extensions: HashMap::new(),
            min_extension: usize::MAX,
            max_extension: 0,
            globs: Vec::new(),
        }
    }

    /// `Patterns.add(pattern, isJavaRegex, type)`. `specializes(a, b)` is
    /// the registry's `isSpecializationOf` as it stands while reading.
    pub(super) fn add(
        &mut self,
        pattern: &str,
        is_regex: bool,
        kind: usize,
        specializes: &dyn Fn(usize, usize) -> bool,
    ) -> Result<Option<String>, Conflict> {
        let wild = |c| pattern.contains(c);
        if is_regex {
            self.add_glob(pattern.to_owned(), kind, specializes)?;
        } else if !wild('*') && !wild('?') && !wild('[') {
            add_to(&mut self.names, pattern, kind, specializes)?;
        } else if pattern.starts_with('*')
            && !pattern[1..].contains('*')
            && !wild('?')
            && !wild('[')
        {
            let extension = &pattern[1..];
            if add_to(&mut self.extensions, extension, kind, specializes)? {
                let length = extension.encode_utf16().count();
                self.min_extension = self.min_extension.min(length);
                self.max_extension = self.max_extension.max(length);
            }
            return Ok(Some(extension.to_owned()));
        } else {
            self.add_glob(compile(pattern), kind, specializes)?;
        }
        Ok(None)
    }

    fn add_glob(
        &mut self,
        glob: String,
        kind: usize,
        specializes: &dyn Fn(usize, usize) -> bool,
    ) -> Result<(), Conflict> {
        // `LengthComparator`: longer first, then `String.compareTo`.
        let key = |text: &str| {
            (
                std::cmp::Reverse(text.encode_utf16().count()),
                text.encode_utf16().collect::<Vec<_>>(),
            )
        };
        let position = self
            .globs
            .binary_search_by(|(existing, _, _)| key(existing).cmp(&key(&glob)));
        match position {
            Ok(index) => {
                let previous = self.globs[index].2;
                if specializes(previous, kind) {
                    self.globs[index].2 = kind;
                } else if previous != kind && !specializes(kind, previous) {
                    return Err(Conflict);
                }
            }
            Err(index) => {
                let regex = Pattern::compile(&glob).map_err(|_| Conflict)?;
                self.globs.insert(index, (glob, regex, kind));
            }
        }
        Ok(())
    }

    /// `Patterns.matches(name)`.
    pub(super) fn matches(&self, name: &str) -> Result<Option<usize>, String> {
        if let Some(&kind) = self.names.get(name) {
            return Ok(Some(kind));
        }
        let units: Vec<u16> = name.encode_utf16().collect();
        let longest = self.max_extension.min(units.len());
        if self.min_extension <= longest {
            for n in (self.min_extension..=longest).rev() {
                // A suffix that splits a surrogate pair matches no extension.
                if let Ok(extension) = String::from_utf16(&units[units.len() - n..])
                    && let Some(&kind) = self.extensions.get(&extension)
                {
                    return Ok(Some(kind));
                }
            }
        }
        for (_, regex, kind) in &self.globs {
            match regex.matches(name) {
                Ok(true) => return Ok(Some(*kind)),
                Ok(false) => {}
                Err(RegexError::TooComplex(_)) => {
                    return Err("a name glob whose outcome froe's engine does not decide".into());
                }
                Err(error) => return Err(format!("a name glob froe cannot run: {error:?}")),
            }
        }
        Ok(None)
    }
}

/// `addName` / `addExtension`: whether the map changed.
fn add_to(
    map: &mut HashMap<String, usize>,
    key: &str,
    kind: usize,
    specializes: &dyn Fn(usize, usize) -> bool,
) -> Result<bool, Conflict> {
    match map.get(key).copied() {
        None => {
            map.insert(key.to_owned(), kind);
            Ok(true)
        }
        Some(previous) if specializes(previous, kind) => {
            map.insert(key.to_owned(), kind);
            Ok(true)
        }
        Some(previous) if previous == kind || specializes(kind, previous) => Ok(false),
        Some(_) => Err(Conflict),
    }
}

/// `Patterns.compile(glob)`: `\A…\z`, `?` as `.`, `*` as `.*`, the
/// regex specials escaped.
fn compile(glob: &str) -> String {
    let mut pattern = String::from("\\A");
    for c in glob.chars() {
        match c {
            '?' => pattern.push('.'),
            '*' => pattern.push_str(".*"),
            '\\' | '[' | ']' | '^' | '.' | '-' | '$' | '+' | '(' | ')' | '{' | '}' | '|' => {
                pattern.push('\\');
                pattern.push(c);
            }
            _ => pattern.push(c),
        }
    }
    pattern.push_str("\\z");
    pattern
}

/// What `MimeTypes.detect` makes of `resourceName`: the name it matches
/// (if any) and whether the URI's scheme starts with `http`.
pub(super) fn resource_file_name(resource: &str) -> Result<(Option<String>, bool), String> {
    let Ok(uri) = parse_uri(resource)? else {
        // `URISyntaxException`: the whole resource name.
        return Ok((Some(resource.to_owned()), false));
    };
    let is_http = uri.scheme.is_some_and(|scheme| scheme.starts_with("http"));
    let name = uri.path.and_then(|path| {
        let path = decode(path)?;
        let start = path.rfind('/').map_or(0, |slash| slash + 1);
        Some((start < path.len()).then(|| path[start..].to_owned()))
    });
    match name {
        Some(name) => Ok((name, is_http)),
        None if uri.path.is_none() => Ok((None, is_http)),
        None => Err("a resource name whose escapes do not decode as UTF-8".into()),
    }
}

/// The parts of a parsed URI `detect` reads.
struct Uri<'a> {
    scheme: Option<&'a str>,
    path: Option<&'a str>,
}

/// `new URI(s)`: `Ok(Err(()))` for a `URISyntaxException`; froe refuses
/// an authority (`//…`), which no entry name it meets carries.
fn parse_uri(input: &str) -> Result<Result<Uri<'_>, ()>, String> {
    let units: Vec<char> = input.chars().collect();
    let n = units.len();
    // `scan(0, n, "/?#", ":")`.
    let colon = units
        .iter()
        .position(|&c| matches!(c, '/' | '?' | '#' | ':'));
    let mut scheme = None;
    let path;
    let mut p;
    let byte_at = |index: usize| {
        input
            .char_indices()
            .nth(index)
            .map_or(input.len(), |(at, _)| at)
    };
    if let Some(at) = colon.filter(|&at| units[at] == ':') {
        if at == 0
            || !units[0].is_ascii_alphabetic()
            || scan(&units[1..at], SCHEME).is_none_or(|q| q != at - 1)
        {
            return Ok(Err(()));
        }
        scheme = Some(&input[..byte_at(at)]);
        p = at + 1;
        if units.get(p) == Some(&'/') {
            let Some(end) = hierarchical(&units, p)? else {
                return Ok(Err(()));
            };
            path = Some(&input[byte_at(p)..byte_at(end.0)]);
            p = end.1;
        } else {
            // Opaque: no path.
            path = None;
            let q = units[p..]
                .iter()
                .position(|&c| c == '#')
                .map_or(n, |q| p + q);
            if q <= p || scan(&units[p..q], URIC) != Some(q - p) {
                return Ok(Err(()));
            }
            p = q;
        }
    } else {
        let Some(end) = hierarchical(&units, 0)? else {
            return Ok(Err(()));
        };
        path = Some(&input[..byte_at(end.0)]);
        p = end.1;
    }
    if units.get(p) == Some(&'#') {
        if scan(&units[p + 1..], URIC) != Some(n - p - 1) {
            return Ok(Err(()));
        }
        p = n;
    }
    if p < n {
        return Ok(Err(()));
    }
    Ok(Ok(Uri { scheme, path }))
}

/// `parseHierarchical(start, n)`: where the path ends and where parsing
/// goes on, `None` for a syntax error.
fn hierarchical(units: &[char], start: usize) -> Result<Option<(usize, usize)>, String> {
    if units.get(start) == Some(&'/') && units.get(start + 1) == Some(&'/') {
        return Err("a resource name with a URI authority, which froe does not parse".into());
    }
    let q = units[start..]
        .iter()
        .position(|&c| matches!(c, '?' | '#'))
        .map_or(units.len(), |q| start + q);
    if scan(&units[start..q], PATH) != Some(q - start) {
        return Ok(None);
    }
    let mut p = q;
    if units.get(p) == Some(&'?') {
        p += 1;
        let q = units[p..]
            .iter()
            .position(|&c| c == '#')
            .map_or(units.len(), |q| p + q);
        if scan(&units[p..q], URIC) != Some(q - p) {
            return Ok(None);
        }
        p = q;
    }
    Ok(Some((q, p)))
}

/// Characters a component takes besides `%HH` and "other" characters.
const SCHEME: &str = "+-.";
const PATH: &str = "-_.!~*'()%:@&=+$,;/";
const URIC: &str = "-_.!~*'()%;/?:@&=+$,[]";

/// `scan(start, n, lowMask, highMask)` over a component: how far it
/// stays valid, `None` at a malformed escape (a `URISyntaxException`).
fn scan(units: &[char], allowed: &str) -> Option<usize> {
    let escapes = allowed.contains('%');
    let mut p = 0;
    while p < units.len() {
        let c = units[p];
        if c.is_ascii_alphanumeric() || (c != '%' && allowed.contains(c)) {
            p += 1;
        } else if escapes && c == '%' {
            if units.get(p + 1).is_some_and(char::is_ascii_hexdigit)
                && units.get(p + 2).is_some_and(char::is_ascii_hexdigit)
            {
                p += 3;
            } else {
                return None;
            }
        } else if escapes && u32::from(c) > 128 && !is_space_char(c) && !c.is_control() {
            p += 1;
        } else {
            break;
        }
    }
    Some(p)
}

/// `Character.isSpaceChar`: Zs, Zl and Zp.
fn is_space_char(c: char) -> bool {
    matches!(
        c,
        '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// `URI.decode(path)`: each run of `%HH` as UTF-8, `None` where Java's
/// decoder would put in a replacement character.
fn decode(path: &str) -> Option<String> {
    if !path.contains('%') {
        return Some(path.to_owned());
    }
    let mut decoded = String::new();
    let mut rest = path;
    while let Some(at) = rest.find('%') {
        decoded.push_str(&rest[..at]);
        rest = &rest[at..];
        let mut bytes = Vec::new();
        while let Some(hex) = rest.strip_prefix('%') {
            bytes.push(u8::from_str_radix(hex.get(..2)?, 16).ok()?);
            rest = &hex[2..];
        }
        decoded.push_str(&String::from_utf8(bytes).ok()?);
    }
    decoded.push_str(rest);
    Some(decoded)
}
