//! `RTFEmbObjHandler`: pictures (`\pict`) and OLE objects (`\objdata`).
//!
//! The handler collects a picture's or object's bytes — hex digits, or a
//! `\bin` run — and its shape properties (`\sp{\sn ..}{\sv ..}`, as
//! `rtf_pict:` metadata), and when its group ends hands them to
//! `extractObj`: an embedded parse through `ParsingEmbeddedDocumentExtractor`
//! without the `package-entry` wrapper, into
//! `EmbeddedContentHandler(handler)`, so only the embedded document's body
//! reaches the output ([`registry::parse_embedded_body`]).
//!
//! A picture with a non-empty `wzDescription` is named after it, so it is
//! not detected: Oak's `AutoDetectParser` (a `TypeDetector`) sees no
//! `Content-Type` and hands it to `EmptyParser`, which writes no body. A
//! picture without one is typed by the image's default detector
//! ([`detect`]), whose answer becomes its `Content-Type` and so chooses
//! its parser. An empty picture throws `ZeroByteFileException`, which the
//! extractor swallows.
//!
//! An object never gets that far in the image: completing one constructs
//! `RTFObjDataParser`, which links against Apache POI, absent from the
//! image, so the parse dies with `NoClassDefFoundError` — a `LinkageError`
//! Oak indexes as `TextExtractionError`.

use super::super::metadata::Metadata;
use super::super::sink::{Halt, Step};
use super::super::{Undecidable, detect, registry};
use super::Extractor;
use super::control::EMBEDDED_MEMORY_LIMIT;
use crate::tika::embedded::RESOURCE_NAME;

/// `RTFMetadata.RTF_PICT_META_PREFIX`.
const PICTURE_PREFIX: &str = "rtf_pict:";
/// `RTFMetadata.THUMBNAIL`.
const THUMBNAIL: &str = "rtf_meta:thumbnail";

/// What the handler is collecting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// `NADA`: neither.
    #[default]
    Nothing,
    /// `PICT`: a picture's data.
    Picture,
    /// `OBJDATA`: an object's data.
    ObjectData,
}

/// `RTFEmbObjHandler`'s state.
#[derive(Debug, Default)]
pub(super) struct Embedded {
    /// `state`.
    state: State,
    /// `os`: the data collected so far.
    bytes: Vec<u8>,
    /// `hi`: the high nibble of a hex pair in progress.
    high_nibble: Option<u8>,
    /// `inObject`.
    in_object: bool,
    /// `sb`: the shape property name or value being read.
    text: Vec<u16>,
    /// `sn`, without the `rtf_pict:` prefix.
    name: Vec<u16>,
    /// `sv`.
    value: Vec<u16>,
    /// The picture's `metadata`: every shape property, in order.
    properties: Vec<(Vec<u16>, Vec<u16>)>,
    /// Cumulative UTF-16 units stored across `properties`.
    property_units: usize,
    /// `thumbCount`.
    thumbnail_count: usize,
    /// `unknownFilenameCount`.
    file_count: usize,
}

/// A completed picture, for `extractObj`.
struct Picture {
    /// The data.
    bytes: Vec<u8>,
    /// The picture's `Metadata`.
    metadata: Metadata,
    /// Whether the picture was named after its `wzDescription`.
    named: bool,
    /// `inObject` when the picture completed.
    in_object: bool,
}

impl Embedded {
    /// `startPict`.
    pub(super) fn start_picture(&mut self) {
        self.state = State::Picture;
        self.properties.clear();
        self.property_units = 0;
    }

    /// `startObjData`.
    pub(super) fn start_object_data(&mut self) {
        self.state = State::ObjectData;
        self.properties.clear();
        self.property_units = 0;
    }

    /// `startSN` (the `rtf_pict:` prefix is implied) and `startSV`.
    pub(super) fn start_shape_text(&mut self) {
        self.text.clear();
    }

    /// `endSN`.
    pub(super) fn end_shape_name(&mut self) {
        self.name.clone_from(&self.text);
    }

    /// `endSV`.
    pub(super) fn end_shape_value(&mut self) {
        self.value.clone_from(&self.text);
    }

