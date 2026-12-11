//! Reads a family's cases and the vectors `GenVectors.java` wrote for them
//! in the image, runs each case through the port and compares.
//!
//! The formats are described in the fixture directory's README; strings
//! are escaped with `\\`, `\t`, `\n`, `\r` and `\uXXXX` over UTF-16 units,
//! so unpaired surrogates survive.

use std::fmt::Write as _;
use std::path::PathBuf;

use super::super::{
    AnalysisError, AnalysisFailure, AnalyzedValue, AnalyzerNode, PropertyValue, create_instance,
};
use super::expected::{first_difference, read_expected, reduce};

/// The fixture directory.
pub(super) fn fixture_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lucene-custom-analysis")
}

/// `GenVectors.unesc`, to UTF-16 units.
pub(super) fn unescape(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        if units[at] != u16::from(b'\\') {
            out.push(units[at]);
            at += 1;
            continue;
        }
        let next = units[at + 1];
        at += 2;
        match u8::try_from(next).unwrap_or(0) {
            b'\\' => out.push(u16::from(b'\\')),
            b't' => out.push(u16::from(b'\t')),
            b'n' => out.push(u16::from(b'\n')),
            b'r' => out.push(u16::from(b'\r')),
            b'u' => {
                let hex = String::from_utf16_lossy(&units[at..at + 4]);
                out.push(u16::from_str_radix(&hex, 16).expect("escape"));
                at += 4;
            }
            b'{' => {
                let close = at
                    + units[at..]
                        .iter()
                        .position(|&unit| unit == u16::from(b'}'))
                        .expect("}");
                let count: usize = String::from_utf16_lossy(&units[at..close])
                    .parse()
                    .expect("count");
                let repeated = *out.last().expect("a unit to repeat");
                out.extend(std::iter::repeat_n(repeated, count));
                at = close + 1;
            }
            other => panic!("bad escape {other}"),
        }
    }
    out
}

/// `GenVectors.esc` of UTF-16 units.
pub(super) fn escape(units: &[u16]) -> String {
    let mut out = String::new();
    for &unit in units {
        match unit {
            0x5c => out.push_str("\\\\"),
            0x09 => out.push_str("\\t"),
            0x0a => out.push_str("\\n"),
            0x0d => out.push_str("\\r"),
            0x20..=0x7e => out.push(char::from(unit as u8)),
            _ => {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

fn escape_str(text: &str) -> String {
    escape(&text.encode_utf16().collect::<Vec<_>>())
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[2 * index..2 * index + 2], 16).expect("hex"))
        .collect()
}

/// The bytes of a `packed` line, appended to `all` (every earlier blob of the
/// file), which its copies reach back into: printable ASCII as itself, `\\`,
/// `\xHH`, and `\c<distance>,<length>;` for `length` bytes copied from
/// `distance` bytes back (overlapping allowed).
fn packed_bytes(text: &str, all: &mut Vec<u8>) -> Vec<u8> {
    let bytes = text.as_bytes();
    let start = all.len();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            all.push(bytes[at]);
            at += 1;
            continue;
        }
        match bytes[at + 1] {
            b'\\' => {
                all.push(b'\\');
                at += 2;
            }
            b'x' => {
                all.extend(hex_bytes(&text[at + 2..at + 4]));
                at += 4;
            }
            _ => {
                let close = at + text[at..].find(';').expect(";");
                let (distance, length) = text[at + 2..close].split_once(',').expect(",");
                let from = all.len() - distance.parse::<usize>().expect("distance");
                for offset in 0..length.parse::<usize>().expect("length") {
                    all.push(all[from + offset]);
                }
                at = close + 1;
            }
        }
    }
    all[start..].to_vec()
}

/// One case: the node and the inputs (field, text).
pub(super) struct Case {
    pub(super) identifier: String,
    pub(super) node: AnalyzerNode,
    pub(super) inputs: Vec<(String, Vec<u16>)>,
    pub(super) expect_unsupported: bool,
}

