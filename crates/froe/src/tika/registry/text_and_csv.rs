//! `csv.TextAndCSVParser`, which the image's Tika picks for `text/plain`,
//! `text/csv` and `text/tsv` and, through their supertypes, for every
//! embedded type it reaches no other parser for (an mbox message's
//! `message/rfc822`, say).
//!
//! What the parser reads is `crate::tika_text`'s exact port
//! ([`tika_text::text_and_csv`]); this writes it into the handler chain:
//! the metadata `updateMetadata` and `handleText` set, then one paragraph
//! with a `characters` call per `read` (so `SafeContentHandler` sees the
//! reader's 4096-char chunks).

use crate::java_charset::stream::Availability;
use crate::tika::oakstream::BlobStream;
use crate::tika::sink::{Document, Halt, Step};
use crate::tika_text::{self, TextAndCsv};

/// `TextAndCSVParser.parse` of `content` over a stream that answers
/// `available()` as `stream` does.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, stream: BlobStream) -> Step {
    let availability = match stream {
        BlobStream::Remaining => Availability::Remaining,
        BlobStream::BlockList => Availability::Zero,
    };
    let content_type = document.metadata.get("Content-Type").map(str::to_owned);
    match tika_text::text_and_csv(content, content_type.as_deref(), availability) {
        TextAndCsv::NoCharset => Err(Halt::failed(
            "TikaException: Failed to detect the character encoding of a document",
        )),
        TextAndCsv::Table {
            content_type,
            encoding,
        } => {
            set_type(document, &content_type, encoding);
            Err(Halt::failed(
                "NoClassDefFoundError: org/apache/commons/csv/CSVFormat",
            ))
        }
        TextAndCsv::Text {
            content_type,
            encoding,
            reads,
        } => {
            set_type(document, &content_type, encoding);
            // The reader has read the whole stream by the time the last
            // read returns; the text never outgrows the bytes a hundredfold.
            document.bytes_read = content.len() as u64;
            document.start("p")?;
            for read in &reads {
                document.characters(read)?;
            }
            document.end("p")?;
            document.end_document()
        }
    }
}

/// `Content-Encoding` and `Content-Type` as the parser leaves them.
fn set_type(document: &mut Document<'_>, content_type: &str, encoding: &str) {
    document.metadata.set_name("Content-Encoding", encoding);
    document.metadata.set_name("Content-Type", content_type);
}

/// Whether the parse of `content` (`Content-Type` `content_type`) throws
/// before it reads past the encoding detectors' prefix: no charset.
pub(crate) fn finds_no_charset(content: &[u8], content_type: Option<&str>) -> bool {
    tika_text::text_and_csv_finds_no_charset(content, content_type)
}
