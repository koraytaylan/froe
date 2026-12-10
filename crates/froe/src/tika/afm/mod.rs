//! Tika 1.28.5's `font.AdobeFontMetricParser` over fontbox 2.0.35's
//! `AFMParser`: an AFM file's names and numbers as metadata, its comments
//! as text.
//!
//! The parser takes the first comment matching `.*Creation\sDate.*` out of
//! the list as `Creation-Date` (the text after its first colon and one
//! more character), sets `Content-Type` and the title (the `FullName`,
//! removed when there is none), *adds* `AvgCharacterWidth`, `DocVersion`,
//! the names that are present and `FontUnderlineThickness`, and writes the
//! remaining comments under an `h1` "Comments" in a `div`, one `p` each.

mod fontbox;

use super::javanum::float_to_string;
use super::metadata::{Metadata, Property, TITLE};
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, Undecidable};
use fontbox::{Failure, Input, JavaString};

/// The text the image's Tika writes for an AFM file: `content` parsed as
/// `media_type` (`application/x-font-adobe-metric`) by
/// `AdobeFontMetricParser`, as [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_afm(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.font.AdobeFontMetricParser",
        parse,
    )
}

/// `Metadata.CREATION_DATE`.
const CREATION_DATE: Property = Property::text("Creation-Date");

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    let mut input = Input::new(content);
    let parsed = fontbox::parse(&mut input);
    document.bytes_read = input.position() as u64;
    if input.asked_past() {
        document.input.past_end.set(true);
    }
    let metrics = parsed.map_err(|failure| match failure {
        Failure::Thrown(message) => Halt::failed(format!("AFMParser: {message}")),
        Failure::ArrayLimit => {
            Halt::failed("java.lang.OutOfMemoryError: Requested array size exceeds VM limit")
        }
        Failure::Heap(bytes) => Halt::undecidable(
            Undecidable::Heap,
            format!("AFMParser: StartCharMetrics allocates an array of {bytes} bytes"),
        ),
    })?;
    let mut comments = metrics.comments.clone();
    // `extractCreationDate`.
    if let Some(index) = comments
        .iter()
        .position(|comment| is_creation_date(comment))
    {
        let comment = comments.remove(index);
        let colon = comment
            .iter()
            .position(|&unit| unit == u16::from(b':'))
            .map_or(-1, usize::cast_signed);
        let Some(date) = usize::try_from(colon + 2)
            .ok()
            .and_then(|start| comment.get(start..))
        else {
            return Err(Halt::failed(
                "StringIndexOutOfBoundsException in extractCreationDate",
            ));
        };
        document.metadata.set(&CREATION_DATE, &string(date));
    }
    let metadata = &mut *document.metadata;
    metadata.set_name("Content-Type", "application/x-font-adobe-metric");
    if let Some(name) = &metrics.full_name {
        metadata.set(&TITLE, &string(name));
    } else {
        // `set(TITLE, null)` removes the title.
        metadata.remove("dc:title");
        metadata.remove("title");
    }
    let float = |value: f32| {
        float_to_string(value)
            .encode_utf16()
            .collect::<JavaString>()
    };
    let added: [(&str, Option<JavaString>); 9] = [
        (
            "AvgCharacterWidth",
            Some(float(metrics.average_character_width())),
        ),
        ("DocVersion", Some(float(metrics.afm_version))),
        ("FontName", metrics.font_name.clone()),
        ("FontFullName", metrics.full_name.clone()),
        ("FontFamilyName", metrics.family_name.clone()),
        ("FontVersion", metrics.font_version.clone()),
        ("FontWeight", metrics.weight.clone()),
        ("FontNotice", metrics.notice.clone()),
        (
            "FontUnderlineThickness",
            Some(float(metrics.underline_thickness)),
        ),
    ];
    for (name, value) in added {
        if let Some(value) = value {
            metadata.add_name(name, &string(&value));
        }
    }
    if !comments.is_empty() {
        element(
            document,
            "h1",
            &"Comments".encode_utf16().collect::<Vec<_>>(),
        )?;
        document.start_with_class("div", Some("comments"))?;
        for comment in &comments {
            element(document, "p", comment)?;
        }
        document.end("div")?;
    }
    document.end_document()
}

/// `XHTMLContentHandler.element`: nothing for an empty value.
fn element(document: &mut Document<'_>, name: &str, value: &[u16]) -> Step {
    if value.is_empty() {
        return Ok(());
    }
    document.start(name)?;
    document.characters(value)?;
    document.end(name)
}

/// `value.matches(".*Creation\\sDate.*")`: "Creation", one of space, tab,
/// LF, VT, FF and CR, "Date", in a string without a line terminator
/// (`.` matches none of LF, CR, U+0085, U+2028 and U+2029).
fn is_creation_date(value: &[u16]) -> bool {
    if value
        .iter()
        .any(|&unit| matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029))
    {
        return false;
    }
    let prefix: Vec<u16> = "Creation".encode_utf16().collect();
    let suffix: Vec<u16> = "Date".encode_utf16().collect();
    value.windows(13).any(|window| {
        window[..8] == prefix[..]
            && matches!(window[8], 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
            && window[9..] == suffix[..]
    })
}

/// A Java string as metadata keeps it.
fn string(value: &[u16]) -> String {
    String::from_utf16_lossy(value)
}