/// The node at `path`, created in order with `:childOrder` maintained.
fn node_at<'node>(root: &'node mut AnalyzerNode, path: &str) -> &'node mut AnalyzerNode {
    if path == "." {
        return root;
    }
    let mut node = root;
    for part in path.split('/') {
        if node.child(part).is_none() {
            node.children
                .push((part.to_owned(), AnalyzerNode::default()));
            let names: Vec<String> = node.children.iter().map(|(name, _)| name.clone()).collect();
            set_property(
                node,
                ":childOrder",
                PropertyValue::Multiple {
                    type_name: "NAMES".to_owned(),
                    values: names,
                },
            );
        }
        let index = node
            .children
            .iter()
            .position(|(name, _)| name == part)
            .expect("child");
        node = &mut node.children[index].1;
    }
    node
}

fn set_property(node: &mut AnalyzerNode, name: &str, value: PropertyValue) {
    if let Some(existing) = node
        .properties
        .iter_mut()
        .find(|(property, _)| property == name)
    {
        existing.1 = value;
    } else {
        node.properties.push((name.to_owned(), value));
    }
}

/// `GenVectors.prop`'s typing, as Oak would read each.
fn typed_value(type_name: &str, value: &str) -> PropertyValue {
    let other = |name: &str, text: String| PropertyValue::Other {
        type_name: name.to_owned(),
        as_string: text,
    };
    match type_name {
        "String" => PropertyValue::String(value.to_owned()),
        "Long" => other("LONG", value.parse::<i64>().expect("long").to_string()),
        "Double" => other(
            "DOUBLE",
            java_double_string(value.parse::<f64>().expect("double")),
        ),
        "Boolean" => other("BOOLEAN", (value == "true").to_string()),
        "Name" => other("NAME", value.to_owned()),
        "Binary" => PropertyValue::Binary(hex_bytes(value)),
        "Strings" => PropertyValue::Multiple {
            type_name: "STRINGS".to_owned(),
            values: value.split('\u{1}').map(str::to_owned).collect(),
        },
        other => panic!("type {other}"),
    }
}

/// `Double.toString`, the crate's one implementation.
fn java_double_string(value: f64) -> String {
    crate::java_number::double_to_string(value)
}

/// Parses a cases file.
pub(super) fn read_cases(text: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut current: Option<Case> = None;
    let mut field = "f".to_owned();
    let mut table: Vec<Vec<u16>> = Vec::new();
    let mut history: Vec<u8> = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let as_string = |at: usize| String::from_utf16(&unescape(fields[at])).expect("text");
        match fields[0] {
            "case" => {
                field = "f".to_owned();
                current = Some(Case {
                    identifier: fields[1].to_owned(),
                    node: AnalyzerNode::default(),
                    inputs: Vec::new(),
                    expect_unsupported: false,
                });
            }
            "node" => {
                node_at(&mut current.as_mut().expect("case").node, fields[1]);
            }
            "prop" => {
                let case = current.as_mut().expect("case");
                let value = typed_value(fields[3], &as_string(4));
                set_property(node_at(&mut case.node, fields[1]), &as_string(2), value);
            }
            "data" | "packed" => {
                let blob = if fields[0] == "data" {
                    let blob = hex_bytes(fields[2]);
                    history.extend_from_slice(&blob);
                    blob
                } else {
                    packed_bytes(fields[2], &mut history)
                };
                let case = current.as_mut().expect("case");
                let content = node_at(node_at(&mut case.node, fields[1]), "jcr:content");
                set_property(content, "jcr:data", PropertyValue::Binary(blob));
            }
            "field" => field = as_string(1),
            "text" => table.push(unescape(fields[1])),
            "inputs" => {
                let case = current.as_mut().expect("case");
                for at in input_numbers(fields[1]) {
                    case.inputs.push((field.clone(), table[at].clone()));
                }
            }
            "input" => current
                .as_mut()
                .expect("case")
                .inputs
                .push((field.clone(), unescape(fields[1]))),
            "expect" => {
                current.as_mut().expect("case").expect_unsupported = fields[1] == "unsupported";
            }
            "end" => cases.push(current.take().expect("case")),
            other => panic!("directive {other}"),
        }
    }
    cases
}