    /// `endSP`: `metadata.add(sn, sv)`.
    pub(super) fn end_shape_property(&mut self) -> Step {
        let next = self
            .property_units
            .saturating_add(self.name.len())
            .saturating_add(self.value.len());
        if next > EMBEDDED_MEMORY_LIMIT {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "RTF shape properties exceed embedded memory limit",
            ));
        }
        self.property_units = next;
        self.properties
            .push((self.name.clone(), self.value.clone()));
        Ok(())
    }

    /// `writeMetadataChar`.
    pub(super) fn write_metadata_char(&mut self, unit: u16) {
        self.text.push(unit);
    }

    /// `setInObject`.
    pub(super) fn set_in_object(&mut self, in_object: bool) {
        self.in_object = in_object;
    }

    /// `writeHexChar`: hex digits pair into bytes, anything else is
    /// ignored.
    pub(super) fn write_hex_char(&mut self, byte: i32) {
        let Some(value) = super::hex_value(byte) else {
            return;
        };
        match self.high_nibble.take() {
            None => self.high_nibble = Some(value),
            Some(high) => self.bytes.push(high * 16 + value),
        }
    }

    /// `writeBytes`: a `\bin` run.
    pub(super) fn write_bytes(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// `handleCompletedObject` up to `extractObj`, then `reset`: the
    /// picture to extract, if any.
    fn complete(&mut self) -> Step<Option<Picture>> {
        let picture = match self.state {
            State::Nothing => None,
            // `new RTFObjDataParser(...)`: the class links against POI,
            // which the image lacks, so it throws `NoClassDefFoundError`
            // (for POI's `Ole10NativeException`, as the image reports for
            // every object), a `LinkageError` nothing in Tika catches.
            State::ObjectData => {
                return Err(Halt::failed(
                    "java.lang.NoClassDefFoundError: \
                     org/apache/poi/poifs/filesystem/Ole10NativeException",
                ));
            }
            State::Picture => Some(self.picture()),
        };
        self.reset();
        Ok(picture)
    }

    /// `reset`: the object's state, but not `inObject` or the count of
    /// unnamed objects.
    pub(super) fn reset(&mut self) {
        self.state = State::Nothing;
        self.bytes.clear();
        self.high_nibble = None;
        self.properties.clear();
        self.property_units = 0;
        self.name.clear();
        self.value.clear();
        self.text.clear();
    }

    /// The picture's bytes and `Metadata` as `handleCompletedObject` hands
    /// them to `extractObj`.
    fn picture(&mut self) -> Picture {
        let mut metadata = Metadata::new();
        for (name, value) in &self.properties {
            let name = format!("{PICTURE_PREFIX}{}", String::from_utf16_lossy(name));
            metadata.add_name(&name, &String::from_utf16_lossy(value));
        }
        // `metadata.get` answers the first value.
        let description = self
            .properties
            .iter()
            .find(|(name, _)| name.iter().copied().eq("wzDescription".encode_utf16()))
            .map(|(_, value)| String::from_utf16_lossy(value))
            .filter(|path| !path.is_empty());
        let named = description.is_some();
        if let Some(path) = description {
            metadata.set_name("embeddedRelationshipId", &path);
            // `FilenameUtils.getName`.
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            metadata.set_name(RESOURCE_NAME, name);
            metadata.set_name("tika:origResourceName", &path);
        }
        metadata.set_name(THUMBNAIL, if self.in_object { "true" } else { "false" });
        Picture {
            bytes: std::mem::take(&mut self.bytes),
            metadata,
            named,
            in_object: self.in_object,
        }
    }

    /// The name `extractObj` gives a nameless picture.
    fn next_name(&mut self, in_object: bool, extension: &str) -> String {
        if in_object {
            self.thumbnail_count += 1;
            format!("thumbnail_{}{extension}", self.thumbnail_count - 1)
        } else {
            self.file_count += 1;
            format!("file_{}{extension}", self.file_count - 1)
        }
    }
}

impl Extractor<'_, '_, '_> {
    /// The embedded part of `processGroupEnd`.
    pub(super) fn end_embedded_group(&mut self) -> Step {
        let completes = if self.group.object_data {
            true
        } else if self.group.picture_depth > 0 {
            if self.group.shape_name {
                self.embedded.end_shape_name();
            } else if self.group.shape_value {
                self.embedded.end_shape_value();
            } else if self.group.shape_property {
                self.embedded.end_shape_property()?;
            }
            !self.group.shape_name
                && !self.group.shape_value
                && !self.group.shape_property
                && self.group.picture_depth == 1
        } else {
            false
        };
        if !completes {
            return Ok(());
        }
        match self.embedded.complete()? {
            Some(picture) => self.extract_picture(picture),
            None => Ok(()),
        }
    }

    /// `extractObj` for a picture: `Content-Length`, the detected type and
    /// a name for a nameless one, then the embedded parse.
    fn extract_picture(&mut self, picture: Picture) -> Step {
        let Picture {
            bytes,
            mut metadata,
            named,
            in_object,
        } = picture;
        metadata.set_name("Content-Length", &bytes.len().to_string());
        if !named {
            // `EmbeddedDocumentUtil.getExtension`: the default detector,
            // `forName` and `Content-Type` set to the registered type.
            let media_type = detect::detect(&bytes, self.options.charsets).map_err(Halt::Error)?;
            let name = self
                .embedded
                .next_name(in_object, detect::extension(&media_type));
            metadata.set_name("Content-Type", &media_type);
            metadata.set_name(RESOURCE_NAME, &name);
            if in_object {
                metadata.set_name(THUMBNAIL, "true");
            }
        }
        registry::parse_embedded_body(self.document, &bytes, &mut metadata, self.options)
    }
}

#[cfg(test)]
mod tests {
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable, parse};

    #[test]
    fn repeated_empty_shape_properties_after_large_sn_sv_halt_with_undecidable_heap() {
        let mut rtf = Vec::new();
        rtf.extend_from_slice(b"{\\rtf1{\\pict{\\sp{\\sn ");
        rtf.extend(std::iter::repeat_n(b'a', 25_000));
        rtf.extend_from_slice(b"}{\\sv ");
        rtf.extend(std::iter::repeat_n(b'b', 25_000));
        rtf.extend_from_slice(b"}}");
        for _ in 0..10_000 {
            rtf.extend_from_slice(b"{\\sp}");
        }
        rtf.extend_from_slice(b"}}");

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse(&rtf, "application/rtf", &mut metadata, options).unwrap_err();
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
}
