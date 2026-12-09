//! The type registry `MimeTypes.getDefaultMimeTypes()` builds:
//! `MimeTypesReader` (tika-core 1.28.5) over `tika-mimetypes.xml`, then
//! `MimeTypes.init` — with the `MediaTypeRegistry` (aliases and
//! `sub-class-of` parents) the reading leaves.
//!
//! The file is fixed, so a small reader of the XML it is written in
//! (elements, attributes, the five predefined entities, comments) stands
//! in for the SAX parser; the handler logic is `MimeTypesReader`'s.

use std::collections::HashMap;

use super::magic::{Clause, Detector};
use super::media::MediaType;
use super::patterns::Patterns;

/// `tika-mimetypes.xml` of tika-core 1.28.5, trailing blanks removed.
const TIKA_MIMETYPES: &str = include_str!("tika-mimetypes.xml");

/// A `Magic`: one top-level clause of a type's `magic` element.
pub(super) struct Magic {
    pub(super) priority: i32,
    pub(super) kind: usize,
    pub(super) clause: Clause,
}

/// `MimeTypes` with its `MediaTypeRegistry`, types by index.
pub(super) struct MimeTypes {
    /// Each type's `MediaType` string.
    pub(super) names: Vec<String>,
    /// `MimeType.isInterpreted`.
    pub(super) interpreted: Vec<bool>,
    /// `MimeType.rootXML`: namespace URI and local name, either absent.
    pub(super) root_xml: Vec<Vec<(Option<String>, Option<String>)>>,
    /// `MimeTypes.types`, by `MediaType` string.
    by_name: HashMap<String, usize>,
    /// `MediaTypeRegistry.registry`: a type or alias to its type.
    registry: HashMap<String, String>,
    /// `MediaTypeRegistry.inheritance`: a type to its declared parent.
    inheritance: HashMap<String, String>,
    pub(super) patterns: Patterns,
    /// `MimeTypes.magics`, sorted.
    pub(super) magics: Vec<Magic>,
    /// `MimeTypes.xmls`, sorted.
    pub(super) xmls: Vec<usize>,
}

impl MimeTypes {
    /// `MimeTypes.getDefaultMimeTypes()`.
    ///
    /// # Panics
    ///
    /// Never for the registry this module holds (Java would throw while
    /// loading it, and the unit tests read it whole).
    pub(super) fn load() -> Self {
        let mut types = Self {
            names: Vec::new(),
            interpreted: Vec::new(),
            root_xml: Vec::new(),
            by_name: HashMap::new(),
            registry: HashMap::new(),
            inheritance: HashMap::new(),
            patterns: Patterns::new(),
            magics: Vec::new(),
            xmls: Vec::new(),
        };
        for name in ["application/octet-stream", "text/plain", "application/xml"] {
            types.add(name.to_owned());
        }
        let mut magics: Vec<Vec<(i32, Clause)>> = Vec::new();
        let mut reader = Reader {
            current: None,
            priority: 0,
            records: Vec::new(),
        };
        for event in events(TIKA_MIMETYPES) {
            match event {
                Event::Start(name, attributes) => reader.start(&mut types, name, &attributes),
                Event::End(name) => reader.end(&mut types, &mut magics, name),
            }
        }
        types.init(magics);
        types
    }

    /// `MimeTypes.add` of a new type.
    fn add(&mut self, name: String) -> usize {
        let index = self.names.len();
        self.registry.insert(name.clone(), name.clone());
        self.by_name.insert(name.clone(), index);
        self.names.push(name);
        self.interpreted.push(false);
        self.root_xml.push(Vec::new());
        index
    }

    /// `MimeTypes.forName`.
    fn for_name(&mut self, name: &str) -> usize {
        let media_type = MediaType::parse(name).expect("a valid type name");
        let normalized = self.normalize(&media_type).to_string();
        match self.by_name.get(&normalized) {
            Some(&index) => index,
            None => self.add(media_type.to_string()),
        }
    }

    /// `MimeTypes.init`: every type's magics, sorted by `Magic.compareTo`
    /// (priority, then size, then type, each descending; magics equal so
    /// far belong to one type, so their order cannot show), and the types
    /// with root elements, sorted by name.
    fn init(&mut self, magics: Vec<Vec<(i32, Clause)>>) {
        for (kind, list) in magics.into_iter().enumerate() {
            for (priority, clause) in list {
                self.magics.push(Magic {
                    priority,
                    kind,
                    clause,
                });
            }
        }
        let names = &self.names;
        self.magics.sort_by(|a, b| {
            (b.priority, b.clause.size(), utf16(&names[b.kind])).cmp(&(
                a.priority,
                a.clause.size(),
                utf16(&names[a.kind]),
            ))
        });
        self.xmls = (0..self.names.len())
            .filter(|&kind| !self.root_xml[kind].is_empty())
            .collect();
        self.xmls.sort_by_key(|&kind| utf16(&self.names[kind]));
    }

