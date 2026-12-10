//! External entities — a parsed entity in content, a parameter entity, the
//! external subset — as `XMLEntityManager.startEntity` sets them up: the
//! system identifier through `PatternParser`'s resolver or expanded against
//! the declaring entity's, the bytes from the image's file system, the
//! reader sniffed from the first bytes, and the text declaration.

use super::super::super::super::super::error::JavaException;
use super::super::super::super::super::osgi;
use super::decode;
use super::document;
use super::external::{self, ExternalBytes};
use super::input::{EntityKind, EntitySource, ExternalEntity, Scanner};
use super::reads::Model;
use super::setup::{self, Declared};
use super::{Unsupported, XmlError, chars, system_id};

/// The system identifier given to the bundle's `hyphenation.dtd`. In the
/// image it is Felix 7.0.5's resource URL, `bundle://<uuid>_115.0:1/org/…/
/// hyphenation.dtd`: `<uuid>` is `org.osgi.framework.uuid`, which Felix draws
/// at random (`Util.randomUUID`) each time the framework starts. An error
/// reported inside the DTD names it, and is refused.
pub(super) const BUNDLED_DTD: &str = "bundle-resource:hyphenation.dtd";

/// Where the class path carries `hyphenation.dtd`.
const BUNDLED_RESOURCE: &str = "org/apache/lucene/analysis/compound/hyphenation/hyphenation.dtd";

/// `UTF8Reader`'s message for high surrogate bits above 0x10.
fn surrogate_bits(bits: u32) -> String {
    format!("High surrogate bits in UTF-8 sequence must not exceed 0x10 but found 0x{bits:x}.")
}

/// An external entity's declaration: its name (without `%`), what it is,
/// its identifiers and the system identifier its relative one resolves
/// against.
pub(super) struct ExternalReference<'declaration> {
    /// The name, `None` for the external subset.
    pub(super) name: Option<Vec<u16>>,
    /// What it is.
    pub(super) kind: EntityKind,
    /// The public identifier.
    pub(super) public: Option<&'declaration [u16]>,
    /// The system identifier as declared.
    pub(super) system: &'declaration [u16],
    /// The declaring entity's expanded system identifier.
    pub(super) base: &'declaration str,
}

