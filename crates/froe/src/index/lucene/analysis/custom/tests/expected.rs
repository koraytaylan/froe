//! The image's expectations as `compact.py` stores them, and the port's
//! renderings reduced to the same form.
//!
//! A case's expectation is its `case` line, the lines before its first
//! input verbatim (a construction error; one longer than [`LONG_LINE`] is
//! stored as `digest <hex>` of that line alone), one digest per input and
//! `end`. A digest is the first 16 hexadecimal digits of the SHA-256 of the
//! input's rendering: the vector lines after its `input` line, each ending
//! in a line feed. Both sides are blurred first, as the port deliberately
//! does not reproduce the JVM's helpful `NullPointerException` messages.

use std::collections::HashMap;

use crate::sha256::{Sha256, lower_hex};

/// The longest line before the first input that is stored verbatim.
const LONG_LINE: usize = 512;

/// Cuts the helpful text after every chained `NullPointerException`.
fn blur(line: &str) -> String {
    const NULL_POINTER: &str = "java.lang.NullPointerException";
    line.split(" | ")
        .map(|part| match part.find(NULL_POINTER) {
            Some(at) => &part[..at + NULL_POINTER.len()],
            None => part,
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The digest of one input's rendering.
fn digest(lines: &[&str]) -> String {
    let mut sha = Sha256::new();
    for line in lines {
        sha.update(blur(line).as_bytes());
        sha.update(b"\n");
    }
    lower_hex(&sha.finish()[..8])
}

/// Splits an expectations file into its cases' lines, blurred.
pub(super) fn read_expected(text: &str) -> HashMap<String, Vec<String>> {
    let mut expected = HashMap::new();
    let mut current = Vec::new();
    let mut identifier = String::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("case\t") {
            identifier = rest.to_owned();
            current.clear();
        }
        current.push(blur(line));
        if line == "end" {
            expected.insert(identifier.clone(), std::mem::take(&mut current));
        }
    }
    expected
}

/// A rendering reduced to expectation lines, each with what it stands for
/// (the input and its rendering, for a digest).
pub(super) fn reduce(rendering: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut block: Option<(&str, Vec<&str>)> = None;
    let close = |out: &mut Vec<(String, String)>, block: Option<(&str, Vec<&str>)>| {
        if let Some((input, lines)) = block {
            let detail = std::iter::once(input).chain(lines.iter().copied());
            out.push((
                digest(&lines),
                detail.collect::<Vec<_>>().join("\n        "),
            ));
        }
    };
    for line in rendering.lines() {
        if line.starts_with("input\t") {
            close(&mut out, block.take());
            block = Some((line, Vec::new()));
        } else if line == "end" {
            close(&mut out, block.take());
            out.push((line.to_owned(), String::new()));
        } else if let Some((_, lines)) = block.as_mut() {
            lines.push(line);
        } else if line.len() > LONG_LINE {
            out.push((format!("digest\t{}", digest(&[line])), line.to_owned()));
        } else {
            out.push((blur(line), String::new()));
        }
    }
    out
}

/// The first line where a reduced rendering departs from the expectation,
/// described; `None` when they agree.
pub(super) fn first_difference(
    identifier: &str,
    want: &[String],
    got: &[(String, String)],
) -> Option<String> {
    let at = want
        .iter()
        .zip(got)
        .position(|(left, (right, _))| left != right)
        .or_else(|| (want.len() != got.len()).then(|| want.len().min(got.len())))?;
    let line = |lines: Option<&str>| lines.unwrap_or("<end>").to_owned();
    let (froe, detail) = got.get(at).map_or(("<end>", ""), |(line, detail)| {
        (line.as_str(), detail.as_str())
    });
    Some(format!(
        "{identifier}: line {at}\n  java: {}\n  froe: {froe}\n        {detail}\n  (regenerate the full vectors with vectors.sh to see the image's rendering)",
        line(want.get(at).map(String::as_str)),
    ))
}

#[test]
fn digests_match_compact_py() {
    // hashlib.sha256(b"endstate\t0\t0\t0\n").hexdigest()[:16]
    let reduced = reduce("case\tx\ninput\tf\t\nendstate\t0\t0\t0\nend\n");
    assert_eq!(reduced[1].0, "7fa73e7bc1616b14");
}