    /// `MediaTypeRegistry.normalize`.
    pub(super) fn normalize(&self, media_type: &MediaType) -> MediaType {
        match self.registry.get(&media_type.base) {
            None => media_type.clone(),
            Some(canonical) => {
                let canonical = MediaType::parse(canonical).expect("a registered type");
                if media_type.has_parameters() {
                    MediaType::with_parameters(&canonical, &media_type.parameters)
                } else {
                    canonical
                }
            }
        }
    }

    /// `MediaTypeRegistry.getSupertype`.
    pub(super) fn supertype(&self, media_type: &MediaType) -> Option<MediaType> {
        supertype(&self.inheritance, media_type)
    }

    /// `MediaTypeRegistry.isSpecializationOf(a, b)`.
    pub(super) fn is_specialization(&self, a: &str, b: &str) -> bool {
        is_specialization(&self.inheritance, a, b)
    }

    /// `MimeTypes.getRegisteredMimeType`'s lookup, by `MediaType` string.
    pub(super) fn index(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }
}

/// `getSupertype` over the parents read so far.
fn supertype(inheritance: &HashMap<String, String>, media_type: &MediaType) -> Option<MediaType> {
    let name = media_type.to_string();
    if let Some(parent) = inheritance.get(&name) {
        return MediaType::parse(parent);
    }
    let parent = if media_type.has_parameters() {
        media_type.base.clone()
    } else if media_type.subtype().ends_with("+xml") {
        "application/xml".to_owned()
    } else if media_type.subtype().ends_with("+zip") {
        "application/zip".to_owned()
    } else if media_type.kind() == "text" && name != "text/plain" {
        "text/plain".to_owned()
    } else if media_type.kind().contains("empty") && name != "application/x-empty" {
        "application/x-empty".to_owned()
    } else if name != "application/octet-stream" {
        "application/octet-stream".to_owned()
    } else {
        return None;
    };
    MediaType::parse(&parent)
}

/// `isSpecializationOf(a, b)`: `b` is among `a`'s supertypes.
fn is_specialization(inheritance: &HashMap<String, String>, a: &str, b: &str) -> bool {
    let mut current = MediaType::parse(a);
    // A chain ends at octet-stream; the bound only guards a cycle.
    for _ in 0..64 {
        current = current.and_then(|media_type| supertype(inheritance, &media_type));
        match &current {
            Some(media_type) if media_type.to_string() == b => return true,
            Some(_) => {}
            None => return false,
        }
    }
    false
}

/// `String.compareTo` order.
fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `MimeTypesReader`'s state between events.
struct Reader {
    /// `type`: the `mime-type` being read.
    current: Option<usize>,
    /// The `magic` element's priority.
    priority: i32,
    /// `ClauseRecord`s, innermost last: the `magic` element's, then one
    /// per open `match`.
    records: Vec<Record>,
}

/// `ClauseRecord`.
struct Record {
    clause: Option<Pending>,
    subclauses: Vec<Clause>,
}

/// A record's own clause before `stop`.
enum Pending {
    Match(Detector),
    /// `MinShouldMatchVal`.
    Min(usize),
}

impl Reader {
    /// `startElement`.
    fn start(&mut self, types: &mut MimeTypes, name: &str, attributes: &[(String, String)]) {
        let get = |key: &str| {
            attributes
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
        };
        let Some(kind) = self.current else {
            if name == "mime-type" {
                let kind = types.for_name(get("type").expect("a type"));
                types.interpreted[kind] = get("interpreted") == Some("true");
                self.current = Some(kind);
            }
            return;
        };
        let canonical = types.names[kind].clone();
        match name {
            "alias" => {
                let alias =
                    MediaType::parse(get("type").expect("an alias")).expect("a valid alias");
                types.registry.insert(alias.to_string(), canonical);
            }
            "sub-class-of" => {
                let parent =
                    MediaType::parse(get("type").expect("a parent")).expect("a valid parent");
                types.inheritance.insert(canonical, parent.to_string());
            }
            "glob" => {
                if let Some(pattern) = get("pattern") {
                    let is_regex = get("isregex") == Some("true");
                    let specializes = |a: usize, b: usize| {
                        is_specialization(&types.inheritance, &types.names[a], &types.names[b])
                    };
                    if types
                        .patterns
                        .add(pattern, is_regex, kind, &specializes)
                        .is_err()
                    {
                        panic!("a conflicting glob {pattern}");
                    }
                }
            }
            "root-XML" => {
                types.root_xml[kind].push((
                    get("namespaceURI").map(str::to_owned),
                    get("localName").map(str::to_owned),
                ));
            }
            "match" => {
                let clause = match get("minShouldMatch") {
                    Some(min) => Pending::Min(min.parse().expect("a count")),
                    None => Pending::Match(
                        Detector::parse(
                            get("type").unwrap_or("string"),
                            get("offset"),
                            get("value").expect("a value"),
                            get("mask"),
                        )
                        .expect("a valid match"),
                    ),
                };
                self.records.push(Record {
                    clause: Some(clause),
                    subclauses: Vec::new(),
                });
            }
            "magic" => {
                self.priority = get("priority")
                    .filter(|value| !value.is_empty())
                    .map_or(50, |value| value.parse().expect("a priority"));
                self.records.push(Record {
                    clause: None,
                    subclauses: Vec::new(),
                });
            }
            _ => {}
        }
    }