impl Scanner<'_> {
    /// `startEntity` for an external entity: `PatternParser.resolveEntity`
    /// hands back the bundle's `hyphenation.dtd` for its identifiers, as
    /// the resolver sees them expanded (a declared entity's by the DTD
    /// scanner's `expandSystemId(id, base)`); otherwise
    /// `setupCurrentEntity` expands the system identifier by
    /// `expandSystemId(id, base, false)` and opens it. The entity is then
    /// read from its first character.
    pub(super) fn start_external_entity(
        &mut self,
        reference: ExternalReference<'_>,
        what: &str,
    ) -> Result<(), XmlError> {
        let resolved = if reference.kind == EntityKind::Subset {
            system_id::expand_system_id(reference.system, reference.base)?
        } else {
            system_id::expand_declared(reference.system, reference.base)
        };
        let expanded: Vec<u16> = resolved.encode_utf16().collect();
        let (system_id, bytes) = if document::resolves_to_bundled_dtd(reference.public, &expanded) {
            if reference.kind == EntityKind::General {
                return Err(Unsupported(
                        "the bundled hyphenation.dtd read as an external entity in content, whose markup fails naming its bundle URL, which holds the framework's random UUID"
                            .to_owned(),
                    )
                    .into());
            }
            // `getClass().getResource("hyphenation.dtd").toExternalForm()`:
            // the bundle always holds it (the bundle tables are fixed), and
            // without it Java's `null` would throw.
            let bytes = osgi::resource(BUNDLED_RESOURCE).ok_or_else(|| {
                XmlError::Handler(JavaException::new(
                    "java.lang.NullPointerException",
                    "Cannot invoke \"java.net.URL.toExternalForm()\" because the return value of \"java.lang.Class.getResource(String)\" is null",
                ))
            })?;
            let bytes = ExternalBytes {
                bytes: bytes.to_vec(),
                complete: true,
                eager: None,
                file: BUNDLED_DTD.to_owned(),
            };
            (BUNDLED_DTD.to_owned(), bytes)
        } else {
            let location = system_id::expand_system_id(reference.system, reference.base)?;
            let bytes = external::open_external(&location, what)?;
            (location, bytes)
        };
        let entity = self.set_up(reference.name, reference.kind, system_id, &bytes)?;
        self.push_external_entity(entity);
        self.entity_started()
    }

    /// `setupCurrentEntity` without an encoding: the reader the first four
    /// bytes select, and the characters it reads.
    fn set_up(
        &self,
        name: Option<Vec<u16>>,
        kind: EntityKind,
        system_id: String,
        bytes: &ExternalBytes,
    ) -> Result<ExternalEntity, XmlError> {
        // `createReader` reports its fatal error (a UCS-4 byte order it
        // does not support) before the new entity is current: at the
        // referring entity's position.
        let setup =
            setup::setup(&bytes.bytes, None, self.source.charsets).map_err(
                |error| match error {
                    XmlError::Fatal(fatal) => self.fatal(fatal.message),
                    other => other,
                },
            )?;
        let rest = &bytes.bytes[setup.skip.min(bytes.bytes.len())..];
        let declaration = super::declaration_end(rest, &setup.reader);
        let (decoded, truncated) = if bytes.complete {
            (decode::decode(rest, &setup.reader), None)
        } else {
            let eager = bytes.eager.and_then(|failure| {
                let offset = failure.offset.checked_sub(setup.skip)?;
                Some((offset, surrogate_bits(failure.bits)))
            });
            let decoded = decode::decode_carried(rest, &setup.reader, eager);
            let cut = decoded
                .error
                .as_ref()
                .is_none_or(|error| error.byte >= rest.len());
            let refusal = format!(
                "{} past the {} bytes of it the image's data carries",
                bytes.file,
                bytes.bytes.len()
            );
            (decoded, cut.then_some(refusal))
        };
        let model = Model::new(
            rest,
            &decoded,
            &setup.reader,
            setup.plan,
            declaration,
            truncated.is_some(),
        );
        let source = EntitySource {
            bytes: rest.to_vec(),
            starts: decoded.starts.clone(),
            name: setup.name,
        };
        Ok(ExternalEntity {
            name,
            kind,
            system_id,
            decoded,
            source,
            model,
            truncated,
        })
    }

    /// The text declaration an external entity may begin with (the
    /// content scanner's `SCANNER_STATE_TEXT_DECL`, the DTD scanner's
    /// `scanTextDecl`): `<?xml` and a name character begin a processing
    /// instruction instead. The content scanner sets its `fStandalone`
    /// from the declaration, which never has one.
    pub(super) fn scan_text_declaration(&mut self, in_dtd: bool) -> Result<(), XmlError> {
        if !self.skip_string("<?xml")? {
            return Ok(());
        }
        self.markup_depth += 1;
        let qualified = !in_dtd;
        let continues = |unit: u16, xml11: bool| {
            chars::name_length(unit, None, xml11) > 0 && !(qualified && unit == u16::from(b':'))
        };
        if self.peek()?.is_some_and(|unit| continues(unit, self.xml11)) {
            let mut target: Vec<u16> = "xml".encode_utf16().collect();
            while let Some(unit) = self.peek()? {
                if !continues(unit, self.xml11) {
                    break;
                }
                target.push(unit);
                self.advance();
            }
            return self.scan_processing_instruction_data(&target);
        }
        let encoding = self.scan_text_declaration_body()?;
        self.markup_depth -= 1;
        if !in_dtd {
            self.standalone = false;
        }
        match encoding {
            Some(name) => self.switch_entity_encoding(&name),
            None => Ok(()),
        }
    }

    /// `scanXMLDeclOrTextDecl(true)` after `<?xml`: the encoding.
    fn scan_text_declaration_body(&mut self) -> Result<Option<String>, XmlError> {
        let space = |which: &str| {
            format!(
                "White space is required before the {which} pseudo attribute in the text declaration."
            )
        };
        let required = "The encoding declaration is required in the text declaration.";
        let mut done = false;
        let mut version_seen = false;
        let mut encoding = None;
        let mut saw_space = self.skip_spaces()?;
        while self.require()? != u16::from(b'?') {
            let (name, value) = self.scan_pseudo_attribute("text")?;
            let text = String::from_utf16_lossy(&value);
            match name {
                _ if done => return Err(self.fatal("No more pseudo attributes are allowed.")),
                "version" if !version_seen => {
                    if !saw_space {
                        return Err(self.fatal(space("version")));
                    }
                    version_seen = true;
                    if text != "1.0" && text != "1.1" {
                        return Err(self.fatal(format!(
                            "XML version \"{text}\" is not supported, only XML 1.0 is supported."
                        )));
                    }
                    if text == "1.1" && !self.xml11 {
                        return Err(self
                            .fatal("An entity cannot include another entity of a later version."));
                    }
                }
                "encoding" => {
                    if !saw_space {
                        return Err(self.fatal(space("encoding")));
                    }
                    encoding = Some(text);
                    done = true;
                }
                _ => return Err(self.fatal(required)),
            }
            saw_space = self.skip_spaces()?;
        }
        if !done {
            return Err(self.fatal("More pseudo attributes are expected."));
        }
        if !self.skip_char(b'?')? || !self.skip_char(b'>')? {
            return Err(self.expected("The XML declaration must end with \"?>\"."));
        }
        Ok(encoding)
    }

    /// `setEncoding` for the innermost external entity: the rest of it read
    /// with the declared encoding's reader.
    ///
    /// # Panics
    ///
    /// For a partly carried file, which cannot be: none begins with a text
    /// declaration (`super::decode::decode_carried`).
    fn switch_entity_encoding(&mut self, name: &str) -> Result<(), XmlError> {
        let (at, source) = self.entity_source();
        let Some(source) = source else {
            return Ok(());
        };
        let reader = match setup::declared_reader(&source.name, name, self.source.charsets)? {
            Declared::Keep => return Ok(()),
            Declared::Fatal(message) => return Err(self.fatal(message)),
            Declared::Switch(reader) => reader,
        };
        assert!(
            !self.entity_truncated(),
            "a partly carried file begins with no text declaration"
        );
        let byte = source.starts.get(at).copied().unwrap_or(source.bytes.len());
        let bytes = &source.bytes[byte..];
        let rest = decode::decode(bytes, &reader);
        self.switch_reader(&rest, bytes, &reader);
        Ok(())
    }
}
