//! `tika::parse` outside any one parser: the dispatch, the parsers that
//! write nothing or fail outright in the image, and the refusals. The probe
//! corpus (`tests/fixtures/tika/probe.pack.zip`, see the README) holds one input per
//! leaf parser with the image's result.

#[path = "tika_vectors/corpus.rs"]
mod tika_corpus;
mod tika_vectors;

use froe::tika::{self, ExtractionError, Metadata, Options};
use tika_corpus::judge;
use tika_vectors::{Corpus, TableCharsets, Verdict};

#[test]
fn probe_vectors_match_the_images_tika() {
    let charsets = TableCharsets::load();
    let mut agreed = Vec::new();
    let mut differing = Vec::new();
    let corpus = Corpus::load("probe");
    for input in corpus.inputs("bin") {
        let media_type = corpus.sibling_text(input, "type").expect("a .type file");
        let expected = corpus.expected(input);
        for limit in [None, Some(0), Some(expected.units.len() / 2)] {
            match judge(&corpus, input, &media_type, &expected, limit, &charsets) {
                Verdict::Agrees => {}
                Verdict::Refused(_) => break,
                Verdict::Differs(detail) => {
                    differing.push(format!("probe/{input} limit {limit:?}: {detail}"));
                    break;
                }
            }
            if limit.is_none() {
                agreed.push(media_type.clone());
            }
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    // Every input but the four `TextAndCSVParser` ones and the ANPA
    // message whose format an earlier parse decides: EmptyParser,
    // GDALParser, GeoParser, RTFParser, PDFParser, the parsers that cannot
    // link and every ported leaf parser.
    for media_type in [
        "application/gzip",
        "application/aaigrid",
        "application/geotopic",
        "application/rtf",
        "application/pdf",
        "application/x-coredump",
        "image/webp",
        "application/x-netcdf",
        "application/xml",
        "image/svg+xml",
        "application/vnd.oasis.opendocument.text",
        "application/vnd.oasis.opendocument.chart",
        "application/vnd.oasis.opendocument.flat.text",
        "application/vnd.oasis.opendocument.flat.presentation",
        "application/mbox",
        "application/x-fictionbook+xml",
        "application/x-xliff+xml",
        "application/x-xliff+zip",
        "application/x-font-adobe-metric",
        "application/x-font-ttf",
        "application/dif+xml",
        "application/vnd.ms-wordml",
        "application/vnd.ms-spreadsheetml",
        "application/applefile",
        "application/chm",
        "application/java-vm",
        "application/onenote; format=one",
        "application/vnd.adobe.indesign-idml-package",
        "application/vnd.mif",
        "application/vnd.wordperfect; version=5.0",
        "application/x-dbf",
        "application/x-isatab",
        "application/x-midi",
        "application/x-ms-owner",
        "audio/basic",
        "audio/mpeg",
        "image/x-jbig2",
        "text/vnd.iptc.anpa",
        "video/x-flv",
    ] {
        assert!(
            agreed.iter().any(|found| found == media_type),
            "{media_type}: {agreed:?}"
        );
    }
    assert_eq!(agreed.len(), 57, "{agreed:?}");
}

fn run(content: &[u8], media_type: &str) -> Result<String, ExtractionError> {
    let mut metadata = Metadata::new();
    let charsets = TableCharsets::load();
    let options = Options {
        write_limit: None,
        charsets: &charsets,
    };
    tika::parse(content, media_type, &mut metadata, options)
}

#[test]
fn an_empty_binary_fails_before_any_parser() {
    let result = run(b"", "application/rtf");
    assert!(matches!(result, Err(ExtractionError::Failed { .. })));
}

#[test]
fn unported_and_unknown_types_are_refused() {
    for media_type in ["text/plain", "application/x-unknown"] {
        let result = run(b"hello garbage\n", media_type);
        assert!(
            matches!(result, Err(ExtractionError::Unsupported { .. })),
            "{media_type}: {result:?}"
        );
    }
}

#[test]
fn a_pdf_without_a_header_fails_as_pdfbox_does() {
    let result = run(b"hello garbage\n", "application/pdf");
    assert!(
        matches!(result, Err(ExtractionError::Failed { .. })),
        "{result:?}"
    );
}
