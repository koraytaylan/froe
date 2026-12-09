//! The node structure the deferred DOM gives a packet that has parsed, read
//! from its characters: per element, its text (with character and
//! predefined entity references, merged as the deferred DOM merges
//! consecutive text), CDATA sections, comments, processing instructions,
//! entity references and child elements.
//!
//! Tika's `DocumentBuilderFactory` keeps comments
//! (`setIgnoringComments(false)`) and CDATA sections (`setCoalescing(false)`)
//! as nodes of their own, and keeps entity references as nodes
//! (`setExpandEntityReferences(false)`, so `create-entity-ref-nodes`) that
//! hold their replacement text's nodes. The internal DTD subset's general
//! entities give that replacement text: the literal with its character
//! references expanded, parsed as content where it is used. An entity the
//! parser does not read (external, or undeclared beside an external subset
//! it never loads) is an empty reference node.

use std::collections::HashMap;

/// Deeper element or entity nesting is refused, not followed.
const MAXIMUM_DEPTH: usize = 512;

/// A node of an element's content.
pub(super) enum Content {
    /// Character data between markup.
    Text(String),
    /// A CDATA section.
    Data(String),
    /// A comment.
    Comment,
    /// A processing instruction.
    Instruction,
    /// An entity reference and the nodes of its replacement text.
    Reference(Vec<Content>),
    /// A child element: its index.
    Element(usize),
}

/// An element: its tag name and its content.
pub(super) struct Element {
    /// The qualified name as written.
    pub(super) name: String,
    /// The content, in order.
    pub(super) content: Vec<Content>,
}

/// One of the parser's events, to check the scan against.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// `startElement` with the qualified name.
    Start(String),
    /// `endElement`.
    End,
    /// Consecutive character data.
    Characters(Vec<u16>),
    /// `processingInstruction`.
    Instruction,
}

/// A general entity of the internal subset.
enum Entity {
    /// The replacement text.
    Internal(Vec<char>),
    /// An external or unparsed entity, which the parser does not read.
    External,
}

/// The characters and a position in them.
struct Scanner {
    /// The characters.
    characters: Vec<char>,
    /// The next character's index.
    position: usize,
}

/// The reason a packet is refused.
type Refusal = String;

impl Scanner {
    /// Whether the text at the position starts with `prefix`.
    fn at(&self, prefix: &str) -> bool {
        let mut index = self.position;
        for expected in prefix.chars() {
            if self.characters.get(index) != Some(&expected) {
                return false;
            }
            index += 1;
        }
        true
    }

    /// Whether every character is read.
    fn done(&self) -> bool {
        self.position >= self.characters.len()
    }

    /// The text from the position up to `end`, moving past `end`.
    fn until(&mut self, end: &str) -> Result<String, Refusal> {
        let start = self.position;
        while !self.at(end) {
            if self.done() {
                return Err(format!("no {end:?} in the XMP packet"));
            }
            self.position += 1;
        }
        let text = self.characters[start..self.position].iter().collect();
        self.position += end.chars().count();
        Ok(text)
    }

    /// Skips whitespace.
    fn skip_space(&mut self) {
        while self
            .characters
            .get(self.position)
            .is_some_and(|character| matches!(character, ' ' | '\t' | '\n' | '\r'))
        {
            self.position += 1;
        }
    }

    /// A name: everything up to whitespace or a delimiter.
    fn name(&mut self) -> String {
        let start = self.position;
        while self.characters.get(self.position).is_some_and(|character| {
            !matches!(
                character,
                ' ' | '\t' | '\n' | '\r' | '/' | '>' | '=' | ';' | '[' | '"' | '\''
            )
        }) {
            self.position += 1;
        }
        self.characters[start..self.position].iter().collect()
    }

    /// Skips to just past the next `>` outside quotes.
    fn skip_declaration(&mut self) -> Result<(), Refusal> {
        while let Some(&character) = self.characters.get(self.position) {
            self.position += 1;
            match character {
                '>' => return Ok(()),
                '"' | '\'' => {
                    self.until(&character.to_string())?;
                }
                _ => {}
            }
        }
        Err("an unterminated declaration in the XMP packet".to_owned())
    }
}

/// The document: its elements in document order, the root first.
struct Document {
    /// The internal subset's general entities.
    entities: HashMap<String, Entity>,
    /// The elements found so far.
    elements: Vec<Element>,
}

/// The elements of a packet, the root first, in document order.
pub(super) fn parse(units: &[u16]) -> Result<Vec<Element>, Refusal> {
    let text = String::from_utf16(units).map_err(|_| "unpaired surrogates in XMP".to_owned())?;
    let mut scanner = Scanner {
        characters: text.chars().collect(),
        position: 0,
    };
    let mut document = Document {
        entities: HashMap::new(),
        elements: Vec::new(),
    };
    if scanner.at("<?xml") {
        scanner.until("?>")?;
    }
    loop {
        scanner.skip_space();
        if scanner.at("<!--") {
            scanner.until("-->")?;
        } else if scanner.at("<?") {
            scanner.until("?>")?;
        } else if scanner.at("<!DOCTYPE") {
            scanner.position += "<!DOCTYPE".len();
            document_type(&mut scanner, &mut document.entities)?;
        } else if scanner.at("<") {
            document.element(&mut scanner, 0)?;
            return Ok(document.elements);
        } else {
            return Err("no root element in the XMP packet".to_owned());
        }
    }
}

