//! froe's MIF extraction against the image's Tika `MIFParser`.
//!
//! The corpus (`tests/fixtures/tika/mif.zip`) is `gen_mif_isatab.py`'s
//! output and its `.expected` texts are what Tika 1.28.5 wrote inside the
//! running apache/sling:14 image (`extract.jsp`), from a
//! `ByteArrayInputStream`, whose `available()` answers what remains (so
//! `froe::tika::parse`, which assumes a segment store, is not run over
//! it: the long inputs read differently from a block list). One
//! comparison is refused: a write limit that cuts a surrogate pair, which
//! Oak indexes as a lone surrogate and a Rust `String` cannot hold.
//! `mif-blocklist.zip` holds the long-first-line inputs as Tika parsed them
//! from a stream answering `available()` with 0 (`blocklist.jsp`), as a
//! block-list segment binary does.

mod tika_leaf;

use froe::tika::mif::parse_mif_from;
use froe::tika::oakstream::BlobStream;
use froe::tika::{ExtractionError, JavaString, Metadata, Options};

fn parse_remaining(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<JavaString, ExtractionError> {
    parse_mif_from(
        content,
        media_type,
        metadata,
        options,
        BlobStream::Remaining,
    )
}

fn parse_block_list(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<JavaString, ExtractionError> {
    parse_mif_from(
        content,
        media_type,
        metadata,
        options,
        BlobStream::BlockList,
    )
}

#[test]
fn mif_matches_the_images_tika() {
    tika_leaf::check_corpus("mif", parse_remaining, 1, false);
}

#[test]
fn mif_over_a_block_list_stream_matches_the_images_tika() {
    tika_leaf::check_corpus("mif-blocklist", parse_block_list, 0, false);
}

/// The inputs of `content_type_charset_parameters_decide_as_in_the_image`.
fn charset_parameter_input(name: &str) -> Vec<u8> {
    let body = "<MIFFile 2015> # comment\n<Para \n <ParaLine \n  <String `Gr\u{fc}\u{df}e caf\u{e9}'>\n > # end of ParaLine\n> # end of Para\n";
    match name {
        "m1" => body.as_bytes().to_vec(),
        // windows-1252: every char of the body is one byte, its code point.
        "m2" => body
            .chars()
            .map(|unit| u8::try_from(u32::from(unit)).unwrap())
            .collect(),
        "m3" => [b"\xef\xbb\xbf".as_slice(), body.as_bytes()].concat(),
        "m4" => format!("<MIFFile 2015>{}\n{body}", "x".repeat(9000)).into_bytes(),
        _ => b"<MIFFile 2015>".to_vec(),
    }
}

/// A `Content-Type`, an input of [`charset_parameter_input`], and the text
/// and `Content-Encoding` the image wrote (`None`: the parse failed).
type Case = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
);

/// The image's results (`Probe.java`).
const CASES: &[Case] = &[
    (
        "application/vnd.mif; charset=UTF-8",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "application/vnd.mif; charset=UTF-8",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{fffd}\u{fffd}e caf\u{fffd}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "application/vnd.mif; charset=UTF-8",
        "m3",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    ("application/vnd.mif; charset=UTF-8", "m4", None),
    ("application/vnd.mif; charset=UTF-8", "m5", None),
    (
        "application/vnd.mif; charset=windows-1252",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00c3}\u{00bc}\u{00c3}\u{0178}e caf\u{00c3}\u{00a9}\u{000a}",
            "windows-1252",
        )),
    ),
    (
        "application/vnd.mif; charset=windows-1252",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "windows-1252",
        )),
    ),
    ("application/vnd.mif; charset=windows-1252", "m3", None),
    ("application/vnd.mif; charset=windows-1252", "m4", None),
    ("application/vnd.mif; charset=windows-1252", "m5", None),
    (
        "charset=UTF-8;x; application/vnd.mif",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "charset=UTF-8;x; application/vnd.mif",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{fffd}\u{fffd}e caf\u{fffd}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "charset=UTF-8;x; application/vnd.mif",
        "m3",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    ("charset=UTF-8;x; application/vnd.mif", "m4", None),
    ("charset=UTF-8;x; application/vnd.mif", "m5", None),
    (
        "  CHARSET = cp-1252 ; application/vnd.mif ",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00c3}\u{00bc}\u{00c3}\u{0178}e caf\u{00c3}\u{00a9}\u{000a}",
            "windows-1252",
        )),
    ),
    (
        "  CHARSET = cp-1252 ; application/vnd.mif ",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "windows-1252",
        )),
    ),
    ("  CHARSET = cp-1252 ; application/vnd.mif ", "m3", None),
    ("  CHARSET = cp-1252 ; application/vnd.mif ", "m4", None),
    ("  CHARSET = cp-1252 ; application/vnd.mif ", "m5", None),
    (
        "application/vnd.mif; charset=\"utf8\"",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "application/vnd.mif; charset=\"utf8\"",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{fffd}\u{fffd}e caf\u{fffd}\u{000a}",
            "UTF-8",
        )),
    ),
    (
        "application/vnd.mif; charset=\"utf8\"",
        "m3",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "UTF-8",
        )),
    ),
    ("application/vnd.mif; charset=\"utf8\"", "m4", None),
    ("application/vnd.mif; charset=\"utf8\"", "m5", None),
    ("application/vnd.mif; charset=bogus", "m1", None),
    ("application/vnd.mif; charset=bogus", "m2", None),
    ("application/vnd.mif; charset=bogus", "m3", None),
    ("application/vnd.mif; charset=bogus", "m4", None),
    ("application/vnd.mif; charset=bogus", "m5", None),
    ("application/vnd.mif; charset=none", "m1", None),
    ("application/vnd.mif; charset=none", "m2", None),
    ("application/vnd.mif; charset=none", "m3", None),
    ("application/vnd.mif; charset=none", "m4", None),
    ("application/vnd.mif; charset=none", "m5", None),
    ("application/vnd.mif; charset=iso 8859-1", "m1", None),
    ("application/vnd.mif; charset=iso 8859-1", "m2", None),
    ("application/vnd.mif; charset=iso 8859-1", "m3", None),
    ("application/vnd.mif; charset=iso 8859-1", "m4", None),
    ("application/vnd.mif; charset=iso 8859-1", "m5", None),
    (
        "application/vnd.mif; charset=win1252",
        "m1",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00c3}\u{00bc}\u{00c3}\u{0178}e caf\u{00c3}\u{00a9}\u{000a}",
            "windows-1252",
        )),
    ),
    (
        "application/vnd.mif; charset=win1252",
        "m2",
        Some((
            "\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}\u{000a}Gr\u{00fc}\u{00df}e caf\u{00e9}\u{000a}",
            "windows-1252",
        )),
    ),
    ("application/vnd.mif; charset=win1252", "m3", None),
    ("application/vnd.mif; charset=win1252", "m4", None),
    ("application/vnd.mif; charset=win1252", "m5", None),
];

/// `MIFParser` over inputs without a `<meta charset>`, whose encoding the
/// `Content-Type`'s `charset` parameter decides (`MediaType.parse`, both
/// patterns, then `CharsetUtils.forName`): the texts and
/// `Content-Encoding` values the image wrote ([`CASES`]: `Probe.java`,
/// with the four `X-Parsed-By` values the dispatch adds).
#[test]
fn content_type_charset_parameters_decide_as_in_the_image() {
    for &(content_type, name, expected) in CASES {
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &froe::java_charset::JdkCharsets,
        };
        let content = charset_parameter_input(name);
        let found = parse_remaining(&content, content_type, &mut metadata, options);
        match expected {
            Some((text, encoding)) => {
                assert_eq!(found, Ok(JavaString::from(text)), "{content_type} {name}");
                assert_eq!(metadata.get("Content-Encoding"), Some(encoding));
            }
            None => assert!(
                matches!(found, Err(ExtractionError::Failed { .. })),
                "{content_type} {name}: {found:?}"
            ),
        }
    }
}
