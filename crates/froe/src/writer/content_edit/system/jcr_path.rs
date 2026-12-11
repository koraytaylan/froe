//! A `PATH` value created from text, as `oak-store-spi`
//! `PartialValueFactory.createValue(String, PATH)` makes it: an identifier
//! path `[…]` kept as given, anything else mapped by `oak-core`
//! `NamePathMapperImpl.getOakPath` — which normalizes `.`, `..` and `[1]`
//! through `oak-core-spi` `namepath/JcrPathParser` — and the result checked
//! with `JcrPathParser.validate`.
//!
//! The parsers are ported state for state, `charAt` over UTF-16 code units
//! included, because what they accept is what Oak stores: `getOakPath`
//! returns a path that needs no mapping unchanged (an unregistered prefix
//! included — the session has no local remappings), and `validate` checks
//! only the path grammar.

use super::names::{NamespaceMappings, is_ncname};

/// `(char) -1`, which the path parser uses as its end marker — a literal
/// U+FFFF in the path is taken for it, as in Java.
const END: u16 = 0xFFFF;

/// The Oak path `createValue(text, PATH)` stores, or `None` where it throws
/// `ValueFormatException("Invalid path: …")`.
pub(super) fn oak_path(path: &str, namespaces: &NamespaceMappings) -> Option<String> {
    if path.starts_with('[') && path.ends_with(']') {
        return Some(path.to_owned());
    }
    let units: Vec<u16> = path.encode_utf16().collect();
    let mapped = if needs_full_mapping(&units) {
        map_path(&units, namespaces)?
    } else {
        path.to_owned()
    };
    let mapped_units: Vec<u16> = mapped.encode_utf16().collect();
    parse(&mapped_units, &mut Validation::default()).then_some(mapped)
}

/// `JcrPathParser.validate(jcrPath)`: whether the path parses, with no
/// `..` above a leading root.
pub(super) fn validate_path(path: &str) -> bool {
    let units: Vec<u16> = path.encode_utf16().collect();
    parse(&units, &mut Validation::default())
}

/// `JcrNameParser.validate(jcrName)`: whether the name parses.
pub(super) fn validate_name(name: &str) -> bool {
    parse_name(name, &mut Validation::default(), 0)
}

/// What a session's `NamePathMapperImpl.getOakPath(path)` gives.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionPath {
    /// The Oak path, mapped or as given.
    Oak(String),
    /// An identifier path `[…]`: the text between the brackets, which
    /// `IdentifierManager.getPath` resolves.
    Identifier(String),
    /// `null`: the path does not parse, or an identifier is unterminated.
    Null,
}

/// `NamePathMapperImpl.getOakPath(path)` of a session without local
/// remappings.
pub(super) fn session_path(path: &str, namespaces: &NamespaceMappings) -> SessionPath {
    let units: Vec<u16> = path.encode_utf16().collect();
    if !needs_full_mapping(&units) {
        return SessionPath::Oak(path.to_owned());
    }
    if units.first() == Some(&u16::from(b'[')) {
        return match path
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            Some(identifier) if units.len() > 1 => SessionPath::Identifier(identifier.to_owned()),
            _ => SessionPath::Null,
        };
    }
    map_path(&units, namespaces).map_or(SessionPath::Null, SessionPath::Oak)
}

