//! The image's default detection: `TikaConfig.getDefaultConfig()
//! .getDetector()` of tika-core 1.28.5 as it runs under `OSGi`, which a
//! container's embedded parse uses to type a document that has no name
//! (`EmbeddedDocumentUtil.getExtension`).
//!
//! In the image that detector is a `DefaultDetector` whose detectors are
//! another `DefaultDetector` (an `OverrideDetector` and `MimeTypes`) and
//! `MimeTypes` again: the container detectors the services file lists
//! (`POIFSContainerDetector`, `ZipContainerDetector`, `BPListDetector`)
//! do not load there. `CompositeDetector.detect` keeps the first answer
//! that specialises `application/octet-stream`; `OverrideDetector` answers
//! octet-stream without its metadata key, so the answer is `MimeTypes`'
//! for a stream with no name and no type hint: magic detection over the
//! first 64 KiB.
//!
//! The magic table is generated from the jar's `tika-mimetypes.xml`
//! ([`table`]); the regular expressions in it are matched by hand
//! ([`regex`]).

mod magic;
mod regex;
mod root;
mod table;
mod text;

use crate::tika::{ExtractionError, JavaCharsets};

/// `MimeTypes.getMinLength`: the prefix `readMagicHeader` reads.
const MINIMUM_LENGTH: usize = 64 * 1024;
/// `MediaType.OCTET_STREAM`.
pub(crate) const OCTET_STREAM: &str = "application/octet-stream";

/// The type the image's default detector gives a nameless, untyped
/// stream of `data` — `MimeType.toString` of the registered type, which
/// is what `EmbeddedDocumentUtil.getExtension` sets as `Content-Type`.
///
/// # Errors
///
/// A decided refusal of the XML root's parse.
pub(crate) fn detect(data: &[u8], charsets: &dyn JavaCharsets) -> Result<String, ExtractionError> {
    let prefix = &data[..data.len().min(MINIMUM_LENGTH)];
    if prefix.is_empty() {
        return Ok(OCTET_STREAM.to_owned());
    }
    let table = table::table();
    // `getMimeType`: the first magic that matches, in sorted order, is
    // the answer (later ones only add to the list after it).
    let mut matched = None;
    for magic in &table.magics {
        if magic.clause.eval(prefix) {
            matched = Some(magic.media_type.as_str());
            break;
        }
    }
    let Some(matched) = matched else {
        return Ok(if text::is_text(prefix) {
            "text/plain"
        } else {
            OCTET_STREAM
        }
        .to_owned());
    };
    if matched != "application/xml" && matched != "text/html" {
        return Ok(matched.to_owned());
    }
    // Generic XML (or HTML): the root element may name a type.
    match root::root_element(prefix, charsets)? {
        Some((namespace, local_name)) => Ok(table
            .roots
            .iter()
            // `RootXML.matches`: an empty namespace or name matches only
            // an empty one, so both must be equal.
            .find(|root| root.namespace == namespace && root.local_name == local_name)
            .map_or(matched, |root| root.media_type.as_str())
            .to_owned()),
        None if matched == "application/xml" => {
            // TIKA-2419: not well-formed, so HTML if an HTML magic
            // matches, plain text otherwise.
            for magic in &table.magics {
                if magic.media_type == "text/html" && magic.clause.eval(prefix) {
                    return Ok("text/html".to_owned());
                }
            }
            Ok("text/plain".to_owned())
        }
        None => Ok(matched.to_owned()),
    }
}

/// `MediaTypeRegistry.getSupertype` of `media_type` (a type's
/// `toString` form), `None` for `application/octet-stream`. Parsers are
/// chosen through `tika::mime`, which also normalizes aliases; this
/// table only checks that both agree.
#[cfg(test)]
pub(crate) fn supertype(media_type: &str) -> Option<String> {
    if let Some(supertype) = table::table().supertypes.get(media_type) {
        return Some(supertype.clone());
    }
    // The implicit rules, for a type the registry does not hold.
    let (base, parameters) = media_type
        .split_once(';')
        .map_or((media_type, false), |(base, _)| (base.trim(), true));
    let (kind, subtype) = base.split_once('/')?;
    Some(
        if parameters {
            base
        } else if subtype.ends_with("+xml") {
            "application/xml"
        } else if subtype.ends_with("+zip") {
            "application/zip"
        } else if kind == "text" && base != "text/plain" {
            "text/plain"
        } else if kind.contains("empty") && base != "application/x-empty" {
            "application/x-empty"
        } else if base != OCTET_STREAM {
            OCTET_STREAM
        } else {
            return None;
        }
        .to_owned(),
    )
}

/// `MimeType.getExtension` of a registered type, empty when it has none.
pub(crate) fn extension(media_type: &str) -> &'static str {
    table::table()
        .extensions
        .get(media_type)
        .map_or("", String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one JDK charset the vectors declare that froe's XML parsing
    /// asks for: ISO-8859-1.
    struct Latin1;

    impl JavaCharsets for Latin1 {
        fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
            (name == "ISO-8859-1").then(|| bytes.iter().map(|byte| u16::from(*byte)).collect())
        }
    }

    /// The vectors `tests/fixtures/tika/detect` holds (in `detect.pack.zip`):
    /// each prefix and the type the image's default detector gave it.
    fn vectors() -> Vec<(Vec<u8>, String)> {
        let packed = crate::tika::test_fixtures::file("detect", "vectors.bin");
        let expected = crate::tika::test_fixtures::text("detect", "expected.txt");
        let mut vectors = Vec::new();
        let mut offset = 0;
        for media_type in expected.lines() {
            let length = u32::from_le_bytes(packed[offset..offset + 4].try_into().expect("length"));
            let length = usize::try_from(length).expect("length");
            offset += 4;
            vectors.push((
                packed[offset..offset + length].to_vec(),
                media_type.to_owned(),
            ));
            offset += length;
        }
        assert_eq!(offset, packed.len());
        vectors
    }

    /// Every vector is typed as the image typed it.
    #[test]
    fn detection_matches_the_images_default_detector() {
        let mut differences = Vec::new();
        let mut refused = Vec::new();
        let vectors = vectors();
        for (index, (data, expected)) in vectors.iter().enumerate() {
            match detect(data, &Latin1) {
                Ok(found) if &found == expected => {}
                Ok(found) => differences.push(format!("{index:05}: {found} != {expected}")),
                Err(reason) => refused.push(format!("{index:05}: {reason:?}")),
            }
        }
        assert!(vectors.len() > 3000);
        assert!(differences.is_empty(), "{differences:#?}");
        assert!(refused.is_empty(), "{refused:#?}");
    }

    /// Registered and implicit supertypes, and extensions.
    #[test]
    fn supertypes_walk_to_octet_stream() {
        assert_eq!(supertype("image/png").as_deref(), Some(OCTET_STREAM));
        assert_eq!(supertype("text/x-unknown").as_deref(), Some("text/plain"));
        assert_eq!(
            supertype("application/a+xml").as_deref(),
            Some("application/xml")
        );
        assert_eq!(supertype(OCTET_STREAM), None);
        assert_eq!(extension("application/pdf"), ".pdf");
    }
}
