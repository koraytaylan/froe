//! The DOM `XMLReaderUtils.buildDOM` gives jempbox: Tika's
//! `DocumentBuilderFactory` (namespace aware, not validating, entity
//! references kept as nodes, comments and CDATA sections kept) over JDK
//! 21's Xerces, building the deferred DOM (`AbstractDOMParser` with
//! deferred node expansion).
//!
//! The tree is built from the image parser's own events (`tika/xml`'s
//! [`sax::parse_dom`]), as `AbstractDOMParser` builds it:
//!
//! * character data becomes text nodes, and consecutive text nodes read as
//!   one (`DeferredDocumentImpl` merges them when the node is expanded);
//! * a CDATA section is a node of its own, its value every chunk the
//!   scanner reported inside it;
//! * comments and processing instructions are nodes;
//! * an entity reference in content is an empty node: with
//!   `create-entity-ref-nodes` JDK 21's scanner calls
//!   `startGeneralEntity` alone and never reads the replacement text;
//! * an element's attributes are the parser's (normalized, defaulted, with
//!   the namespace declarations a namespace-aware DOM keeps as `xmlns`
//!   attributes), in `AttributeMap` order (sorted by name).

use crate::tika::JavaCharsets;
use crate::tika::sink::Step;
use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};

/// The document node's index.
pub(super) const DOCUMENT: usize = 0;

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
    /// A text node's value (consecutive text merged).
    Text(Vec<u16>),
    /// A CDATA section's value.
    Data(Vec<u16>),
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

/// Builds the tree from the parser's events.
struct Builder {
    /// The nodes so far.
    nodes: Vec<Node>,
    /// The open elements (and an open CDATA section) inside the document.
    open: Vec<usize>,
    /// Namespace declarations reported before the next element.
    declarations: Vec<(String, String)>,
}

/// `String.compareTo`: UTF-16 code unit order.
fn java_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

impl Builder {
    /// The innermost open node.
    fn current(&self) -> usize {
        *self.open.last().unwrap_or(&DOCUMENT)
    }

    /// Appends a node to the innermost open node.
    fn append(&mut self, kind: Kind) -> usize {
        self.nodes.push(Node {
            kind,
            children: Vec::new(),
        });
        let index = self.nodes.len() - 1;
        let parent = self.current();
        self.nodes[parent].children.push(index);
        index
    }

    /// `characters`, `ignorableWhitespace`: text appended to the open
    /// CDATA section, or merged into a text node just before it.
    fn text(&mut self, units: &[u16]) {
        let current = self.current();
        if let Kind::Data(data) = &mut self.nodes[current].kind {
            data.extend_from_slice(units);
            return;
        }
        if units.is_empty() {
            return;
        }
        if let Some(&last) = self.nodes[current].children.last()
            && let Kind::Text(text) = &mut self.nodes[last].kind
        {
            text.extend_from_slice(units);
            return;
        }
        self.append(Kind::Text(units.to_vec()));
    }
}

impl ContentHandler for Builder {
    fn start_element(&mut self, _: &str, _: &str, qname: &str, attributes: &[Attribute]) -> Step {
        let mut all = std::mem::take(&mut self.declarations);
        all.extend(attributes.iter().map(|attribute| {
            (
                attribute.qname.clone(),
                String::from_utf16_lossy(&attribute.value),
            )
        }));
        all.sort_by(|left, right| java_order(&left.0, &right.0));
        let element = self.append(Kind::Element {
            name: qname.to_owned(),
            attributes: all,
        });
        self.open.push(element);
        Ok(())
    }

    fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
        self.open.pop();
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
        self.append(Kind::Other);
        Ok(())
    }

    fn comment(&mut self, _: &[u16]) -> Step {
        self.append(Kind::Other);
        Ok(())
    }

    fn start_cdata(&mut self) -> Step {
        let section = self.append(Kind::Data(Vec::new()));
        self.open.push(section);
        Ok(())
    }

    fn end_cdata(&mut self) -> Step {
        if matches!(self.nodes[self.current()].kind, Kind::Data(_)) {
            self.open.pop();
        }
        Ok(())
    }

    fn entity_reference(&mut self, _: &str) -> Step {
        self.append(Kind::Other);
        Ok(())
    }
}

impl Dom {
    /// `DocumentBuilder.parse` of `bytes`.
    ///
    /// # Errors
    ///
    /// The parse's failure.
    pub(super) fn parse(bytes: &[u8], charsets: &dyn JavaCharsets) -> Result<Self, SaxError> {
        let mut builder = Builder {
            nodes: vec![Node {
                kind: Kind::Document,
                children: Vec::new(),
            }],
            open: Vec::new(),
            declarations: Vec::new(),
        };
        sax::parse_dom(bytes, &mut builder, charsets)?;
        Ok(Self {
            nodes: builder.nodes,
        })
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
                Kind::Text(text) | Kind::Data(text) => Some(String::from_utf16_lossy(text)),
                _ => None,
            })
            .unwrap_or_default()
    }
}