/// `NamePathMapperImpl.needsFullMapping` for a session without local
/// namespace remappings. `i == colon + i` is Oak's own test (true only for
/// a colon at index 0), kept as written.
fn needs_full_mapping(path: &[u16]) -> bool {
    let Some(&first) = path.first() else {
        return true;
    };
    let mut slash: isize = -1;
    let mut colon: isize = -1;
    match first {
        unit if [b'{', b'[', b'.', b':'].map(u16::from).contains(&unit) => return true,
        unit if unit == u16::from(b'/') => {
            if path.len() == 1 {
                return false;
            }
            slash = 0;
        }
        _ => {}
    }
    let length = path.len().cast_signed();
    for (index, &unit) in path.iter().enumerate().skip(1) {
        let index = index.cast_signed();
        match u8::try_from(unit).unwrap_or(0) {
            b'{' | b'[' | b']' | b'|' | b'*' => return true,
            b'.' if index == slash + 1 => return true,
            b':' => {
                if index == slash + 1
                    || index == colon + index
                    || colon > slash
                    || index + 1 == length
                {
                    return true;
                }
                colon = index;
            }
            b'/' => {
                if index == slash + 1 || index == colon + index || index + 1 == length {
                    return true;
                }
                slash = index;
            }
            _ => {}
        }
    }
    false
}

/// The full-mapping branch of `getOakPath`: `None` where it returns `null`.
fn map_path(path: &[u16], namespaces: &NamespaceMappings) -> Option<String> {
    if path.first() == Some(&u16::from(b'[')) {
        // Unterminated identifier (a terminated one never reaches here).
        return None;
    }
    let mut mapper = Mapping {
        namespaces,
        elements: Vec::new(),
        failed: false,
    };
    parse(path, &mut mapper);
    if mapper.failed {
        return None;
    }
    let mut oak_form = String::new();
    for element in &mapper.elements {
        if !element.is_empty() {
            oak_form.push_str(element);
        }
        oak_form.push('/');
    }
    oak_form.pop();
    Some(oak_form)
}

/// `JcrPathParser.Listener` (with `JcrNameParser.Listener`'s methods).
trait PathListener {
    fn root(&mut self) -> bool;
    fn current(&mut self) -> bool;
    fn parent(&mut self) -> bool;
    fn name(&mut self, name: &str, index: i32) -> bool;
    fn error(&mut self);
}

/// `getOakPath`'s `PathListener`.
struct Mapping<'mappings> {
    namespaces: &'mappings NamespaceMappings,
    elements: Vec<String>,
    failed: bool,
}

impl PathListener for Mapping<'_> {
    fn root(&mut self) -> bool {
        if !self.elements.is_empty() {
            self.error();
            return false;
        }
        self.elements.push(String::new());
        true
    }

    fn current(&mut self) -> bool {
        true
    }

    fn parent(&mut self) -> bool {
        match self.elements.last().map(String::as_str) {
            None | Some("..") => {
                self.elements.push("..".to_owned());
                true
            }
            Some("") => {
                self.error();
                false
            }
            Some(_) => {
                self.elements.pop();
                true
            }
        }
    }

    fn name(&mut self, name: &str, index: i32) -> bool {
        if index < 0 {
            self.error();
            return false;
        }
        let Some(mut oak_name) = global_oak_name(self.namespaces, name) else {
            self.error();
            return false;
        };
        if index > 1 {
            oak_name = format!("{oak_name}[{index}]");
        }
        self.elements.push(oak_name);
        true
    }

    fn error(&mut self) {
        self.failed = true;
    }
}

/// `GlobalNameMapper.getOakNameOrNull` — what the session's
/// `LocalNameMapper` does without local remappings: only an expanded name
/// `{uri}local` is looked up (`{}` and `{internal}` without the registry); any
/// other name is its own Oak name, registered prefix or not.
pub(super) fn global_oak_name(namespaces: &NamespaceMappings, name: &str) -> Option<String> {
    let Some(expanded) = name.strip_prefix('{') else {
        return Some(name.to_owned());
    };
    let Some((uri, local)) = expanded.split_once('}') else {
        return Some(name.to_owned());
    };
    if uri.is_empty() {
        Some(local.to_owned())
    } else if uri == "internal" {
        Some(format!("rep:{local}"))
    } else if uri.contains(':') {
        namespaces
            .prefix_of(uri)
            .map(|prefix| format!("{prefix}:{local}"))
    } else {
        Some(name.to_owned())
    }
}

/// `JcrPathParser.validate`'s listener.
#[derive(Default)]
struct Validation {
    depth: i64,
    has_root: bool,
}