/// Runs a case through the port, rendered as `GenVectors` renders it.
pub(super) fn render(case: &Case) -> Result<String, String> {
    let mut out = format!("case\t{}\n", case.identifier);
    let analyzer = match create_instance(&case.node) {
        Ok(analyzer) => analyzer,
        Err(AnalysisError::Java(exception)) => {
            let _ = writeln!(out, "error\t{}\nend", escape(&exception.to_units()));
            return Ok(out);
        }
        Err(AnalysisError::Unsupported(what) | AnalysisError::Undecidable(_, what)) => {
            return Err(what);
        }
    };
    let mut session = analyzer.session();
    for (field, input) in &case.inputs {
        let _ = writeln!(out, "input\t{}\t{}", escape_str(field), escape(input));
        match session.analyze_units(field, input.clone()) {
            Ok(value) => render_value(&mut out, &value),
            Err(AnalysisFailure { tokens, error, .. }) => {
                render_tokens(&mut out, &tokens);
                match error {
                    AnalysisError::Java(exception) => {
                        let _ = writeln!(out, "fail\t{}", escape(&exception.to_units()));
                    }
                    AnalysisError::Unsupported(what) | AnalysisError::Undecidable(_, what) => {
                        return Err(what);
                    }
                }
            }
        }
    }
    out.push_str("end\n");
    Ok(out)
}

fn render_tokens(out: &mut String, tokens: &[super::super::AnalyzedToken]) {
    for token in tokens {
        let payload = token.payload.as_ref().map_or_else(
            || "-".to_owned(),
            |bytes| {
                bytes.iter().fold("p".to_owned(), |mut text, byte| {
                    let _ = write!(text, "{byte:02x}");
                    text
                })
            },
        );
        let _ = writeln!(
            out,
            "tok\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            escape(&token.term),
            token.position_increment,
            token.position_length,
            token.start_offset,
            token.end_offset,
            escape_str(&token.token_type),
            token.flags,
            u8::from(token.keyword),
            payload
        );
    }
}

fn render_value(out: &mut String, value: &AnalyzedValue) {
    render_tokens(out, &value.tokens);
    let _ = writeln!(
        out,
        "endstate\t{}\t{}\t{}",
        value.final_start_offset, value.final_offset, value.final_position_increment
    );
}

/// Runs every case of a family and returns the mismatches, described.
pub(super) fn check_family(family: &str) -> (usize, Vec<String>) {
    check_family_with(family, &str::to_owned)
}

/// Runs every case of a family, its renderings passed through `rewrite`
/// first, and returns the mismatches, described.
pub(super) fn check_family_with(
    family: &str,
    rewrite: &dyn Fn(&str) -> String,
) -> (usize, Vec<String>) {
    let directory = fixture_directory();
    let read = |suffix: &str| {
        std::fs::read_to_string(directory.join(format!("{family}.{suffix}.txt")))
            .unwrap_or_else(|error| panic!("{family} {suffix}: {error}"))
    };
    let cases = read_cases(&read("inputs"));
    let expected = read_expected(&read("expected"));
    let mut failures = Vec::new();
    for case in &cases {
        let Some(want) = expected.get(&case.identifier) else {
            failures.push(format!("{}: no vector", case.identifier));
            continue;
        };
        match render(case) {
            Ok(got) => failures.extend(first_difference(
                &case.identifier,
                want,
                &reduce(&rewrite(&got)),
            )),
            Err(_) if case.expect_unsupported => {}
            Err(what) => failures.push(format!("{}: unsupported: {what}", case.identifier)),
        }
    }
    (cases.len(), failures)
}

/// The input numbers of an `inputs` line: `0-41,57`.
fn input_numbers(ranges: &str) -> impl Iterator<Item = usize> + '_ {
    ranges.split(',').flat_map(|range| {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        first.parse().expect("input number")..=last.parse().expect("input number")
    })
}
