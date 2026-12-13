//! Regression tests for Tika parser hardening limits.

use froe::java_charset::JdkCharsets;
use froe::tika::{ExtractionError, Metadata, Options, Undecidable, parse};

#[test]
fn deeply_nested_rtf_pict_hits_embedded_depth_limit() {
    let mut payload = b"{\\rtf1 hi}".to_vec();
    for _ in 0..105 {
        let mut outer = format!("{{\\rtf1{{\\pict\\bin{} ", payload.len()).into_bytes();
        outer.extend_from_slice(&payload);
        outer.extend_from_slice(b"}}");
        payload = outer;
    }

    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = parse(&payload, "application/rtf", &mut metadata, options).unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::StackDepth,
                ..
            }
        ),
        "unexpected error: {err:?}"
    );
}