/// The rest of a document type declaration: the internal subset's general
/// entities, the first declaration of a name binding it.
fn document_type(
    scanner: &mut Scanner,
    entities: &mut HashMap<String, Entity>,
) -> Result<(), Refusal> {
    while let Some(&character) = scanner.characters.get(scanner.position) {
        scanner.position += 1;
        match character {
            '>' => return Ok(()),
            '"' | '\'' => {
                scanner.until(&character.to_string())?;
            }
            '[' => {
                internal_subset(scanner, entities)?;
                scanner.skip_space();
                return scanner.until(">").map(|_| ());
            }
            _ => {}
        }
    }
    Err("an unterminated document type in the XMP packet".to_owned())
}

/// The internal subset up to its `]`.
fn internal_subset(
    scanner: &mut Scanner,
    entities: &mut HashMap<String, Entity>,
) -> Result<(), Refusal> {
    loop {
        scanner.skip_space();
        if scanner.at("]") {
            scanner.position += 1;
            return Ok(());
        } else if scanner.at("<!--") {
            scanner.until("-->")?;
        } else if scanner.at("<?") {
            scanner.until("?>")?;
        } else if scanner.at("<!ENTITY") {
            scanner.position += "<!ENTITY".len();
            entity_declaration(scanner, entities)?;
        } else if scanner.at("<!") {
            scanner.skip_declaration()?;
        } else {
            return Err("a parameter entity reference in the XMP packet's DTD".to_owned());
        }
    }
}

/// An `<!ENTITY` declaration after its keyword.
fn entity_declaration(
    scanner: &mut Scanner,
    entities: &mut HashMap<String, Entity>,
) -> Result<(), Refusal> {
    scanner.skip_space();
    if scanner.at("%") {
        return scanner.skip_declaration();
    }
    let name = scanner.name();
    if matches!(name.as_str(), "lt" | "gt" | "amp" | "apos" | "quot") {
        return Err("a predefined entity declared in the XMP packet's DTD".to_owned());
    }
    scanner.skip_space();
    let entity = match scanner.characters.get(scanner.position) {
        Some(&quote @ ('"' | '\'')) => {
            scanner.position += 1;
            let literal = scanner.until(&quote.to_string())?;
            Entity::Internal(replacement_text(&literal)?)
        }
        _ => Entity::External,
    };
    entities.entry(name).or_insert(entity);
    scanner.skip_declaration()
}

/// An entity literal's replacement text: character references expanded,
/// general entity references kept for where it is used.
fn replacement_text(literal: &str) -> Result<Vec<char>, Refusal> {
    if literal.contains('%') {
        return Err("a parameter entity reference in an XMP entity".to_owned());
    }
    let mut replacement = Vec::with_capacity(literal.len());
    let mut rest = literal;
    while let Some(start) = rest.find("&#") {
        replacement.extend(rest[..start].chars());
        let end = rest[start..]
            .find(';')
            .ok_or_else(|| "an unterminated reference in an XMP entity".to_owned())?;
        replacement.push(character_reference(&rest[start + 1..start + end])?);
        rest = &rest[start + end + 1..];
    }
    replacement.extend(rest.chars());
    Ok(replacement)
}

/// The character a `#…` reference names.
fn character_reference(name: &str) -> Result<char, Refusal> {
    let code = if let Some(hexadecimal) = name.strip_prefix("#x") {
        u32::from_str_radix(hexadecimal, 16).ok()
    } else {
        name.strip_prefix('#')
            .and_then(|decimal| decimal.parse().ok())
    };
    code.and_then(char::from_u32)
        .ok_or_else(|| "a bad character reference in the XMP packet".to_owned())
}

impl Document {
    /// An element from its start tag to its end tag.
    fn element(&mut self, scanner: &mut Scanner, depth: usize) -> Result<usize, Refusal> {
        if depth > MAXIMUM_DEPTH {
            return Err("XMP nested too deeply".to_owned());
        }
        scanner.position += 1;
        let name = scanner.name();
        let index = self.elements.len();
        self.elements.push(Element {
            name,
            content: Vec::new(),
        });
        if start_tag_is_empty(scanner)? {
            return Ok(index);
        }
        let content = self.content(scanner, depth + 1)?;
        if !scanner.at("</") {
            return Err("an unterminated element in the XMP packet".to_owned());
        }
        scanner.until(">")?;
        self.elements[index].content = content;
        Ok(index)
    }

