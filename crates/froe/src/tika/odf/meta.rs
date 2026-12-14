//! `OpenDocumentMetaParser.getContentHandler`: the handlers that read
//! `meta.xml` (or a flat document's `office:meta`) into the `Metadata`.
//!
//! Their only effect on the text is the head `XHTMLContentHandler` writes:
//! how many values the metadata holds when the body starts, and the
//! title. Kept as Tika has them: `ElementMetadataHandler` for the Dublin
//! Core elements (trimmed, deduplicated, `rdf:Bag`/`rdf:li` aware),
//! `MetadataHandler` behind a `MatchingContentHandler` for `meta:*`
//! elements (untrimmed, joined with `", "`), the user-defined fields as
//! `custom:<meta:name>` (the name persisting from one field to the next),
//! and the document statistics from their attributes — whose namespace
//! `NSNormalizerContentHandler` leaves unmapped.

use std::rc::Rc;

use super::matcher::{self, MAX_META_DEPTH, Matcher, Matching, Passed};
use super::support::{java_trim, string};
use crate::tika::Undecidable;
use crate::tika::metadata::{Metadata, Property, PropertyTypeError, TITLE};
use crate::tika::sink::{Halt, Step};
use crate::tika::xml::sax::{Attribute, ContentHandler};

const META_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Maximum cumulative metadata bytes buffered and stored by [`MetaState`].
pub(super) const MAX_META_BYTES: usize = 8 * 1024 * 1024;

const fn composite(primary: Property, secondaries: &'static [Property]) -> Property {
    Property::composite(primary, secondaries)
}

/// `TikaCoreProperties.CREATOR`.
const CREATOR: Property = composite(
    Property::bag("dc:creator"),
    &[
        Property::bag("meta:author"),
        Property::bag("creator"),
        Property::bag("Author"),
    ],
);
/// `TikaCoreProperties.DESCRIPTION`.
pub(crate) const DESCRIPTION: Property = composite(
    Property::text("dc:description"),
    &[Property::text("description")],
);
const fn dublin_core(name: &'static str, secondary: &'static [Property]) -> Property {
    composite(Property::text(name), secondary)
}
const CREATED: Property = composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);
const MODIFIED: Property = composite(
    Property::text("dcterms:modified"),
    &[
        Property::text("date"),
        Property::text("meta:save-date"),
        Property::text("Last-Save-Date"),
        Property::text("modified"),
        Property::text("Last-Modified"),
    ],
);
const SUBJECT: Property = composite(Property::text("cp:subject"), &[Property::text("subject")]);
const KEYWORDS: Property = composite(Property::bag("dc:subject"), &[Property::bag("Keywords")]);
const INITIAL_AUTHOR: Property = composite(
    Property::text("meta:initial-author"),
    &[Property::text("initial-creator")],
);

/// The Dublin Core elements, in `getContentHandler`'s order.
const DUBLIN_CORE: [(&str, Property); 10] = [
    ("title", TITLE),
    ("creator", CREATOR),
    ("description", DESCRIPTION),
    (
        "publisher",
        dublin_core("dc:publisher", &[Property::text("publisher")]),
    ),
    (
        "contributor",
        composite(
            Property::bag("dc:contributor"),
            &[Property::text("contributor")],
        ),
    ),
    ("type", dublin_core("dc:type", &[Property::text("type")])),
    (
        "format",
        dublin_core("dc:format", &[Property::text("format")]),
    ),
    (
        "identifier",
        dublin_core("dc:identifier", &[Property::text("identifier")]),
    ),
    (
        "language",
        dublin_core("dc:language", &[Property::text("language")]),
    ),
    (
        "rights",
        dublin_core("dc:rights", &[Property::text("rights")]),
    ),
];

/// The `meta:*` elements `getMeta` reads, after `creation-date` (which
/// precedes `dc:date` and `dc:subject`).
const METAS: [(&str, Property); 5] = [
    ("keyword", KEYWORDS),
    ("editing-duration", Property::text("Edit-Time")),
    ("editing-cycles", Property::text("editing-cycles")),
    ("initial-creator", INITIAL_AUTHOR),
    ("generator", Property::text("generator")),
];

