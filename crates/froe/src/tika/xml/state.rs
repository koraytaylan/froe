//! The state of one parse: the fields of `XMLEntityManager`,
//! `XMLEntityScanner`, the document and DTD scanners, the DTD grammar and
//! the namespace context, gathered in [`Parser`] so the ported methods can
//! live in several files.

use std::collections::HashMap;
use std::rc::Rc;

use super::input::{Reader, Rewindable};
use super::limits::Limits;
pub(super) use super::limits::{ELEMENT_ATTRIBUTE_LIMIT, MAX_NAME_LIMIT};
use super::sax::ContentHandler;
use super::{Error, Result};

/// `Entity.ScannedEntity`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the flags of Xerces' `ScannedEntity`"
)]
pub(super) struct Entity {
    /// `name`: `[xml]` for the document, `%name` for parameter entities.
    pub(super) name: String,
    /// `ch`.
    pub(super) ch: Vec<u16>,
    /// `position`.
    pub(super) position: usize,
    /// `count`.
    pub(super) count: usize,
    /// `reader`.
    pub(super) reader: Reader,
    /// `isExternal`: only the document entity here.
    pub(super) is_external: bool,
    /// `isGE`.
    pub(super) is_ge: bool,
    /// `literal`.
    pub(super) literal: bool,
    /// `mayReadChunks`.
    pub(super) may_read_chunks: bool,
    /// `xmlDeclChunkRead`.
    pub(super) xml_decl_chunk_read: bool,
    /// `encoding`.
    pub(super) encoding: Option<String>,
    /// What this parse knows of `ch`: below `known` what it wrote; from
    /// there to `inherited` what an earlier parse on the thread left in the
    /// pooled array (spec-jdk-xml §4); past that zeros.
    pub(super) contents: Contents,
}

/// What a parse knows of an entity's character array (spec-jdk-xml §4).
#[derive(Clone, Copy, Debug)]
pub(super) struct Contents {
    /// The units from the start this parse has written.
    known: usize,
    /// The end of the units an earlier parse left.
    inherited: usize,
}

impl Contents {
    /// An array of `length` units: taken from the thread's pool (`pooled`),
    /// holding what an earlier parse left, or newly allocated, zeros.
    pub(super) const fn new(length: usize, pooled: bool) -> Self {
        Self {
            known: 0,
            inherited: if pooled { length } else { 0 },
        }
    }

    /// Units `from..from + length` written.
    pub(super) fn wrote(&mut self, from: usize, length: usize) {
        if from <= self.known {
            self.known = self.known.max(from + length);
        }
    }

    /// Whether reading `from..from + length` shows an earlier parse's units.
    const fn shows_history(self, from: usize, length: usize) -> bool {
        let end = from + length;
        let start = if from > self.known { from } else { self.known };
        start < end && start < self.inherited
    }
}

/// The refusal of a read that would show an earlier parse's units.
fn history() -> Error {
    Error::Undecidable(
        crate::tika::Undecidable::JvmHistory,
        "a read of entity buffer units this parse never wrote, which hold what an earlier parse \
         on the thread left in the pooled array"
            .into(),
    )
}