    /// Content up to an end tag or the end of the characters.
    fn content(&mut self, scanner: &mut Scanner, depth: usize) -> Result<Vec<Content>, Refusal> {
        let mut content = Vec::new();
        while !scanner.done() && !scanner.at("</") {
            if scanner.at("<!--") {
                scanner.until("-->")?;
                content.push(Content::Comment);
            } else if scanner.at("<![CDATA[") {
                scanner.position += "<![CDATA[".len();
                content.push(Content::Data(scanner.until("]]>")?));
            } else if scanner.at("<?") {
                scanner.until("?>")?;
                content.push(Content::Instruction);
            } else if scanner.at("<") {
                let child = self.element(scanner, depth)?;
                content.push(Content::Element(child));
            } else if scanner.at("&") {
                scanner.position += 1;
                let name = scanner.until(";")?;
                self.reference(&name, &mut content, depth)?;
            } else {
                push_text(&mut content, scanner.characters[scanner.position]);
                scanner.position += 1;
            }
        }
        Ok(content)
    }

    /// A reference: a character into the text, or an entity reference
    /// node holding its replacement text's nodes.
    fn reference(
        &mut self,
        name: &str,
        content: &mut Vec<Content>,
        depth: usize,
    ) -> Result<(), Refusal> {
        if name.starts_with('#') {
            push_text(content, character_reference(name)?);
            return Ok(());
        }
        let predefined = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "apos" => Some('\''),
            "quot" => Some('"'),
            _ => None,
        };
        if let Some(character) = predefined {
            push_text(content, character);
            return Ok(());
        }
        if depth > MAXIMUM_DEPTH {
            return Err("XMP entities nested too deeply".to_owned());
        }
        let replacement = match self.entities.get(name) {
            Some(Entity::Internal(replacement)) => replacement.clone(),
            Some(Entity::External) | None => Vec::new(),
        };
        let mut inner = Scanner {
            characters: replacement,
            position: 0,
        };
        let nodes = self.content(&mut inner, depth + 1)?;
        if !inner.done() {
            return Err("an XMP entity with an unbalanced end tag".to_owned());
        }
        content.push(Content::Reference(nodes));
        Ok(())
    }
}

/// The rest of a start tag after its name: whether it is empty (`/>`).
fn start_tag_is_empty(scanner: &mut Scanner) -> Result<bool, Refusal> {
    loop {
        scanner.skip_space();
        if scanner.at("/>") {
            scanner.position += 2;
            return Ok(true);
        }
        if scanner.at(">") {
            scanner.position += 1;
            return Ok(false);
        }
        scanner.name();
        scanner.skip_space();
        if !scanner.at("=") {
            return Err("an attribute without a value in the XMP packet".to_owned());
        }
        scanner.position += 1;
        scanner.skip_space();
        match scanner.characters.get(scanner.position) {
            Some(&quote @ ('"' | '\'')) => {
                scanner.position += 1;
                scanner.until(&quote.to_string())?;
            }
            _ => return Err("an unquoted attribute in the XMP packet".to_owned()),
        }
    }
}

/// Appends a character to the text node that ends `content`, or a new one.
fn push_text(content: &mut Vec<Content>, character: char) {
    if let Some(Content::Text(text)) = content.last_mut() {
        text.push(character);
    } else {
        content.push(Content::Text(character.to_string()));
    }
}

/// The parser events the elements stand for: starts, ends, character
/// data (text, CDATA and replacement text, merged) and instructions.
pub(super) fn events(elements: &[Element]) -> Vec<Event> {
    let mut events = Vec::new();
    let mut pending = Vec::new();
    if !elements.is_empty() {
        element_events(elements, 0, &mut events, &mut pending);
    }
    events
}

/// One element's events.
fn element_events(
    elements: &[Element],
    index: usize,
    events: &mut Vec<Event>,
    pending: &mut Vec<u16>,
) {
    flush(events, pending);
    events.push(Event::Start(elements[index].name.clone()));
    content_events(elements, &elements[index].content, events, pending);
    flush(events, pending);
    events.push(Event::End);
}

/// The events of some content.
fn content_events(
    elements: &[Element],
    content: &[Content],
    events: &mut Vec<Event>,
    pending: &mut Vec<u16>,
) {
    for item in content {
        match item {
            Content::Text(text) | Content::Data(text) => pending.extend(text.encode_utf16()),
            Content::Comment => {}
            Content::Instruction => {
                flush(events, pending);
                events.push(Event::Instruction);
            }
            Content::Reference(nodes) => content_events(elements, nodes, events, pending),
            Content::Element(child) => element_events(elements, *child, events, pending),
        }
    }
}

/// Emits pending character data.
fn flush(events: &mut Vec<Event>, pending: &mut Vec<u16>) {
    if !pending.is_empty() {
        events.push(Event::Characters(std::mem::take(pending)));
    }
}