impl PathListener for Validation {
    fn root(&mut self) -> bool {
        !std::mem::replace(&mut self.has_root, true)
    }

    fn current(&mut self) -> bool {
        true
    }

    fn parent(&mut self) -> bool {
        self.depth -= 1;
        !self.has_root || self.depth >= 0
    }

    fn name(&mut self, _name: &str, _index: i32) -> bool {
        self.depth += 1;
        true
    }

    fn error(&mut self) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathState {
    PrefixStart,
    Prefix,
    NameStart,
    Name,
    Index,
    IndexEnd,
    Dot,
    DotDot,
    Uri,
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `String.indexOf(char, from)` (a negative `from` is zero).
fn index_of(units: &[u16], unit: u8, from: isize) -> isize {
    let from = usize::try_from(from.max(0)).unwrap_or(usize::MAX);
    units
        .iter()
        .skip(from)
        .position(|&candidate| candidate == u16::from(unit))
        .map_or(-1, |offset| (from + offset).cast_signed())
}

/// `String.lastIndexOf(char, from)`.
fn last_index_of(units: &[u16], unit: u8, from: usize) -> isize {
    let end = from.min(units.len().saturating_sub(1));
    (0..=end)
        .rev()
        .find(|&index| units.get(index) == Some(&u16::from(unit)))
        .map_or(-1, usize::cast_signed)
}

/// `JcrPathParser.parse(jcrPath, listener)`.
fn parse(path: &[u16], listener: &mut dyn PathListener) -> bool {
    let length = path.len();
    if length == 1 && path[0] == u16::from(b'/') {
        listener.root();
        return true;
    }
    if length == 0 {
        return true;
    }
    let mut position = 0;
    if path[0] == u16::from(b'/') {
        if !listener.root() {
            return false;
        }
        position += 1;
    }
    let mut walk = PathWalk {
        path,
        state: PathState::PrefixStart,
        last_position: position,
        name: None,
        index: 0,
    };
    let mut was_slash = false;
    while position <= length {
        let unit = if position == length {
            END
        } else {
            path[position]
        };
        position += 1;
        if !walk.step(unit, position, was_slash, listener) {
            return false;
        }
        was_slash = unit == u16::from(b'/');
    }
    true
}

/// The parser's state between characters.
struct PathWalk<'path> {
    path: &'path [u16],
    state: PathState,
    last_position: usize,
    name: Option<String>,
    index: i32,
}

impl PathWalk<'_> {
    /// One character of `JcrPathParser.parse`'s loop, `position` already
    /// past it; `false` where the parse returns `false`.
    fn step(
        &mut self,
        unit: u16,
        position: usize,
        was_slash: bool,
        listener: &mut dyn PathListener,
    ) -> bool {
        use PathState::{Dot, DotDot, Index, IndexEnd, Name, NameStart, Prefix, PrefixStart, Uri};
        let state = self.state;
        let fail = |listener: &mut dyn PathListener| {
            listener.error();
            false
        };
        if unit == u16::from(b'/') || unit == END {
            return self.separator(unit, position, was_slash, listener);
        }
        match u8::try_from(unit).unwrap_or(0) {
            b'.' => match state {
                PrefixStart => self.state = Dot,
                Dot => self.state = DotDot,
                DotDot => self.state = Prefix,
                IndexEnd => return fail(listener),
                _ => {}
            },
            b':' => match state {
                Prefix if !was_slash => self.state = NameStart,
                Uri => {}
                // `PrefixStart`, a prefix after a slash, and every other
                // state.
                _ => return fail(listener),
            },
            b']' => {
                if state != Index {
                    return fail(listener);
                }
                let digits = text(&self.path[self.last_position..position - 1]);
                let Some(index) = crate::java::parse_java_signed_decimal(
                    &digits,
                    i128::from(i32::MIN),
                    i128::from(i32::MAX),
                )
                .and_then(|index| i32::try_from(index).ok()) else {
                    return fail(listener);
                };
                if index < 0 {
                    return fail(listener);
                }
                self.index = index;
                self.state = IndexEnd;
            }
            b'*' | b'|' => return fail(listener),
            b'{' => match state {
                PrefixStart if self.last_position == position - 1 => {
                    self.state = if index_of(self.path, b'}', position.cast_signed()) == -1 {
                        Name
                    } else {
                        Uri
                    };
                }
                Prefix | NameStart | Dot | DotDot => self.state = Name,
                _ => {}
            },
            b'}' => match state {
                Uri => {
                    let open = last_index_of(self.path, b'{', position);
                    self.state = if index_of(self.path, b':', open) == -1 {
                        Name
                    } else {
                        NameStart
                    };
                }
                PrefixStart | Dot | DotDot => self.state = Prefix,
                NameStart | Prefix => self.state = Name,
                IndexEnd => return fail(listener),
                _ => {}
            },
            b'[' => match state {
                Prefix | Name if was_slash => return fail(listener),
                Prefix | Name => {
                    self.state = Index;
                    self.name = Some(text(&self.path[self.last_position..position - 1]));
                    self.last_position = position;
                }
                PrefixStart | Dot | DotDot => self.state = Prefix,
                NameStart => self.state = Name,
                IndexEnd => return fail(listener),
                _ => {}
            },
            _ => match state {
                PrefixStart | Dot | DotDot => self.state = Prefix,
                NameStart => self.state = Name,
                IndexEnd => return fail(listener),
                _ => {}
            },
        }
        true
    }