impl Entity {
    /// `ch[index]`.
    pub(super) fn at(&self, index: usize) -> Result<u16> {
        if index >= self.ch.len() {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException in the entity buffer".into(),
            ));
        }
        if self.contents.shows_history(index, 1) {
            return Err(history());
        }
        Ok(self.ch[index])
    }

    /// `ch` replaced by a new array of `length` units holding the first
    /// `copied` of the old: the rest zeros.
    pub(super) fn grow(&mut self, length: usize, copied: usize) {
        let mut grown = vec![0_u16; length];
        grown[..copied].copy_from_slice(&self.ch[..copied]);
        self.ch = grown;
        self.contents.known = self.contents.known.min(copied);
        self.contents.inherited = self.contents.inherited.min(copied);
    }

    /// `ch[index] = value`.
    pub(super) fn set(&mut self, index: usize, value: u16) -> Result<()> {
        if index >= self.ch.len() {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException in the entity buffer".into(),
            ));
        }
        self.ch[index] = value;
        self.contents.wrote(index, 1);
        Ok(())
    }

    /// `System.arraycopy(ch, from, ch, to, length)`.
    pub(super) fn copy_within(&mut self, from: usize, to: usize, length: usize) -> Result<()> {
        if length == 0 {
            return Ok(());
        }
        if from + length > self.ch.len() || to + length > self.ch.len() {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException in the entity buffer".into(),
            ));
        }
        if self.contents.shows_history(from, length) {
            return Err(history());
        }
        self.ch.copy_within(from..from + length, to);
        self.contents.wrote(to, length);
        Ok(())
    }

    /// `ch[from..from + length]`, for a string that Xerces builds.
    pub(super) fn slice(&self, from: usize, length: usize) -> Result<Vec<u16>> {
        if length == 0 {
            return Ok(Vec::new());
        }
        if self.contents.shows_history(from, length) {
            return Err(history());
        }
        Ok(self.ch[from..from + length].to_vec())
    }
}

/// `XMLScanner.NameType`, for the limit checks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NameType {
    Attribute,
    AttributeName,
    Comment,
    Doctype,
    ElementStart,
    ElementEnd,
    Entity,
    Notation,
    Pi,
    Reference,
}

/// A declared entity: `Entity.InternalEntity` or `Entity.ExternalEntity`.
#[derive(Clone, Debug)]
pub(super) enum EntityDecl {
    /// Replacement text.
    Internal(Rc<[u16]>),
    /// A parsed (`unparsed == false`) or unparsed external entity.
    External {
        /// Declared with `NDATA`.
        unparsed: bool,
    },
}

/// `XMLElementDecl.TYPE_CHILDREN`.
pub(super) const TYPE_CHILDREN: i32 = 3;

/// An `<!ATTLIST>` attribute definition in `DTDGrammar`.
#[derive(Clone, Debug)]
pub(super) struct AttributeDecl {
    /// The attribute's raw name.
    pub(super) name: String,
    /// `getAttributeTypeName`: `CDATA`, `ID`, `ENUMERATION`, ...
    pub(super) type_name: &'static str,
    /// `#REQUIRED`.
    pub(super) required: bool,
    /// The (normalized) default value.
    pub(super) default: Option<Vec<u16>>,
}

/// An element in `DTDGrammar`.
#[derive(Clone, Debug)]
pub(super) struct ElementDecl {
    /// `XMLElementDecl.type`: -1 until an `<!ELEMENT>` declares it.
    pub(super) kind: i32,
    /// Its attributes, the first definition of each, in order.
    pub(super) attributes: Vec<AttributeDecl>,
    /// Maps each attribute raw name to its index in `attributes`.
    pub(super) attribute_index: HashMap<String, usize>,
}

impl Default for ElementDecl {
    fn default() -> Self {
        Self::new()
    }
}

impl ElementDecl {
    /// An undeclared element entry before any `<!ELEMENT>` sets its kind.
    pub(super) fn new() -> Self {
        Self {
            kind: -1,
            attributes: Vec::new(),
            attribute_index: HashMap::new(),
        }
    }
}

/// Which `XMLEntityHandler` the entity manager reports to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum EntityHandler {
    /// None (`DTDDriver.dispatch` before the DTD scanner takes over).
    None,
    /// The document scanner.
    Document,
    /// The DTD scanner.
    Dtd,
}

/// The document scanner's `fScannerState`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
    Content,
    StartOfMarkup,
    Comment,
    Pi,
    Doctype,
    RootElement,
    Reference,
    BuiltInRefs,
    Cdata,
    CharacterData,
    StartElementTag,
    EndElementTag,
    Prolog,
    TrailingMisc,
    Terminated,
    DtdInternalDecls,
}

/// The document scanner's `fDriver`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Driver {
    XmlDecl,
    Prolog,
    Content,
    TrailingMisc,
}

/// What `next()` returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Event {
    StartDocument,
    StartElement,
    EndElement,
    Characters,
    Cdata,
    Comment,
    ProcessingInstruction,
    EntityReference,
    Dtd,
    EndDocument,
}

