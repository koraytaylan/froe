//! `DCTFilter` against the image's results (`tests/fixtures/tika/pdf-dct/`).

use std::collections::HashMap;
use std::fmt::Write;

use super::decode;
use crate::tika::Undecidable;
use crate::tika::pdf::cos::PdfError;

/// Bytes from hex.
fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

/// Lower-case hex.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

/// A vector's input: hex, or a base with edits (`;tN` truncates, `;xP,V`
/// XORs, `;pHEX` prepends, `;aHEX` appends).
fn parse_input(spec: &str, bases: &HashMap<String, Vec<u8>>) -> Vec<u8> {
    let Some(reference) = spec.strip_prefix('@') else {
        return from_hex(spec);
    };
    let mut parts = reference.split(';');
    let mut bytes = bases[parts.next().unwrap()].clone();
    for part in parts {
        let (kind, argument) = part.split_at(1);
        match kind {
            "t" => bytes.truncate(argument.parse().unwrap()),
            "x" => {
                let (position, value) = argument.split_once(',').unwrap();
                bytes[position.parse::<usize>().unwrap()] ^= u8::from_str_radix(value, 16).unwrap();
            }
            "p" => bytes.splice(0..0, from_hex(argument)).for_each(drop),
            "a" => bytes.extend(from_hex(argument)),
            _ => panic!("unknown edit {part}"),
        }
    }
    bytes
}

/// The result in the vectors' notation.
fn describe(result: &Result<Vec<u8>, PdfError>) -> String {
    match result {
        Ok(bytes) => format!("OK:{}:{}", bytes.len(), to_hex(&crate::md5::md5(bytes))),
        Err(PdfError::Io(message)) => format!("IO:{message}"),
        Err(PdfError::Runtime(message)) => format!("RT:{message}"),
        Err(other) => format!("OTHER:{other:?}"),
    }
}

#[test]
fn image_vectors() {
    let text = crate::tika::test_fixtures::text("pdf-dct", "vectors.txt");
    let mut bases = HashMap::new();
    let (mut checked, mut refused, mut heap, mut failures) = (0, 0, 0, Vec::new());
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(3, '|').collect();
        if fields[0] == "B" {
            bases.insert(fields[1].to_owned(), from_hex(fields[2]));
            continue;
        }
        let input = parse_input(fields[1], &bases);
        let result = decode(&input);
        checked += 1;
        if matches!(&result, Err(PdfError::Unsupported(message)) if message.contains("LittleCMS")) {
            refused += 1;
            continue;
        }
        if matches!(&result, Err(PdfError::Undecidable(Undecidable::Heap, _))) {
            heap += 1;
            continue;
        }
        let actual = describe(&result);
        let expected = fields[2].replace("\\n", "\n").replace("\\x7c", "|");
        if actual != expected {
            failures.push(format!("{}: {actual} != {expected}", fields[1]));
        }
    }
    assert!(checked > 3000, "only {checked} vectors");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ ({refused} refused):\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    // The embedded ICC profiles LittleCMS would load (see `icc`), and the
    // one 900 MB raster.
    assert_eq!((refused, heap), (31, 1));
}
