//! The DOM `XMLReaderUtils.buildDOM` gives jempbox: Tika's
//! `DocumentBuilderFactory` (namespace aware, not validating, entity
//! references kept as nodes, comments and CDATA sections kept) over JDK
//! 21's Xerces, building the deferred DOM.
//!
//! Whether the packet parses, and the elements' attributes as Xerces
//! reports them (normalized, defaulted, with the namespace declarations a
//! namespace-aware DOM keeps as `xmlns` attributes), come from the image's
//! parser in `tika/xml`. The node structure, which its events do not show
//! (comments, CDATA sections and entity references split text nodes),
//! comes from scanning the decoded packet ([`super::markup`]); the scan
//! must reproduce the parser's elements and character data exactly, or
//! the packet is refused.

use super::encoding;
use super::markup::{self, Content, Event};
use crate::tika::JavaCharsets;
use crate::tika::sink::Step;
use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};

/// The document node's index.
pub(super) const DOCUMENT: usize = 0;

/// Why there is no DOM.
pub(super) enum Failure {
    /// The parse threw.
    Parse(SaxError),
    /// The port cannot build this DOM.
    Unsupported(String),
}

/// What a node is.
enum Kind {
    /// The document.
    Document,
    /// An element: its tag name and its attributes in the order Xerces'
    /// `AttributeMap` keeps them (sorted by name).
    Element {
        /// `getTagName()`: the qualified name.
        name: String,
        /// Names and values.
        attributes: Vec<(String, String)>,
    },
    /// A text or CDATA section node's value.
    Text(String),
    /// A comment, processing instruction or entity reference.
    Other,
}

/// A node and its children.
struct Node {
    /// What it is.
    kind: Kind,
    /// Its children's indices, in order.
    children: Vec<usize>,
}

/// A parsed document.
pub(super) struct Dom {
    /// The nodes; the document first.
    nodes: Vec<Node>,
}

/// Records the parser's events inside the root element and each
/// element's attributes.
#[derive(Default)]
struct Recorder {
    /// The events.
    events: Vec<Event>,
    /// Each element's attributes, in document order.
    attributes: Vec<Vec<(String, String)>>,
    /// The open elements.
    depth: usize,
    /// Namespace declarations reported before the next element.
    declarations: Vec<(String, String)>,
}

/// `String.compareTo`: UTF-16 code unit order.
fn java_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

impl Recorder {
    /// Character data, merged with the data before it.
    fn text(&mut self, units: &[u16]) {
        if units.is_empty() || self.depth == 0 {
            return;
        }
        if let Some(Event::Characters(pending)) = self.events.last_mut() {
            pending.extend_from_slice(units);
        } else {
            self.events.push(Event::Characters(units.to_vec()));
        }
    }
}

impl ContentHandler for Recorder {
    fn start_element(&mut self, _: &str, _: &str, qname: &str, attributes: &[Attribute]) -> Step {
        let mut all = std::mem::take(&mut self.declarations);
        all.extend(attributes.iter().map(|attribute| {
            (
                attribute.qname.clone(),
                String::from_utf16_lossy(&attribute.value),
            )
        }));
        all.sort_by(|left, right| java_order(&left.0, &right.0));
        self.attributes.push(all);
        self.events.push(Event::Start(qname.to_owned()));
        self.depth += 1;
        Ok(())
    }

    fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
        self.events.push(Event::End);
        self.depth = self.depth.saturating_sub(1);
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.text(units);
        Ok(())
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.text(units);
        Ok(())
    }

    fn start_prefix_mapping(&mut self, prefix: &str, uri: &str) -> Step {
        let name = if prefix.is_empty() {
            "xmlns".to_owned()
        } else {
            format!("xmlns:{prefix}")
        };
        self.declarations.push((name, uri.to_owned()));
        Ok(())
    }

    fn processing_instruction(&mut self, _: &str, _: &str) -> Step {
        if self.depth > 0 {
            self.events.push(Event::Instruction);
        }
        Ok(())
    }
}

impl Dom {
    /// `DocumentBuilder.parse` of `bytes`.
    pub(super) fn parse(bytes: &[u8], charsets: &dyn JavaCharsets) -> Result<Self, Failure> {
        let mut recorder = Recorder::default();
        sax::parse(bytes, &mut recorder, charsets).map_err(Failure::Parse)?;
        let units = encoding::decode(bytes, charsets).ok_or_else(|| {
            Failure::Unsupported("an XMP packet in an encoding the port does not decode".to_owned())
        })?;
        let elements = markup::parse(&units).map_err(Failure::Unsupported)?;
        if markup::events(&elements) != recorder.events
            || elements.len() != recorder.attributes.len()
        {
            return Err(Failure::Unsupported(
                "an XMP packet whose markup scan disagrees with the parser".to_owned(),
            ));
        }
        Ok(Self::build(elements, recorder.attributes))
    }

