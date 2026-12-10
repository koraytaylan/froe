//! Tika 1.28.5's `ImageParser` (`org.apache.tika.parser.image`) as the image
//! runs it for `image/x-jbig2`, the one type of `ImageParser` the image's
//! Tika does not hand to the configuration's `EmptyParser`.
//!
//! `ImageParser.parse` asks `ImageIO.getImageReadersByMIMEType` for a reader
//! of the `Content-Type`. The image's JDK 21.0.10 registers only its own
//! `ImageReaderSpi`s (BMP, GIF, JPEG, PNG, TIFF, WBMP — no bundle or jar in
//! the image adds a `META-INF/services/javax.imageio.spi.ImageReaderSpi`),
//! and none of them claims `image/x-jbig2`, so no reader runs and the bytes
//! are never read. The `setIfPresent` translations then copy whichever of
//! the `ImageIO` names the metadata already holds — Oak's `Metadata` is
//! shared by the values of one property, so an earlier value's parse (an
//! FLV script tag's keys, say) can have set them — and the parser writes an
//! empty XHTML document: the head alone, one newline per metadata value.

use super::metadata::{Metadata, Property};
use super::sink::{Document, Step};
use super::{ExtractionError, Options};

/// `ImageParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.image.ImageParser";

/// `TikaCoreProperties.COMMENTS`.
const COMMENTS: Property = Property::composite(
    Property::bag("w:comments"),
    &[Property::bag("comment"), Property::bag("Comments")],
);

/// `TIFF.BITS_PER_SAMPLE`.
const BITS_PER_SAMPLE: Property = Property::bag("tiff:BitsPerSample");

/// The `ImageIO` names `ImageParser.setIfPresent` translates, in order.
const TRANSLATED: [(&str, Property); 3] = [
    ("CommentExtensions CommentExtension", COMMENTS),
    ("markerSequence com", COMMENTS),
    ("Data BitsPerSample", BITS_PER_SAMPLE),
];

/// The text the image's Tika writes for a binary parsed as `media_type`
/// (`image/x-jbig2`), with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] for an empty binary, which Tika rejects
/// before any parser runs.
pub fn parse_jbig2(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(_content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    // `getImageReadersByMIMEType` finds no reader for the type; the
    // translations run over the metadata as the caller passed it.
    for (name, property) in &TRANSLATED {
        if let Some(value) = document.metadata.get(name) {
            // `setIfPresent(Metadata, String, Property)`: one trailing space
            // goes (`substring(0, lastIndexOf(' '))`).
            let value = value.strip_suffix(' ').unwrap_or(value).to_owned();
            document.metadata.set(property, &value);
        }
    }
    document.end_document()
}

#[cfg(test)]
mod tests {
    use super::super::metadata::Metadata;
    use super::super::sink::Document;
    use super::super::{JavaCharsets, Options};

    struct NoCharsets;

    impl JavaCharsets for NoCharsets {
        fn decode(&self, _name: &str, _bytes: &[u8]) -> Option<Vec<u16>> {
            None
        }
    }

    /// A name and its values, owned.
    type Values = (String, Vec<String>);

    /// The text and the comment and sample names' values after a parse
    /// over a `Metadata` holding `values` (added in order).
    fn run(values: &[(&str, &str)]) -> (String, Vec<Values>) {
        let mut metadata = Metadata::new();
        metadata.set_name("Content-Type", "image/x-jbig2");
        for (name, value) in values {
            metadata.add_name(name, value);
        }
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut document = Document::new(&mut metadata, None);
        let outcome = super::parse(b"JB2", &mut document, options);
        let text = document
            .finish(outcome)
            .expect("text")
            .to_rust_string()
            .expect("no unpaired surrogate");
        let names = [
            "Comments",
            "comment",
            "w:comments",
            "tiff:BitsPerSample",
            "Data BitsPerSample",
        ]
        .iter()
        .map(|name| ((*name).to_owned(), metadata.values(name).to_vec()))
        .filter(|(_, values)| !values.is_empty())
        .collect();
        (text, names)
    }

    fn owned(name: &str, values: &[&str]) -> Values {
        (
            name.to_owned(),
            values.iter().map(|value| (*value).to_owned()).collect(),
        )
    }

    /// Values an earlier parse left under the `ImageIO` names are copied
    /// as the image's `ImageParser` copies them (the image's outputs for
    /// `ImageParser.parse` over a `Metadata` holding these values).
    #[test]
    fn translates_the_imageio_names_an_earlier_parse_left() {
        let (text, names) = run(&[
            ("Data BitsPerSample", "8 8 "),
            ("markerSequence com", "one"),
            ("markerSequence com", "two"),
            ("CommentExtensions CommentExtension", "c1 "),
        ]);
        assert_eq!(text, "\n".repeat(13));
        assert_eq!(
            names,
            [
                owned("Comments", &["one"]),
                owned("comment", &["one"]),
                owned("w:comments", &["one"]),
                owned("tiff:BitsPerSample", &["8 8"]),
                owned("Data BitsPerSample", &["8 8 "]),
            ]
        );
        let (text, names) = run(&[
            ("Data BitsPerSample", "  "),
            ("CommentExtensions CommentExtension", "x"),
            ("w:comments", "a"),
            ("w:comments", "b"),
        ]);
        assert_eq!(text, "\n".repeat(11));
        assert_eq!(
            names,
            [
                owned("Comments", &["x"]),
                owned("comment", &["x"]),
                owned("w:comments", &["x"]),
                owned("tiff:BitsPerSample", &[" "]),
                owned("Data BitsPerSample", &["  "]),
            ]
        );
    }
}