/// A `QName`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct QName {
    pub(super) prefix: Option<String>,
    pub(super) local: String,
    pub(super) raw: String,
    pub(super) uri: Option<String>,
}

/// An attribute in `XMLAttributesImpl`.
#[derive(Clone, Debug)]
pub(super) struct Attr {
    pub(super) name: QName,
    pub(super) type_name: &'static str,
    pub(super) value: Vec<u16>,
    pub(super) specified: bool,
}

/// `NamespaceSupport`: prefix and URI pairs, with the context marks and an
/// O(1) index of active `(scope_depth, uri)` stacks per prefix.
pub(super) struct Namespaces {
    pub(super) pairs: Vec<(String, Option<String>)>,
    pub(super) contexts: Vec<usize>,
    bindings: HashMap<String, Vec<(usize, Option<String>)>>,
}

/// `NamespaceContext.XML_URI`.
pub(super) const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
/// `NamespaceContext.XMLNS_URI`.
pub(super) const XMLNS_URI: &str = "http://www.w3.org/2000/xmlns/";

impl Namespaces {
    /// `reset()`.
    pub(super) fn new() -> Self {
        let mut bindings = HashMap::new();
        bindings.insert("xml".into(), vec![(0, Some(XML_URI.into()))]);
        bindings.insert("xmlns".into(), vec![(0, Some(XMLNS_URI.into()))]);
        Self {
            pairs: vec![
                ("xml".into(), Some(XML_URI.into())),
                ("xmlns".into(), Some(XMLNS_URI.into())),
            ],
            contexts: vec![2],
            bindings,
        }
    }

    fn depth(&self) -> usize {
        self.contexts.len() - 1
    }

    /// `pushContext()`.
    pub(super) fn push(&mut self) {
        self.contexts.push(self.pairs.len());
    }

    /// `popContext()`.
    pub(super) fn pop(&mut self) {
        if self.contexts.len() > 1 {
            let depth = self.depth();
            let size = self.contexts.pop().unwrap_or(2);
            for (prefix, _) in self.pairs.drain(size..) {
                if let Some(stack) = self.bindings.get_mut(&prefix) {
                    if stack.last().is_some_and(|(d, _)| *d == depth) {
                        stack.pop();
                    }
                    if stack.is_empty() {
                        self.bindings.remove(&prefix);
                    }
                }
            }
        }
    }

    fn start(&self) -> usize {
        self.contexts.last().copied().unwrap_or(2)
    }

    /// `declarePrefix(prefix, uri)`.
    pub(super) fn declare(&mut self, prefix: &str, uri: Option<String>) -> bool {
        if prefix == "xml" || prefix == "xmlns" {
            return false;
        }
        let depth = self.depth();
        if let Some(stack) = self.bindings.get_mut(prefix) {
            if let Some((last_depth, last_uri)) = stack.last_mut()
                && *last_depth == depth
            {
                last_uri.clone_from(&uri);
                let start = self.start();
                for pair in self.pairs[start..].iter_mut().rev() {
                    if pair.0 == prefix {
                        pair.1 = uri;
                        break;
                    }
                }
                return true;
            }
            stack.push((depth, uri.clone()));
        } else {
            self.bindings
                .insert(prefix.to_owned(), vec![(depth, uri.clone())]);
        }
        self.pairs.push((prefix.to_owned(), uri));
        true
    }

    /// `getURI(prefix)`.
    pub(super) fn uri(&self, prefix: &str) -> Option<String> {
        self.bindings
            .get(prefix)
            .and_then(|stack| stack.last())
            .and_then(|(_, uri)| uri.clone())
    }

    /// `containsPrefixInCurrentContext(prefix)`.
    pub(super) fn in_current(&self, prefix: &str) -> bool {
        if prefix == "xml" || prefix == "xmlns" {
            return false;
        }
        let depth = self.depth();
        self.bindings
            .get(prefix)
            .is_some_and(|stack| stack.last().is_some_and(|(d, _)| *d == depth))
    }

    /// The prefixes declared in the current context, in order.
    pub(super) fn declared(&self) -> Vec<(String, Option<String>)> {
        self.pairs[self.start()..].to_vec()
    }
}

