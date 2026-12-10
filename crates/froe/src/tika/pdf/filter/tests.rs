//! The filters against the image's `PDFBox` (the vectors in
//! `tests/fixtures/tika/pdf-filter/`) and against the sources.

use super::{decode, decode_stream, decode_with_index};
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, Stream};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

/// Bytes from hexadecimal.
fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap())
        .collect()
}

/// Lowercase hexadecimal.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A value in the vectors' PDF syntax.
fn parse_value(tokens: &[&str], position: &mut usize) -> Object {
    let token = tokens[*position];
    *position += 1;
    match token {
        "<<" => {
            let mut dictionary = Dictionary::new();
            while tokens[*position] != ">>" {
                let key = &tokens[*position][1..];
                *position += 1;
                let value = parse_value(tokens, position);
                dictionary.set(key, value);
            }
            *position += 1;
            Object::Dictionary(Rc::new(dictionary))
        }
        "[" => {
            let mut array = Vec::new();
            while tokens[*position] != "]" {
                array.push(parse_value(tokens, position));
            }
            *position += 1;
            Object::Array(Rc::new(array))
        }
        "null" => Object::Null,
        "true" => Object::Boolean(true),
        "false" => Object::Boolean(false),
        name if name.starts_with('/') => Object::Name(Rc::from(&name[1..])),
        real if real.contains('.') => {
            Object::Real(crate::tika::pdf::cos::Real::parse(real).unwrap())
        }
        integer => Object::Integer(integer.parse().unwrap()),
    }
}

/// A vector's input: hex, or a base with truncations and xors.
fn parse_input(spec: &str, bases: &HashMap<String, Vec<u8>>) -> Vec<u8> {
    let Some(reference) = spec.strip_prefix('@') else {
        return from_hex(spec);
    };
    let mut parts = reference.split(';');
    let mut bytes = bases[parts.next().unwrap()].clone();
    for part in parts {
        if let Some(length) = part.strip_prefix('t') {
            bytes.truncate(length.parse().unwrap());
        } else if let Some(xor) = part.strip_prefix('x') {
            let (position, value) = xor.split_once(',').unwrap();
            bytes[position.parse::<usize>().unwrap()] ^= u8::from_str_radix(value, 16).unwrap();
        }
    }
    bytes
}

/// The vector's stream: `/Filter` and the further entries.
fn vector_stream(filter: &str, entries: &str, data: Vec<u8>) -> Stream {
    let mut dictionary = Dictionary::new();
    let filter_tokens: Vec<&str> = filter.split_whitespace().collect();
    if !filter_tokens.is_empty() {
        dictionary.set("Filter", parse_value(&filter_tokens, &mut 0));
    }
    let tokens: Vec<&str> = entries.split_whitespace().collect();
    let mut position = 0;
    while position < tokens.len() {
        let key = &tokens[position][1..];
        position += 1;
        let value = parse_value(&tokens, &mut position);
        dictionary.set(key, value);
    }
    Stream {
        dictionary,
        data: Rc::from(data),
    }
}

/// The result as the generator words it.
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
    let text = crate::tika::test_fixtures::text("pdf-filter", "vectors.txt");
    let mut bases = HashMap::new();
    let (mut checked, mut failures) = (0, Vec::new());
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(5, '|').collect();
        if fields[0] == "B" {
            bases.insert(fields[1].to_owned(), from_hex(fields[2]));
            continue;
        }
        let input = parse_input(fields[3], &bases);
        let stream = vector_stream(fields[1], fields[2], input);
        let actual = describe(&decode_stream(&stream, &Objects::default()));
        let expected = fields[4].replace("\\n", "\n").replace("\\x7c", "|");
        checked += 1;
        if actual != expected {
            failures.push(format!(
                "{}|{}|{}: {actual} != {expected}",
                fields[1], fields[2], fields[3]
            ));
        }
    }
    assert!(checked > 5000, "only {checked} vectors");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// A stream with `/Filter` set to `filter`.
fn stream_with(filter: Object, data: &[u8]) -> Stream {
    let mut dictionary = Dictionary::new();
    dictionary.set("Filter", filter);
    Stream {
        dictionary,
        data: Rc::from(data),
    }
}

#[test]
fn no_filter_returns_the_bytes() {
    let stream = Stream {
        dictionary: Dictionary::new(),
        data: Rc::from(&b"raw"[..]),
    };
    assert_eq!(decode_stream(&stream, &Objects::default()).unwrap(), b"raw");
}

#[test]
fn a_reference_in_the_filter_array_is_forbidden() {
    let key = ObjectKey {
        number: 1,
        generation: 0,
    };
    let mut objects = Objects::default();
    objects.table.insert(key, Ok(Object::Name(Rc::from("AHx"))));
    let array = Object::Array(Rc::new(vec![Object::Reference(key)]));
    let result = decode_stream(&stream_with(array, b"41"), &objects);
    assert_eq!(
        result,
        Err(PdfError::Io(
            "Forbidden type in filter array: org.apache.pdfbox.cos.COSObject".to_owned()
        ))
    );
    // A reference as the whole /Filter value is resolved.
    let direct = decode_stream(&stream_with(Object::Reference(key), b"41"), &objects);
    assert_eq!(direct.unwrap(), b"A");
}

