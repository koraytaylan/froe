//! `RTFParser` cases the corpus does not hold, against the image's outputs
//! (`RTFParser.parse` from a `ByteArrayInputStream`, with `Content-Type`
//! and the four `X-Parsed-By` values the dispatch adds as the metadata).

use crate::java_charset::JdkCharsets;
use crate::tika::Options;
use crate::tika::metadata::Metadata;

/// The text of `content` and the `embedded_stream_exception` values.
fn parse(content: &[u8]) -> (String, Vec<String>) {
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let text = crate::tika::parse(content, "application/rtf", &mut metadata, options)
        .expect("the image parses every case")
        .to_rust_string()
        .expect("no unpaired surrogate");
    let exceptions = metadata
        .values("X-TIKA:EXCEPTION:embedded_stream_exception")
        .to_vec();
    (text, exceptions)
}

/// A picture's `\bin` past `EMB_OBJ_MAX_BYTES` (`TikaMemoryLimitException`,
/// nothing read) or running past the end (`IOUtils.readFully`'s
/// `EOFException`, everything read) is recorded in the metadata and the
/// parse goes on.
#[test]
fn a_failing_picture_bin_is_recorded_and_the_parse_goes_on() {
    let head = "\n".repeat(9);
    let memory = "org.apache.tika.exception.TikaMemoryLimitException";
    let end = "java.io.EOFException";
    let cases: [(&[u8], &str, &[&str]); 5] = [
        (
            b"{\\rtf1\\ansi\\pard before {\\pict\\pngblip\\bin30000000 hidden words} after}",
            "before  after\n",
            &[memory],
        ),
        (
            b"{\\rtf1\\ansi\\pard before {\\pict\\pngblip\\bin20971520 abc",
            "before \n",
            &[end],
        ),
        (
            b"{\\rtf1\\ansi\\pard before {\\pict\\pngblip\\bin10 ab",
            "before \n",
            &[end],
        ),
        (
            b"{\\rtf1\\ansi\\pard one {\\pict\\pngblip\\bin20971521 two} three \
              {\\pict\\pngblip\\bin3 xyz} four}",
            "one  three  four\n",
            &[memory],
        ),
        (
            b"{\\rtf1\\ansi\\pard one {\\pict\\pngblip\\bin3 xyz} four}",
            "one  four\n",
            &[],
        ),
    ];
    for (content, body, exceptions) in cases {
        let (text, found) = parse(content);
        assert_eq!(text, format!("{head}{body}"));
        let found: Vec<bool> = found
            .iter()
            .map(|value| exceptions.iter().any(|name| value.starts_with(name)))
            .collect();
        assert_eq!(found, vec![true; exceptions.len()]);
    }
}
