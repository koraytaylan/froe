//! Outcome replay across buffer boundaries and beyond the edit-line limit.

use std::io::{self, BufReader, Read};

use super::{FormatProblem, MAXIMUM_LINE_BYTES, parse_generated};

#[test]
fn replay_skips_an_oversized_outcome_member_before_or_after_generated() {
    let pin = r#""generated":[{"kind":"user","property":"p","path":"/","value":"reviewer"}]"#;
    for before in [true, false] {
        let (prefix, suffix) = if before {
            (
                r#"{"indexes":[{"text":""#.to_owned(),
                format!(r#""}}],{pin}}}"#),
            )
        } else {
            (
                format!(r#"{{{pin},"indexes":[{{"text":""#),
                r#""}]}"#.to_owned(),
            )
        };
        // The fixture itself is a stream; neither it nor the reader needs
        // to hold the large index entry in memory.
        let input = prefix
            .as_bytes()
            .chain(io::repeat(b'x').take(MAXIMUM_LINE_BYTES as u64 + 1))
            .chain(suffix.as_bytes())
            .chain(&b"\n"[..])
            .chain(br#"{"kind":"user","property":"p","path":"/","value":"next line"}"#.as_slice());
        let values = parse_generated(BufReader::new(input)).unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].value, "reviewer");
        assert_eq!(values[1].value, "next line");
    }
}

#[test]
fn ignored_fields_still_require_well_formed_json() {
    for bad in [
        r#"{"a":0,"\u0061":1}"#,
        r#""\udc00""#,
        r#""\u+041""#,
        r#""\uD800\u1234""#,
        "[1,]",
        "01",
        "2e+",
    ] {
        let input = format!("\n{{\"generated\":[],\"ignored\":{bad}}}");
        let error = parse_generated(BufReader::with_capacity(1, input.as_bytes())).unwrap_err();
        assert_eq!(error.line, 2);
    }
    let error = parse_generated(&b"{\"generated\":[],\"ignored\":\"\xff\"}"[..]).unwrap_err();
    assert_eq!(error.problem, FormatProblem::NotUtf8);
}

#[test]
fn unicode_survives_one_byte_windows() {
    let input = r#"{"meta":"🐦","\u0067enerated":[{"kind":"user","property":"p","path":"/","value":"🌳\ud83d\ude00"}]}"#;
    let values = parse_generated(BufReader::with_capacity(1, input.as_bytes())).unwrap();
    assert_eq!(values[0].value, "🌳😀");
}

#[test]
fn skipped_fields_enforce_the_nesting_bound() {
    for (open, close) in [("[", "]"), (r#"{"k":"#, "}")] {
        let input = format!(
            "{{\"generated\":[],\"deep\":{}0{}}}",
            open.repeat(256),
            close.repeat(256)
        );
        assert_eq!(
            parse_generated(input.as_bytes()).unwrap_err().problem,
            FormatProblem::TooDeep
        );
    }
}