    /// The tree of `elements`, with the parser's attributes.
    fn build(elements: Vec<markup::Element>, attributes: Vec<Vec<(String, String)>>) -> Self {
        // Element `i` becomes node `i + 1`; other nodes follow.
        let mut nodes: Vec<Node> = Vec::with_capacity(elements.len() + 1);
        nodes.push(Node {
            kind: Kind::Document,
            children: vec![1],
        });
        let mut contents = Vec::with_capacity(elements.len());
        for (element, attributes) in elements.into_iter().zip(attributes) {
            nodes.push(Node {
                kind: Kind::Element {
                    name: element.name,
                    attributes,
                },
                children: Vec::new(),
            });
            contents.push(element.content);
        }
        let mut dom = Self { nodes };
        for (index, content) in contents.into_iter().enumerate() {
            dom.add_content(index + 1, content);
        }
        dom
    }

    /// Adds `content` as the children of `parent`: an entity reference
    /// node holds its replacement text's nodes.
    fn add_content(&mut self, parent: usize, content: Vec<Content>) {
        for item in content {
            let (kind, inner) = match item {
                Content::Element(child) => {
                    self.nodes[parent].children.push(child + 1);
                    continue;
                }
                Content::Text(text) | Content::Data(text) => (Kind::Text(text), Vec::new()),
                Content::Comment | Content::Instruction => (Kind::Other, Vec::new()),
                Content::Reference(inner) => (Kind::Other, inner),
            };
            self.nodes.push(Node {
                kind,
                children: Vec::new(),
            });
            let child = self.nodes.len() - 1;
            self.nodes[parent].children.push(child);
            self.add_content(child, inner);
        }
    }

    /// `getTagName()` of an element, `None` for other nodes.
    fn name(&self, node: usize) -> Option<&str> {
        match &self.nodes[node].kind {
            Kind::Element { name, .. } => Some(name),
            _ => None,
        }
    }

    /// `getElementsByTagName(name)`: the descendants of `node` (not `node`
    /// itself) named `name`, in document order.
    pub(super) fn elements_by_tag_name(&self, node: usize, name: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut stack: Vec<usize> = self.nodes[node].children.iter().rev().copied().collect();
        while let Some(next) = stack.pop() {
            if self.name(next) == Some(name) {
                found.push(next);
            }
            stack.extend(self.nodes[next].children.iter().rev().copied());
        }
        found
    }

    /// The first of [`Self::elements_by_tag_name`].
    pub(super) fn first_by_tag_name(&self, node: usize, name: &str) -> Option<usize> {
        let mut stack: Vec<usize> = self.nodes[node].children.iter().rev().copied().collect();
        while let Some(next) = stack.pop() {
            if self.name(next) == Some(name) {
                return Some(next);
            }
            stack.extend(self.nodes[next].children.iter().rev().copied());
        }
        None
    }

    /// The attributes of an element, in `NamedNodeMap` order.
    pub(super) fn attributes(&self, node: usize) -> &[(String, String)] {
        match &self.nodes[node].kind {
            Kind::Element { attributes, .. } => attributes,
            _ => &[],
        }
    }

    /// `getAttribute(name)` where `hasAttribute(name)`.
    pub(super) fn attribute(&self, node: usize, name: &str) -> Option<&str> {
        self.attributes(node)
            .iter()
            .find(|(attribute, _)| attribute == name)
            .map(|(_, value)| value.as_str())
    }

    /// The child elements of `node` named `name`, in order.
    pub(super) fn child_elements(&self, node: usize, name: &str) -> Vec<usize> {
        self.nodes[node]
            .children
            .iter()
            .copied()
            .filter(|&child| self.name(child) == Some(name))
            .collect()
    }

    /// `XMLUtil.getStringValue(element)`: the value of the last text (or
    /// CDATA section) child, or "".
    pub(super) fn string_value(&self, node: usize) -> String {
        self.nodes[node]
            .children
            .iter()
            .rev()
            .find_map(|&child| match &self.nodes[child].kind {
                Kind::Text(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }
}