/// One parse.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the flags of the Xerces components this one struct ports"
)]
pub(super) struct Parser<'p, 's> {
    pub(super) stream: Rewindable<'s>,
    pub(super) handler: &'p mut dyn ContentHandler,
    pub(super) bytes_reported: u64,

    // XMLEntityManager
    pub(super) current: Option<Entity>,
    pub(super) entity_stack: Vec<Entity>,
    pub(super) entities: HashMap<String, EntityDecl>,
    pub(super) entity_handler: EntityHandler,
    pub(super) limits: Limits,

    // XMLEntityScanner
    pub(super) offset: usize,
    pub(super) newlines: usize,
    pub(super) counted: bool,
    pub(super) white_space: Vec<usize>,
    pub(super) detecting_version: bool,
    /// Whether the version detector chose the XML 1.1 scanners.
    pub(super) xml11: bool,
    pub(super) listening: bool,

    // XMLDocumentScannerImpl and its supers
    pub(super) state: State,
    pub(super) driver: Driver,
    pub(super) markup_depth: i32,
    pub(super) entity_depth: usize,
    pub(super) entity_markup: Vec<i32>,
    pub(super) elements: Vec<QName>,
    pub(super) element_qname: QName,
    pub(super) empty_element: bool,
    pub(super) cdata_start: bool,
    pub(super) cdata_end: bool,
    pub(super) use_buffer: bool,
    pub(super) content_buffer: Vec<u16>,
    pub(super) temp_string: Vec<u16>,
    pub(super) found_built_in_refs: bool,
    pub(super) built_in_handled: bool,
    pub(super) scanning_attribute: bool,
    pub(super) standalone: bool,
    pub(super) has_external_dtd: bool,
    pub(super) seen_doctype: bool,
    pub(super) doctype_name: Option<String>,
    pub(super) pi_target: String,
    pub(super) reference_name: String,
    pub(super) attributes: Vec<Attr>,
    pub(super) xmlns_declared: bool,
    pub(super) bind_namespaces: bool,
    pub(super) last_event: Option<Event>,
    pub(super) namespaces: Namespaces,

    // XMLDTDScannerImpl
    pub(super) dtd_markup_depth: i32,
    pub(super) dtd_entity_depth: usize,
    pub(super) pe_stack: Vec<i32>,
    pub(super) seen_external_pe: bool,
    pub(super) in_dtd: bool,
    pub(super) dtd_default_bytes: usize,

    // XMLDTDValidator, XMLNSDTDValidator
    pub(super) grammar: Option<HashMap<String, ElementDecl>>,
    pub(super) validator: Vec<(QName, i32)>,
    pub(super) in_element_content: bool,
    pub(super) in_cdata_section: bool,
    /// `fCreateEntityRefNodes`: references in content stay unexpanded.
    pub(super) entity_reference_nodes: bool,
    /// Whether this is the `StAX` reader Tika's `ParseContext` makes
    /// (spec-jdk-xml.md §3), not `parseSAX`'s pooled parser.
    pub(super) stax: bool,
}