    /// `endElement`.
    fn end(&mut self, types: &mut MimeTypes, magics: &mut Vec<Vec<(i32, Clause)>>, name: &str) {
        let Some(kind) = self.current else {
            return;
        };
        match name {
            "mime-type" => self.current = None,
            "match" => {
                // `ClauseRecord.stop`.
                let record = self.records.pop().expect("an open match");
                let clause = match record.clause.expect("a match clause") {
                    Pending::Min(min) => Clause::MinShouldMatch(min, record.subclauses),
                    Pending::Match(detector) if record.subclauses.is_empty() => {
                        Clause::Match(detector)
                    }
                    Pending::Match(detector) => {
                        let mut subclauses = record.subclauses;
                        let inner = if subclauses.len() == 1 {
                            subclauses.pop().expect("one subclause")
                        } else {
                            Clause::Or(subclauses)
                        };
                        Clause::And(vec![Clause::Match(detector), inner])
                    }
                };
                self.records
                    .last_mut()
                    .expect("an enclosing record")
                    .subclauses
                    .push(clause);
            }
            "magic" => {
                let record = self.records.pop().expect("an open magic");
                if magics.len() < types.names.len() {
                    magics.resize_with(types.names.len(), Vec::new);
                }
                magics[kind].extend(
                    record
                        .subclauses
                        .into_iter()
                        .map(|clause| (self.priority, clause)),
                );
            }
            _ => {}
        }
    }
}

/// A start or end tag of the registry file.
enum Event<'a> {
    Start(&'a str, Vec<(String, String)>),
    End(&'a str),
}

/// The registry file's tags in order (an empty-element tag gives both).
fn events(text: &str) -> Vec<Event<'_>> {
    let mut events = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->").expect("a closed comment") + 3..];
        } else if let Some(after) = rest.strip_prefix("<?") {
            rest = &after[after.find("?>").expect("a closed declaration") + 2..];
        } else if let Some(after) = rest.strip_prefix("</") {
            let close = after.find('>').expect("a closed end tag");
            events.push(Event::End(after[..close].trim()));
            rest = &after[close + 1..];
        } else {
            let (tag, after) = tag(&rest[1..]);
            events.push(Event::Start(tag.0, tag.1));
            if tag.2 {
                events.push(Event::End(tag.0));
            }
            rest = after;
        }
    }
    events
}

/// A start tag: its name, attributes and whether it is empty.
type Tag<'a> = (&'a str, Vec<(String, String)>, bool);

/// A start tag after its `<`, and the text after it.
fn tag(text: &str) -> (Tag<'_>, &str) {
    let name_end = text
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        .expect("a tag name");
    let name = &text[..name_end];
    let mut rest = &text[name_end..];
    let mut attributes = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            return ((name, attributes, true), after);
        }
        if let Some(after) = rest.strip_prefix('>') {
            return ((name, attributes, false), after);
        }
        let equals = rest.find('=').expect("an attribute");
        let key = rest[..equals].trim();
        let after = rest[equals + 1..].trim_start();
        let quote = after.chars().next().expect("a quoted value");
        let close = after[1..].find(quote).expect("a closed value") + 1;
        attributes.push((key.to_owned(), unescape(&after[1..close])));
        rest = &after[close + 1..];
    }
}

/// An attribute value: whitespace normalized to spaces, the predefined
/// entities and character references replaced.
fn unescape(value: &str) -> String {
    let value = value.replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    let mut rest = value.as_str();
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let semicolon = rest[at..].find(';').expect("a closed reference") + at;
        let entity = &rest[at + 1..semicolon];
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let code = match entity.strip_prefix("#x") {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => entity
                        .strip_prefix('#')
                        .expect("a character reference")
                        .parse(),
                };
                out.push(char::from_u32(code.expect("a code point")).expect("a character"));
            }
        }
        rest = &rest[semicolon + 1..];
    }
    out.push_str(rest);
    out
}