/// `getStatistic`'s targets: a property, or a plain name (`add(String)`).
#[derive(Clone, Copy)]
enum Target {
    Property(Property),
    Name(&'static str),
}

const STATISTICS: [(Target, &str); 22] = [
    (
        Target::Property(Property::text("meta:object-count")),
        "object-count",
    ),
    (
        Target::Property(Property::text("meta:image-count")),
        "image-count",
    ),
    (
        Target::Property(Property::text("meta:page-count")),
        "page-count",
    ),
    (
        Target::Property(Property::text("xmpTPg:NPages")),
        "page-count",
    ),
    (
        Target::Property(Property::text("meta:table-count")),
        "table-count",
    ),
    (
        Target::Property(Property::text("meta:paragraph-count")),
        "paragraph-count",
    ),
    (
        Target::Property(Property::text("meta:word-count")),
        "word-count",
    ),
    (
        Target::Property(Property::text("meta:character-count")),
        "character-count",
    ),
    (
        Target::Property(Property::text("Object-Count")),
        "object-count",
    ),
    (
        Target::Property(Property::text("Image-Count")),
        "image-count",
    ),
    (Target::Property(Property::text("Page-Count")), "page-count"),
    (
        Target::Property(Property::text("Table-Count")),
        "table-count",
    ),
    (
        Target::Property(Property::text("Paragraph-Count")),
        "paragraph-count",
    ),
    (Target::Property(Property::text("Word-Count")), "word-count"),
    (
        Target::Property(Property::text("Character Count")),
        "character-count",
    ),
    (Target::Name("nbPage"), "page-count"),
    (Target::Name("nbPara"), "paragraph-count"),
    (Target::Name("nbWord"), "word-count"),
    (Target::Name("nbCharacter"), "character-count"),
    (Target::Name("nbTab"), "table-count"),
    (Target::Name("nbObject"), "object-count"),
    (Target::Name("nbImg"), "image-count"),
];

fn property_type(error: &PropertyTypeError) -> Halt {
    Halt::failed(format!(
        "org.apache.tika.metadata.PropertyTypeException: {} : SIMPLE",
        error.name
    ))
}

/// Cumulative metadata byte budget enforced across [`MetaState`].
#[derive(Default)]
struct MetaBudget {
    buffered: usize,
    written: usize,
}

impl MetaBudget {
    fn check(&self) -> Step {
        if self.buffered.saturating_add(self.written) > MAX_META_BYTES {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "ODF metadata size exceeds limit",
            ));
        }
        Ok(())
    }

    fn add_buffered(&mut self, units: usize) -> Step {
        self.buffered = self.buffered.saturating_add(units.saturating_mul(2));
        self.check()
    }

    fn release_buffered(&mut self, units: usize) {
        self.buffered = self.buffered.saturating_sub(units.saturating_mul(2));
    }

    fn add_written(&mut self, bytes: usize) -> Step {
        self.written = self.written.saturating_add(bytes);
        self.check()
    }
}

/// `AbstractMetadataHandler.addMetadata`.
fn add_abstract(
    metadata: &mut Metadata,
    target: Target,
    value: &str,
    budget: &mut MetaBudget,
) -> Step {
    if value.is_empty() {
        return Ok(());
    }
    let name = match target {
        Target::Property(property) => property.name,
        Target::Name(name) => name,
    };
    if metadata.values(name).len() > 1 {
        if !metadata.contains_value(name, value) {
            budget.add_written(value.len())?;
            match target {
                Target::Property(property) => metadata
                    .add(&property, value)
                    .map_err(|error| property_type(&error))?,
                Target::Name(name) => metadata.add_name(name, value),
            }
        }
        return Ok(());
    }
    match metadata.get(name).filter(|previous| !previous.is_empty()) {
        Some(previous) if previous == value => {}
        Some(_) => {
            budget.add_written(value.len())?;
            match target {
                Target::Property(property) if property.multi_valued => metadata
                    .add(&property, value)
                    .map_err(|error| property_type(&error))?,
                Target::Property(property) => metadata.set(&property, value),
                Target::Name(name) => metadata.add_name(name, value),
            }
        }
        None => {
            budget.add_written(value.len())?;
            match target {
                Target::Property(property) => metadata.set(&property, value),
                Target::Name(name) => metadata.set_name(name, value),
            }
        }
    }
    Ok(())
}