impl<'p, 's> Parser<'p, 's> {
    /// A parser over `stream`, reporting to `handler`.
    pub(super) fn new(stream: Rewindable<'s>, handler: &'p mut dyn ContentHandler) -> Self {
        Self {
            stream,
            handler,
            bytes_reported: 0,
            current: None,
            entity_stack: Vec::new(),
            entities: HashMap::new(),
            entity_handler: EntityHandler::None,
            entity_reference_nodes: false,
            stax: false,
            limits: Limits::default(),
            offset: 0,
            newlines: 0,
            counted: false,
            white_space: Vec::new(),
            detecting_version: false,
            xml11: false,
            listening: false,
            state: State::Content,
            driver: Driver::XmlDecl,
            markup_depth: 0,
            entity_depth: 0,
            entity_markup: Vec::new(),
            elements: Vec::new(),
            element_qname: QName::default(),
            empty_element: false,
            cdata_start: false,
            cdata_end: false,
            use_buffer: false,
            content_buffer: Vec::new(),
            temp_string: Vec::new(),
            found_built_in_refs: false,
            built_in_handled: false,
            scanning_attribute: false,
            standalone: false,
            has_external_dtd: false,
            seen_doctype: false,
            doctype_name: None,
            pi_target: String::new(),
            reference_name: String::new(),
            attributes: Vec::new(),
            xmlns_declared: false,
            bind_namespaces: false,
            last_event: None,
            namespaces: Namespaces::new(),
            dtd_markup_depth: 0,
            dtd_entity_depth: 0,
            pe_stack: Vec::new(),
            seen_external_pe: false,
            in_dtd: false,
            dtd_default_bytes: 0,
            grammar: None,
            validator: Vec::new(),
            in_element_content: false,
            in_cdata_section: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::java_charset::JdkCharsets;
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, Attribute, ContentHandler};

    type RecordedElement = (String, String, Vec<(String, String)>);

    #[derive(Default)]
    struct ScopeRecorder {
        prefix_mappings: Vec<(String, String)>,
        elements: Vec<RecordedElement>,
        end_mappings: Vec<String>,
    }

    impl ContentHandler for ScopeRecorder {
        fn start_prefix_mapping(&mut self, prefix: &str, uri: &str) -> Step {
            self.prefix_mappings
                .push((prefix.to_owned(), uri.to_owned()));
            Ok(())
        }

        fn end_prefix_mapping(&mut self, prefix: &str) -> Step {
            self.end_mappings.push(prefix.to_owned());
            Ok(())
        }

        fn start_element(
            &mut self,
            uri: &str,
            local_name: &str,
            _qname: &str,
            attributes: &[Attribute],
        ) -> Step {
            let attrs = attributes
                .iter()
                .map(|attr| (attr.qname.clone(), attr.uri.clone()))
                .collect();
            self.elements
                .push((local_name.to_owned(), uri.to_owned(), attrs));
            Ok(())
        }

        fn end_element(&mut self, _uri: &str, _local_name: &str, _qname: &str) -> Step {
            Ok(())
        }

        fn characters(&mut self, _units: &[u16]) -> Step {
            Ok(())
        }
    }

    #[test]
    fn ten_thousand_xmlns_declarations_and_deep_scopes_preserve_scoping() {
        let mut many_xmlns = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><r"#);
        for i in 0..ELEMENT_ATTRIBUTE_LIMIT {
            let _ = write!(many_xmlns, r#" xmlns:p{i}="urn:{i}""#);
        }
        many_xmlns.push_str("/>");
        let mut rec = ScopeRecorder::default();
        sax::parse(many_xmlns.as_bytes(), &mut rec, &JdkCharsets)
            .expect("10k xmlns declarations on one start tag should complete in O(A)");
        assert_eq!(rec.prefix_mappings.len(), ELEMENT_ATTRIBUTE_LIMIT);
        assert_eq!(
            rec.prefix_mappings[0],
            ("p0".to_owned(), "urn:0".to_owned())
        );
        assert_eq!(
            rec.prefix_mappings[ELEMENT_ATTRIBUTE_LIMIT - 1],
            (
                format!("p{}", ELEMENT_ATTRIBUTE_LIMIT - 1),
                format!("urn:{}", ELEMENT_ATTRIBUTE_LIMIT - 1)
            )
        );
        assert_eq!(rec.end_mappings.len(), ELEMENT_ATTRIBUTE_LIMIT);

        // Deep namespace scopes with shadowing, default unbinding, and 10,000 prefixed attributes.
        let mut deep = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?><root xmlns="urn:def0" xmlns:s="urn:outer">"#,
        );
        for d in 0..200 {
            let _ = write!(
                deep,
                r#"<lvl{d} xmlns="urn:def{d}" xmlns:s="urn:s{d}" xmlns:d{d}="urn:d{d}">"#
            );
        }
        deep.push_str(r#"<leaf_scope xmlns="" xmlns:s="urn:leaf"><leaf"#);
        for i in 0..ELEMENT_ATTRIBUTE_LIMIT {
            let _ = write!(deep, r#" s:a{i}="{i}""#);
        }
        deep.push_str("/></leaf_scope>");
        for d in (0..200).rev() {
            let _ = write!(deep, r#"<after{d} s:k="1"/></lvl{d}>"#);
        }
        deep.push_str(r#"<tail s:k="1"/></root>"#);

        let mut deep_rec = ScopeRecorder::default();
        sax::parse(deep.as_bytes(), &mut deep_rec, &JdkCharsets)
            .expect("deep scopes with 10k prefixed attributes should complete in O(A)");

        // Leaf element: default namespace unbound (""), 10,000 attributes bound to "urn:leaf".
        let leaf = deep_rec
            .elements
            .iter()
            .find(|(local, _, _)| local == "leaf")
            .expect("leaf element");
        assert_eq!(leaf.1, "");
        assert_eq!(leaf.2.len(), ELEMENT_ATTRIBUTE_LIMIT);
        assert_eq!(leaf.2[0], ("s:a0".to_owned(), "urn:leaf".to_owned()));
        assert_eq!(
            leaf.2[ELEMENT_ATTRIBUTE_LIMIT - 1],
            (
                format!("s:a{}", ELEMENT_ATTRIBUTE_LIMIT - 1),
                "urn:leaf".to_owned()
            )
        );

        // After popping leaf, `after199` sees `lvl199` default ns ("urn:def199") and s ("urn:s199").
        let after199 = deep_rec
            .elements
            .iter()
            .find(|(local, _, _)| local == "after199")
            .expect("after199");
        assert_eq!(after199.1, "urn:def199");
        assert_eq!(after199.2, vec![("s:k".to_owned(), "urn:s199".to_owned())]);

        // After popping all nested scopes, `tail` sees `root` default ns ("urn:def0") and s ("urn:outer").
        let tail = deep_rec
            .elements
            .iter()
            .find(|(local, _, _)| local == "tail")
            .expect("tail");
        assert_eq!(tail.1, "urn:def0");
        assert_eq!(tail.2, vec![("s:k".to_owned(), "urn:outer".to_owned())]);
    }

    #[test]
    fn namespaces_unit_scoping_and_immutability() {
        let mut ns = Namespaces::new();
        assert_eq!(ns.uri("xml").as_deref(), Some(XML_URI));
        assert_eq!(ns.uri("xmlns").as_deref(), Some(XMLNS_URI));
        assert!(!ns.in_current("xml"));
        assert!(!ns.in_current("xmlns"));
        assert!(!ns.declare("xml", Some("urn:bad".into())));
        assert!(!ns.declare("xmlns", Some("urn:bad".into())));

        ns.push();
        assert!(ns.declare("b", Some("urn:b1".into())));
        assert!(ns.declare("a", Some("urn:a1".into())));
        ns.push();
        assert!(!ns.in_current("b"));
        assert!(ns.declare("b", None));
        assert_eq!(ns.uri("b"), None);
        assert_eq!(ns.uri("a").as_deref(), Some("urn:a1"));
        ns.pop();

        assert_eq!(ns.uri("b").as_deref(), Some("urn:b1"));
        ns.pop();
        assert_eq!(ns.uri("b"), None);
        assert_eq!(ns.uri("a"), None);
    }

    #[test]
    fn namespaces_unit_redeclare_and_order() {
        let mut ns = Namespaces::new();
        ns.push();
        assert!(ns.declare("b", Some("urn:b1".into())));
        assert!(ns.declare("a", Some("urn:a1".into())));
        assert!(ns.in_current("b"));
        assert!(ns.in_current("a"));
        assert_eq!(
            ns.declared(),
            vec![
                ("b".into(), Some("urn:b1".into())),
                ("a".into(), Some("urn:a1".into())),
            ]
        );
        // Redeclaring in same scope updates in place and keeps order.
        assert!(ns.declare("b", Some("urn:b1-updated".into())));
        assert_eq!(ns.uri("b").as_deref(), Some("urn:b1-updated"));
        assert_eq!(
            ns.declared(),
            vec![
                ("b".into(), Some("urn:b1-updated".into())),
                ("a".into(), Some("urn:a1".into())),
            ]
        );
    }
}