    /// The `'/'` and end-of-path branch.
    fn separator(
        &mut self,
        unit: u16,
        position: usize,
        was_slash: bool,
        listener: &mut dyn PathListener,
    ) -> bool {
        use PathState::{Dot, DotDot, IndexEnd, Name, NameStart, Prefix, PrefixStart, Uri};
        let state = self.state;
        if state == PrefixStart && unit != END {
            listener.error();
            return false;
        }
        match state {
            Prefix | Name | IndexEnd => {
                let name = match self.name.take() {
                    Some(name) => name,
                    None if was_slash => {
                        listener.error();
                        return false;
                    }
                    None => text(&self.path[self.last_position..position - 1]),
                };
                if !parse_name(&name, listener, self.index) {
                    return false;
                }
                self.state = PrefixStart;
                self.last_position = position;
                self.index = 0;
            }
            Dot | DotDot => {
                let accepted = if state == Dot {
                    listener.current()
                } else {
                    listener.parent()
                };
                if !accepted {
                    return false;
                }
                self.last_position = position;
                self.state = PrefixStart;
            }
            Uri | PrefixStart if !(state == Uri && unit == END) => {}
            // `NameStart`, `Index`, and a URI the path ends inside.
            NameStart | Uri | PrefixStart | PathState::Index => {
                listener.error();
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NameState {
    PrefixStart,
    Prefix,
    NameStart,
    Name,
    UriStart,
    Uri,
}

/// `JcrNameParser.parse(jcrName, listener, index)`.
fn parse_name(name: &str, listener: &mut dyn PathListener, index: i32) -> bool {
    use NameState::{Name, NameStart, Prefix, PrefixStart, Uri, UriStart};
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty() || name == "." || name == ".." {
        listener.error();
        return false;
    }
    let mut name_start = 0;
    let mut state = PrefixStart;
    for (position, &unit) in units.iter().enumerate() {
        match u8::try_from(unit).unwrap_or(0) {
            b':' => match state {
                Prefix if is_ncname(&text(&units[..position])) => state = NameStart,
                Uri => {}
                _ => {
                    listener.error();
                    return false;
                }
            },
            b'[' | b']' | b'*' | b'|' => {
                listener.error();
                return false;
            }
            b'/' => match state {
                UriStart => state = Uri,
                Uri => {}
                _ => {
                    listener.error();
                    return false;
                }
            },
            b'{' => match state {
                PrefixStart => state = UriStart,
                UriStart | Uri => {
                    state = Name;
                    name_start = 0;
                }
                NameStart => {
                    state = Name;
                    name_start = position;
                }
                _ => {}
            },
            b'}' => match state {
                UriStart | Uri => {
                    let uri = text(&units[1..position]);
                    if uri.is_empty() || uri.contains(':') || uri == "internal" {
                        state = NameStart;
                    } else if !uri.contains('/') {
                        state = Name;
                        name_start = 0;
                    } else {
                        listener.error();
                        return false;
                    }
                }
                PrefixStart => state = Prefix,
                NameStart => {
                    state = Name;
                    name_start = position;
                }
                _ => {}
            },
            _ => match state {
                PrefixStart => state = Prefix,
                NameStart => {
                    state = Name;
                    name_start = position;
                }
                UriStart => state = Uri,
                _ => {}
            },
        }
    }
    if state == Uri && (name.contains(':') || name.contains('/'))
        || name_start == units.len()
        || state == NameStart
    {
        listener.error();
        return false;
    }
    listener.name(name, index)
}

#[cfg(test)]
mod tests {
    use super::oak_path;
    use crate::writer::content_edit::system::names::NamespaceMappings;

    fn mappings() -> NamespaceMappings {
        NamespaceMappings::with([("jcr", "http://www.jcp.org/jcr/1.0"), ("ex", "urn:ex")])
    }

    /// Results of `PartialValueFactory`'s `PATH` branch — `getOakPath` of a
    /// `NamePathMapperImpl` over a `GlobalNameMapper` holding these two
    /// mappings, then `JcrPathParser.validate` — from the Oak 1.90.0 jars of
    /// the pinned image on a JDK 21.
    #[test]
    fn paths_normalize_as_get_oak_path_does() {
        let mappings = mappings();
        for (path, expected) in [
            ("/a/b", Some("/a/b")),
            ("a/b", Some("a/b")),
            ("/", Some("/")),
            ("[0123]", Some("[0123]")),
            ("zz:a", Some("zz:a")),
            ("/a/./b", Some("/a/b")),
            ("/a/../b", Some("/b")),
            ("a/..", Some("")),
            ("../a", Some("../a")),
            ("..", Some("..")),
            (".", Some("")),
            ("/a[1]/b[2]", Some("/a/b[2]")),
            ("{urn:ex}x/y", Some("ex:x/y")),
            ("a/", Some("a")),
            ("ex:a/", Some("ex:a")),
            ("/..", None),
            ("a//b", None),
            ("a[0x1]", None),
            ("a[-1]", None),
            ("[open", None),
            ("{urn:none}x", None),
            ("zz:a/", Some("zz:a")),
            ("a/b*", None),
            ("a:", None),
            ("/a[1]x", None),
            ("a[+2]", Some("a[2]")),
            ("a[]", None),
            ("{}x", Some("x")),
            ("{internal}x", Some("rep:x")),
            ("/{urn:ex}x", Some("/ex:x")),
            ("a{b}c/d", Some("a{b}c/d")),
            ("x::y", None),
            (":x", None),
            ("a/b:c:d", None),
            ("a/{x/y}z", None),
            ("{a/b}c", None),
            (".a/b", Some(".a/b")),
            ("a/.b/", Some("a/.b")),
            ("/a/b/../../..", None),
            ("a b/c", Some("a b/c")),
            ("ex:a/./", Some("ex:a")),
            ("jcr:content/..", Some("")),
            ("/.", Some("")),
            ("a/[1]", None),
            ("a[1]/", Some("a")),
            ("{urn:ex}", None),
            ("a/{urn:ex}b[2]", Some("a/ex:b[2]")),
            ("./a", Some("a")),
            ("x:y:z", None),
            ("x/:y", None),
        ] {
            assert_eq!(oak_path(path, &mappings).as_deref(), expected, "{path:?}");
        }
    }
}
