//! The state of one parse: the fields of `XMLEntityManager`,
//! `XMLEntityScanner`, the document and DTD scanners, the DTD grammar and
//! the namespace context, gathered in [`Parser`] so the ported methods can
//! live in several files.

use std::collections::HashMap;

use super::input::{Reader, Rewindable};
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
    /// How much of `ch` this parse has written: `ch` comes from a
    /// thread-local pool, so what lies past it is another parse's text.
    pub(super) written: usize,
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
    /// Whether `ch` is a new array (a `StAX` reader's own pool), so what
    /// lies past `written` is zeros.
    pub(super) fresh: bool,
}

impl Entity {
    /// `ch[index]`.
    pub(super) fn at(&self, index: usize) -> Result<u16> {
        if index >= self.ch.len() {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException in the entity buffer".into(),
            ));
        }
        if index >= self.written && !self.fresh {
            return Err(Error::Undecidable(
                crate::tika::Undecidable::JvmHistory,
                "Xerces reads a pooled buffer past what this parse wrote".into(),
            ));
        }
        Ok(self.ch[index])
    }

    /// `ch[index] = value`.
    pub(super) fn set(&mut self, index: usize, value: u16) -> Result<()> {
        if index >= self.ch.len() {
            return Err(Error::Runtime(
                "ArrayIndexOutOfBoundsException in the entity buffer".into(),
            ));
        }
        self.ch[index] = value;
        self.written = self.written.max(index + 1);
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
        if from + length > self.written && !self.fresh {
            return Err(Error::Undecidable(
                crate::tika::Undecidable::JvmHistory,
                "Xerces copies a pooled buffer past what this parse wrote".into(),
            ));
        }
        self.ch.copy_within(from..from + length, to);
        self.written = self.written.max(to + length);
        Ok(())
    }

    /// `ch[from..from + length]`, for a string that Xerces builds.
    pub(super) fn slice(&self, from: usize, length: usize) -> Result<Vec<u16>> {
        if length == 0 {
            return Ok(Vec::new());
        }
        if from + length > self.written && !self.fresh {
            return Err(Error::Undecidable(
                crate::tika::Undecidable::JvmHistory,
                "Xerces reads a pooled buffer past what this parse wrote".into(),
            ));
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
    Internal(Vec<u16>),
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
#[derive(Clone, Debug, Default)]
pub(super) struct ElementDecl {
    /// `XMLElementDecl.type`: -1 until an `<!ELEMENT>` declares it.
    pub(super) kind: i32,
    /// Its attributes, the first definition of each, in order.
    pub(super) attributes: Vec<AttributeDecl>,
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

/// `NamespaceSupport`: prefix and URI pairs, with the context marks.
pub(super) struct Namespaces {
    pub(super) pairs: Vec<(String, Option<String>)>,
    pub(super) contexts: Vec<usize>,
}

/// `NamespaceContext.XML_URI`.
pub(super) const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
/// `NamespaceContext.XMLNS_URI`.
pub(super) const XMLNS_URI: &str = "http://www.w3.org/2000/xmlns/";

impl Namespaces {
    /// `reset()`.
    pub(super) fn new() -> Self {
        Self {
            pairs: vec![
                ("xml".into(), Some(XML_URI.into())),
                ("xmlns".into(), Some(XMLNS_URI.into())),
            ],
            contexts: vec![2],
        }
    }

    /// `pushContext()`.
    pub(super) fn push(&mut self) {
        self.contexts.push(self.pairs.len());
    }

    /// `popContext()`.
    pub(super) fn pop(&mut self) {
        if self.contexts.len() > 1 {
            let size = self.contexts.pop().unwrap_or(2);
            self.pairs.truncate(size);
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
        let start = self.start();
        for pair in self.pairs[start..].iter_mut().rev() {
            if pair.0 == prefix {
                pair.1 = uri;
                return true;
            }
        }
        self.pairs.push((prefix.to_owned(), uri));
        true
    }

    /// `getURI(prefix)`.
    pub(super) fn uri(&self, prefix: &str) -> Option<String> {
        self.pairs
            .iter()
            .rev()
            .find(|pair| pair.0 == prefix)
            .and_then(|pair| pair.1.clone())
    }

    /// `containsPrefixInCurrentContext(prefix)`.
    pub(super) fn in_current(&self, prefix: &str) -> bool {
        self.pairs[self.start()..]
            .iter()
            .any(|pair| pair.0 == prefix)
    }

    /// The prefixes declared in the current context, in order.
    pub(super) fn declared(&self) -> Vec<(String, Option<String>)> {
        self.pairs[self.start()..].to_vec()
    }
}

/// `XMLLimitAnalyzer` with the image's `XMLSecurityManager` limits under
/// secure processing (`entityExpansionLimit` set to 20 by Tika).
#[derive(Default)]
pub(super) struct Limits {
    pub(super) expansion: i64,
    pub(super) total_entity_size: i64,
    pub(super) entity_replacement: i64,
    pub(super) parameter_sizes: HashMap<String, i64>,
    pub(super) parameter_max: i64,
}

/// Tika's `MAX_ENTITY_EXPANSIONS`.
pub(super) const ENTITY_EXPANSION_LIMIT: i64 = 20;
/// `jdk.xml.entityExpansionLimit`'s default, which a `StAX` reader keeps.
pub(super) const STAX_ENTITY_EXPANSION_LIMIT: i64 = 64_000;
/// `jdk.xml.elementAttributeLimit`.
pub(super) const ELEMENT_ATTRIBUTE_LIMIT: usize = 10_000;
/// `jdk.xml.totalEntitySizeLimit`.
pub(super) const TOTAL_ENTITY_SIZE_LIMIT: i64 = 50_000_000;
/// `jdk.xml.maxParameterEntitySizeLimit`.
pub(super) const PARAMETER_ENTITY_SIZE_LIMIT: i64 = 1_000_000;
/// `jdk.xml.entityReplacementLimit`.
pub(super) const ENTITY_REPLACEMENT_LIMIT: i64 = 3_000_000;
/// `jdk.xml.maxXMLNameLimit`.
pub(super) const MAX_NAME_LIMIT: usize = 1000;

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

    // XMLDTDValidator, XMLNSDTDValidator
    pub(super) grammar: Option<HashMap<String, ElementDecl>>,
    pub(super) validator: Vec<(QName, i32)>,
    pub(super) in_element_content: bool,
    pub(super) in_cdata_section: bool,
    /// `fCreateEntityRefNodes`: references in content stay unexpanded.
    pub(super) entity_reference_nodes: bool,
    /// The `StAX` reader `XMLInputFactory.newFactory()` makes for
    /// `XMLReaderUtils.getXMLInputFactory()`: fresh buffers, the JDK's
    /// own entity expansion limit, and external DTDs and entities refused
    /// by `accessExternalDTD`.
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
            grammar: None,
            validator: Vec::new(),
            in_element_content: false,
            in_cdata_section: false,
        }
    }
}