/// `ElementMetadataHandler` for a Dublin Core element.
struct ElementHandler {
    local_name: &'static str,
    property: Property,
    bagged: Vec<u16>,
    bagless: Vec<u16>,
    is_bagless: bool,
    match_level: i32,
    parent_match_level: i32,
}

impl ElementHandler {
    fn new(local_name: &'static str, property: Property) -> Self {
        Self {
            local_name,
            property,
            bagged: Vec::new(),
            bagless: Vec::new(),
            is_bagless: true,
            match_level: 0,
            parent_match_level: 0,
        }
    }

    fn is_parent(&self, uri: &str, local_name: &str) -> bool {
        uri == DC_NS && local_name == self.local_name
    }

    fn is_matching(&self, uri: &str, local_name: &str) -> bool {
        self.is_parent(uri, local_name)
            || (self.parent_match_level > 0
                && uri == RDF_NS
                && (local_name == "Bag" || local_name == "li"))
    }

    fn start(&mut self, uri: &str, local_name: &str) {
        if self.is_matching(uri, local_name) {
            self.match_level += 1;
        }
        if self.is_parent(uri, local_name) {
            self.parent_match_level += 1;
        }
    }

    fn end(
        &mut self,
        metadata: &mut Metadata,
        uri: &str,
        local_name: &str,
        budget: &mut MetaBudget,
    ) -> Step {
        if self.is_parent(uri, local_name) {
            self.parent_match_level -= 1;
        }
        if self.is_matching(uri, local_name) {
            self.match_level -= 1;
            if self.match_level == 2 {
                let value = string(&self.bagged);
                self.add(metadata, java_trim(&value), budget)?;
                budget.release_buffered(self.bagged.len());
                self.bagged.clear();
                self.is_bagless = false;
            }
            if self.match_level == 0 && self.is_bagless {
                let value = string(&self.bagless);
                if !value.is_empty() && !value.contains("Bag") {
                    self.add(metadata, java_trim(&value), budget)?;
                    budget.release_buffered(self.bagless.len());
                    self.bagless.clear();
                }
                self.is_bagless = true;
            }
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> usize {
        let mut added = 0;
        if self.parent_match_level > 0 && self.match_level > 2 {
            self.bagged.extend_from_slice(units);
            added += units.len();
        }
        if self.parent_match_level > 0 && self.match_level > 0 {
            self.bagless.extend_from_slice(units);
            added += units.len();
        }
        added
    }

    /// `ElementMetadataHandler.addMetadata`.
    fn add(&self, metadata: &mut Metadata, value: &str, budget: &mut MetaBudget) -> Step {
        if self.property.multi_valued {
            if !value.is_empty() && !metadata.contains_value(self.property.name, value) {
                budget.add_written(value.len())?;
                metadata
                    .add(&self.property, value)
                    .map_err(|error| property_type(&error))?;
            }
            return Ok(());
        }
        add_abstract(metadata, Target::Property(self.property), value, budget)
    }
}

/// What a `MatchingContentHandler` branch hands its matches to.
enum Delegate {
    /// `MetadataHandler`.
    Meta(Property),
    /// `AttributeDependantMetadataHandler(metadata, "meta:name", "custom:")`.
    UserDefined(Option<String>),
    /// `AttributeMetadataHandler(META_NS, attribute, …)`.
    Statistic(Target, &'static str),
}

struct Branch {
    matching: Matching,
    delegate: Delegate,
    buffer: Vec<u16>,
}

/// `MetadataHandler.addMetadata`: appends a non-empty `value` in place,
/// joined by `", "` to any non-empty previous value, respecting `budget`.
fn add_joined(
    metadata: &mut Metadata,
    property: &Property,
    value: &str,
    budget: &mut MetaBudget,
) -> Step {
    let added = if metadata
        .get(property.name)
        .is_some_and(|previous| !previous.is_empty())
    {
        2 + value.len()
    } else {
        value.len()
    };
    budget.add_written(added)?;
    metadata.append_joined(property, value);
    Ok(())
}

/// User-defined twin of [`add_joined`], writing to a plain metadata name.
fn add_joined_name(
    metadata: &mut Metadata,
    name: &str,
    value: &str,
    budget: &mut MetaBudget,
) -> Step {
    let added = if metadata
        .get(name)
        .is_some_and(|previous| !previous.is_empty())
    {
        2 + value.len()
    } else {
        value.len()
    };
    budget.add_written(added)?;
    metadata.append_joined_name(name, value);
    Ok(())
}

impl Branch {
    fn new(matcher: Rc<Matcher>, delegate: Delegate) -> Self {
        Self {
            matching: Matching::new(matcher),
            delegate,
            buffer: Vec::new(),
        }
    }

    fn start(
        &mut self,
        metadata: &mut Metadata,
        uri: &str,
        local_name: &str,
        attributes: &[Attribute],
        budget: &mut MetaBudget,
    ) -> Step {
        let Passed::Start(matches) = self.matching.start(uri, local_name, attributes)? else {
            return Ok(());
        };
        match &mut self.delegate {
            Delegate::Meta(property) => {
                for attribute in matches {
                    let value = string(&attribute.value);
                    if !value.is_empty() {
                        add_joined(metadata, property, &value, budget)?;
                    }
                }
            }
            Delegate::UserDefined(name) => {
                if let Some(raw) = matches
                    .iter()
                    .find(|attribute| attribute.qname == "meta:name")
                {
                    let custom = format!("custom:{}", string(&raw.value));
                    budget.add_written(custom.len())?;
                    *name = Some(custom);
                }
            }
            Delegate::Statistic(target, local) => {
                for attribute in matches {
                    if attribute.uri == META_NS && attribute.local_name == *local {
                        let value = string(&attribute.value);
                        add_abstract(metadata, *target, java_trim(&value), budget)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn end(&mut self, metadata: &mut Metadata, budget: &mut MetaBudget) -> Step {
        if !matches!(self.matching.end(), Passed::End) {
            return Ok(());
        }
        let value = string(&self.buffer);
        budget.release_buffered(self.buffer.len());
        self.buffer.clear();
        match &self.delegate {
            Delegate::Meta(property) if !value.is_empty() => {
                add_joined(metadata, property, &value, budget)?;
            }
            Delegate::UserDefined(Some(name)) if !name.is_empty() && !value.is_empty() => {
                add_joined_name(metadata, name, &value, budget)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> usize {
        if self.matching.text() && !matches!(self.delegate, Delegate::Statistic(..)) {
            self.buffer.extend_from_slice(units);
            units.len()
        } else {
            0
        }
    }
}

/// The state of `getContentHandler`'s handlers, behind
/// `NSNormalizerContentHandler`; each event takes the `Metadata` they
/// write.
pub(crate) struct MetaState {
    dublin_core: Vec<ElementHandler>,
    /// `dc:date` and `dc:subject`, which follow `meta:creation-date`.
    dated: [ElementHandler; 2],
    branches: Vec<Branch>,
    depth: usize,
    budget: MetaBudget,
}

impl MetaState {
    /// Fresh handlers.
    pub(crate) fn new() -> Self {
        let meta = |element: &'static str, property: Property| {
            Branch::new(
                matcher::composite(
                    matcher::element(META_NS, element),
                    matcher::element_text(META_NS, element),
                ),
                Delegate::Meta(property),
            )
        };
        let mut branches = vec![meta("creation-date", CREATED)];
        branches.extend(
            METAS
                .iter()
                .map(|&(element, property)| meta(element, property)),
        );
        branches.push(Branch::new(
            matcher::composite(
                matcher::element_attribute(META_NS, "user-defined", "name"),
                matcher::element_text(META_NS, "user-defined"),
            ),
            Delegate::UserDefined(None),
        ));
        branches.extend(STATISTICS.iter().map(|&(target, attribute)| {
            Branch::new(
                matcher::element_attribute(META_NS, "document-statistic", attribute),
                Delegate::Statistic(target, attribute),
            )
        }));
        Self {
            dublin_core: DUBLIN_CORE
                .iter()
                .map(|&(element, property)| ElementHandler::new(element, property))
                .collect(),
            dated: [
                ElementHandler::new("date", MODIFIED),
                ElementHandler::new("subject", SUBJECT),
            ],
            branches,
            depth: 0,
            budget: MetaBudget::default(),
        }
    }

    /// The handlers in `TeeContentHandler` order: the Dublin Core ones,
    /// `meta:creation-date`, `dc:date`, `dc:subject`, then the rest.
    fn each(
        &mut self,
        metadata: &mut Metadata,
        mut element: impl FnMut(&mut ElementHandler, &mut Metadata, &mut MetaBudget) -> Step,
        mut branch: impl FnMut(&mut Branch, &mut Metadata, &mut MetaBudget) -> Step,
    ) -> Step {
        for handler in &mut self.dublin_core {
            element(handler, metadata, &mut self.budget)?;
        }
        branch(&mut self.branches[0], metadata, &mut self.budget)?;
        for handler in &mut self.dated {
            element(handler, metadata, &mut self.budget)?;
        }
        for handler in &mut self.branches[1..] {
            branch(handler, metadata, &mut self.budget)?;
        }
        Ok(())
    }

    /// `startElement`.
    pub(crate) fn start(
        &mut self,
        metadata: &mut Metadata,
        uri: &str,
        local_name: &str,
        attributes: &[Attribute],
    ) -> Step {
        if self.depth >= MAX_META_DEPTH {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "ODF metadata nesting depth exceeds limit",
            ));
        }
        self.depth += 1;
        let uri = super::body::map_old_ns(uri);
        self.each(
            metadata,
            |handler, _, _| {
                handler.start(&uri, local_name);
                Ok(())
            },
            |branch, metadata, budget| branch.start(metadata, &uri, local_name, attributes, budget),
        )
    }

    /// `endElement`.
    pub(crate) fn end(&mut self, metadata: &mut Metadata, uri: &str, local_name: &str) -> Step {
        self.depth = self.depth.saturating_sub(1);
        let uri = super::body::map_old_ns(uri);
        self.each(
            metadata,
            |handler, metadata, budget| handler.end(metadata, &uri, local_name, budget),
            Branch::end,
        )
    }

    /// Unwinds the `meta` element frame skipped by
    /// `FlatOpenDocumentParserHandler` when `</meta>` switches back to
    /// the default handler before `endElement`.
    pub(crate) fn leave_meta(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        for branch in &mut self.branches {
            branch.matching.pop();
        }
    }

    /// `characters`.
    pub(crate) fn characters(&mut self, units: &[u16]) -> Step {
        let mut added = 0_usize;
        for handler in self.dublin_core.iter_mut().chain(self.dated.iter_mut()) {
            added += handler.characters(units);
        }
        for branch in &mut self.branches {
            added += branch.characters(units);
        }
        self.budget.add_buffered(added)
    }

    /// `ignorableWhitespace`: `ElementMetadataHandler` takes it as
    /// characters; the `MatchingContentHandler` delegates ignore it.
    pub(crate) fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        let mut added = 0_usize;
        for handler in self.dublin_core.iter_mut().chain(self.dated.iter_mut()) {
            added += handler.characters(units);
        }
        self.budget.add_buffered(added)
    }
}

/// [`MetaState`] over its `Metadata`, as a SAX handler.
pub(crate) struct MetaHandler<'m> {
    metadata: &'m mut Metadata,
    state: MetaState,
}

impl<'m> MetaHandler<'m> {
    /// Handlers writing to `metadata`.
    pub(crate) fn new(metadata: &'m mut Metadata) -> Self {
        Self {
            metadata,
            state: MetaState::new(),
        }
    }
}

impl ContentHandler for MetaHandler<'_> {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _qname: &str,
        attributes: &[Attribute],
    ) -> Step {
        self.state.start(self.metadata, uri, local_name, attributes)
    }

    fn end_element(&mut self, uri: &str, local_name: &str, _qname: &str) -> Step {
        self.state.end(self.metadata, uri, local_name)
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.state.characters(units)
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.state.ignorable_whitespace(units)
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use crate::java_charset::JdkCharsets;
    use crate::tika::test_fixtures::stored_zip;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    #[test]
    fn deeply_nested_elements_in_meta_xml_halt_with_heap_undecidable() {
        let mut meta = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
        );
        for i in 0..120 {
            let _ = write!(meta, "<meta:keyword k=\"{i}\">");
        }
        meta.push_str("deep");
        for _ in 0..120 {
            meta.push_str("</meta:keyword>");
        }
        meta.push_str("</office:meta></office:document-meta>");

        let content = stored_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("meta.xml", meta.as_bytes()),
        ]);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = crate::tika::odf::parse_odf(
            &content,
            "application/vnd.oasis.opendocument.text",
            &mut metadata,
            options,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn many_keywords_and_user_defined_append_in_linear_time() {
        let mut meta = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
        );
        for i in 0..10_000 {
            let _ = write!(meta, "<meta:keyword>kw{i}</meta:keyword>");
        }
        for i in 0..10_000 {
            let _ = write!(
                meta,
                "<meta:user-defined meta:name=\"tag\">u{i}</meta:user-defined>"
            );
        }
        meta.push_str("</office:meta></office:document-meta>");

        let content = stored_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("meta.xml", meta.as_bytes()),
        ]);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        crate::tika::odf::parse_odf(
            &content,
            "application/vnd.oasis.opendocument.text",
            &mut metadata,
            options,
        )
        .expect("10k keywords and 10k user-defined should succeed in linear time");

        let dc_subject = metadata.get("dc:subject").expect("dc:subject");
        let keywords = metadata.get("Keywords").expect("Keywords");
        assert_eq!(dc_subject, keywords);
        assert!(dc_subject.starts_with("kw0, kw1, "));
        assert!(dc_subject.ends_with(", kw9998, kw9999"));

        let custom = metadata.get("custom:tag").expect("custom:tag");
        assert!(custom.starts_with("u0, u1, "));
        assert!(custom.ends_with(", u9998, u9999"));
    }

    #[test]
    fn metadata_over_max_meta_bytes_halts_with_heap_undecidable() {
        let mut meta = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
        );
        let chunk = "a".repeat(1_024);
        for _ in 0..9_000 {
            let _ = write!(meta, "<meta:keyword>{chunk}</meta:keyword>");
        }
        meta.push_str("</office:meta></office:document-meta>");

        let content = stored_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("meta.xml", meta.as_bytes()),
        ]);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = crate::tika::odf::parse_odf(
            &content,
            "application/vnd.oasis.opendocument.text",
            &mut metadata,
            options,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn many_dc_creators_and_abstract_values_deduplicate_in_linear_time() {
        let mut meta = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
<office:meta>"#,
        );
        let count = 50_000_usize;
        for i in 0..count {
            let _ = write!(meta, "<dc:creator>a{i}</dc:creator>");
        }
        for i in 0..count {
            let _ = write!(meta, "<dc:creator>a{i}</dc:creator>");
        }
        meta.push_str("</office:meta></office:document-meta>");

        let content = stored_zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("meta.xml", meta.as_bytes()),
        ]);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        crate::tika::odf::parse_odf(
            &content,
            "application/vnd.oasis.opendocument.text",
            &mut metadata,
            options,
        )
        .expect("100k dc:creator values should deduplicate in linear time");

        let primary = metadata.values("dc:creator");
        assert_eq!(primary.len(), count);
        for secondary in ["meta:author", "creator", "Author"] {
            assert_eq!(metadata.values(secondary), primary, "{secondary}");
        }

        let mut abstract_meta = Metadata::new();
        let mut budget = super::MetaBudget::default();
        for i in 0..count {
            super::add_abstract(
                &mut abstract_meta,
                super::Target::Name("nbPage"),
                &format!("p{i}"),
                &mut budget,
            )
            .expect("unique add_abstract");
        }
        for i in 0..count {
            super::add_abstract(
                &mut abstract_meta,
                super::Target::Name("nbPage"),
                &format!("p{i}"),
                &mut budget,
            )
            .expect("duplicate add_abstract");
        }
        assert_eq!(abstract_meta.values("nbPage").len(), count);
    }
}