#[test]
fn decode_parameters_follow_references() {
    let key = ObjectKey {
        number: 2,
        generation: 0,
    };
    let mut parameters = Dictionary::new();
    parameters.set("Predictor", Object::Integer(12));
    parameters.set("Columns", Object::Integer(2));
    let mut objects = Objects::default();
    objects
        .table
        .insert(key, Ok(Object::Dictionary(Rc::new(parameters))));
    let mut dictionary = Dictionary::new();
    dictionary.set("Filter", Object::Name(Rc::from("Fl")));
    dictionary.set("DecodeParms", Object::Reference(key));
    // zlib header, then a stored final block holding 02 05 07: one PNG Up row.
    let data = [0x78, 0x9c, 0x01, 0x03, 0x00, 0xfc, 0xff, 0x02, 0x05, 0x07];
    let decoded = decode("Fl", &data, Some(&dictionary), &objects).unwrap();
    assert_eq!(decoded, [5, 7]);
    let unparsed = decode("Fl", &data, None, &objects).unwrap();
    assert_eq!(unparsed, [2, 5, 7]);
}

#[test]
fn decode_by_name_and_index() {
    let objects = Objects::default();
    // Whitespace is skipped only before a pair: " " is the digit -1.
    assert_eq!(
        decode("AHx", b"4 1>", None, &objects).unwrap(),
        [0x3f, 0x10]
    );
    assert_eq!(
        decode("RL", &[1, b'a', b'b', 254, b'c'], None, &objects).unwrap(),
        b"abccc"
    );
    assert_eq!(
        decode("Bogus", b"", None, &objects),
        Err(PdfError::Io("Invalid filter: COSName{Bogus}".to_owned()))
    );
    assert_eq!(
        decode("DCT", b"", None, &objects),
        Err(PdfError::Io(
            "Not a JPEG file: starts with 0xff 0xd9".to_owned()
        ))
    );
    let mut dictionary = Dictionary::new();
    dictionary.set(
        "Filter",
        Object::Array(Rc::new(vec![
            Object::Name(Rc::from("AHx")),
            Object::Name(Rc::from("Fl")),
        ])),
    );
    let mut parameters = Dictionary::new();
    parameters.set("Predictor", Object::Integer(10));
    parameters.set("Columns", Object::Integer(2));
    dictionary.set(
        "DecodeParms",
        Object::Array(Rc::new(vec![
            Object::Null,
            Object::Dictionary(Rc::new(parameters)),
        ])),
    );
    let data = [0x78, 0x9c, 0x01, 0x03, 0x00, 0xfc, 0xff, 0x00, 0x05, 0x07];
    let at_one = decode_with_index("Fl", &data, Some(&dictionary), 1, &objects).unwrap();
    assert_eq!(at_one, [5, 7]);
    let at_zero = decode_with_index("Fl", &data, Some(&dictionary), 0, &objects).unwrap();
    assert_eq!(at_zero, [0, 5, 7]);
}

#[test]
fn a_tiff_predictor_over_empty_rows_is_refused() {
    let stream = vector_stream(
        "/FlateDecode",
        "/DecodeParms << /Predictor 2 /Columns 0 >>",
        vec![0x78, 0x9c, 0x01, 0x01, 0x00, 0xfe, 0xff, 0x09],
    );
    assert!(matches!(
        decode_stream(&stream, &Objects::default()),
        Err(PdfError::Undecidable(crate::tika::Undecidable::Hang, _))
    ));
}

#[test]
fn dct_reads_where_libjpeg_looks() {
    // Results from the image's PDFBox (`DCTFilter` over `JPEGImageReader`).
    let objects = Objects::default();
    let io = |message: &str| Err(PdfError::Io(message.to_owned()));
    let mut planted = vec![b'x'; 4096];
    planted.extend_from_slice(&[0xff, 0xd8, 0xff]);
    let truncated = io("Not a JPEG file: starts with 0xff 0xd9");
    assert_eq!(
        decode("DCTDecode", &[0xff, 0xd8], None, &objects),
        truncated
    );
    assert_eq!(
        decode("DCTDecode", &[0x0a, 0xff, 0xd8], None, &objects),
        truncated
    );
    // The second attempt starts 4096 bytes on, at the planted SOI followed
    // only by the end of the data: a tables-only stream, no image position.
    assert_eq!(
        decode("DCTDecode", &planted, None, &objects),
        io("No image data present to read")
    );
    // One byte on: neither place libjpeg looks starts an image.
    planted.insert(0, b'x');
    assert_eq!(
        decode("DCTDecode", &planted, None, &objects),
        io("Not a JPEG file: starts with 0x78 0xff")
    );
}
