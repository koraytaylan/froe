//! `CMap` against the image's `FontBox`: `predefined.txt` (every resource
//! through `CMapManager.getPredefinedCMap`) and `parse.txt` (tricky and
//! fuzzed `CMap`s through `CMapParser.parse`), both written by
//! `tests/fixtures/tika/generator/PdfFontDataVectors.java`.

use std::fmt::Write as _;

use super::super::test_support::{bytes, check_error, text, units};
use super::java_text::{double_to_string, utf16_be};
use super::{CMap, parse_cmap, predefined, predefined_cmap, to_int};
use crate::tika::pdf::cos::PdfResult;

/// A string as the generator writes it: `=` and the units, printable
/// ASCII but `\\` as itself, others as `\\uXXXX`.
fn escape(value: &str) -> String {
    let mut field = String::from("=");
    for unit in value.encode_utf16() {
        if unit > 0x20 && unit < 0x7F && unit != u16::from(b'\\') {
            field.push(char::from(unit as u8));
        } else {
            write!(field, "\\u{unit:04X}").unwrap();
        }
    }
    field
}

/// The `props` line the generator writes for a `CMap`.
fn props(cmap: &CMap) -> String {
    let field = |value: Option<&str>| value.map_or_else(|| "-".to_owned(), escape);
    format!(
        "props {} {} {} {} {} {} {} {} {} {} {} {}",
        cmap.wmode(),
        field(cmap.name()),
        field(cmap.version()),
        cmap.cmap_type(),
        field(cmap.registry()),
        field(cmap.ordering()),
        cmap.supplement(),
        cmap.space_mapping(),
        cmap.has_cid_mappings(),
        cmap.has_unicode_mappings(),
        cmap.min_code_length(),
        cmap.max_code_length()
    )
}

/// The `cs`/`u`/`c`/`r` dump lines the generator writes, in its order.
fn dump(cmap: &CMap) -> Vec<String> {
    let hex = |bytes: &[u8]| {
        if bytes.is_empty() {
            "-".to_owned()
        } else {
            bytes.iter().fold(String::new(), |mut hex, byte| {
                write!(hex, "{byte:02X}").unwrap();
                hex
            })
        }
    };
    let mut lines: Vec<String> = cmap
        .codespace_ranges
        .iter()
        .map(|range| format!("cs {} {}", hex(&range.start), hex(&range.end)))
        .collect();
    let mut unicode: Vec<_> = cmap.char_to_unicode.iter().collect();
    unicode.sort();
    for (code, value) in unicode {
        lines.push(format!("u {code} {}", escape(value)));
    }
    let mut cids: Vec<_> = cmap.code_to_cid.iter().collect();
    cids.sort();
    lines.extend(
        cids.into_iter()
            .map(|(code, cid)| format!("c {code} {cid}")),
    );
    lines.extend(
        cmap.code_to_cid_ranges
            .iter()
            .map(|range| format!("r {} {} {}", range.from, range.to, range.cid)),
    );
    lines
}

/// Reads codes as the generator's `read` did and renders the line.
fn read_line(cmap: &CMap, input: &[u8]) -> String {
    let mut line = String::new();
    let mut position = 0;
    for count in 0..8 {
        if count > 0 && position >= input.len() {
            break;
        }
        let before = input.len() - position;
        match cmap.read_code(input, &mut position) {
            Ok(code) => write!(line, " {code}:{}", before - (input.len() - position)).unwrap(),
            Err(error) => {
                let class = match error {
                    crate::tika::pdf::cos::PdfError::Runtime(message) => {
                        message.split(':').next().unwrap_or_default().to_owned()
                    }
                    other => format!("{other:?}"),
                };
                write!(line, " !{class}").unwrap();
                break;
            }
        }
    }
    line
}

/// Checks a block's lines after its header against the outcome.
fn check_block(outcome: PdfResult<&CMap>, lines: &[&str], context: &str, full: bool) -> usize {
    let mut checked = 0;
    let cmap = match outcome {
        Err(error) => {
            assert!(
                lines[0].starts_with("error "),
                "{context}: {error:?} but {}",
                lines[0]
            );
            check_error(&error, lines[0], context);
            return 1;
        }
        Ok(cmap) => cmap,
    };
    assert_eq!(props(cmap), lines[0], "{context}");
    let expected_dump: Vec<&str> = lines[1..]
        .iter()
        .copied()
        .filter(|line| matches!(line.split(' ').next(), Some("cs" | "u" | "c" | "r")))
        .collect();
    if full && !lines.contains(&"partial") {
        assert_eq!(dump(cmap), expected_dump, "{context}");
    }
    for line in &lines[1..] {
        let fields: Vec<&str> = line.split(' ').collect();
        match fields[0] {
            "code" => {
                let code: i32 = fields[1].parse().unwrap();
                assert_eq!(
                    cmap.to_cid(code).to_string(),
                    fields[2],
                    "{context} toCID {code}"
                );
                let unicode = cmap.to_unicode(code).map(str::to_owned);
                assert_eq!(unicode, text(fields[3]), "{context} toUnicode {code}");
                checked += 1;
            }
            "read" => {
                let input = bytes(fields[1]);
                let expected = line[5 + fields[1].len()..].to_owned();
                assert_eq!(
                    read_line(cmap, &input),
                    expected,
                    "{context} readCode {}",
                    fields[1]
                );
                checked += 1;
            }
            _ => {}
        }
    }
    checked
}

/// Splits a vector file into blocks: (header, lines up to `end`).
fn blocks(data: &str) -> Vec<(&str, Vec<&str>)> {
    let mut result = Vec::new();
    let mut lines = data.lines();
    while let Some(header) = lines.next() {
        let body: Vec<&str> = lines.by_ref().take_while(|line| *line != "end").collect();
        result.push((header, body));
    }
    result
}

#[test]
fn predefined_cmaps_match_the_image() {
    let mut checked = 0;
    // The vectors for `getPredefinedCMap`.
    let data = crate::tika::test_fixtures::text("pdf-font-data", "predefined.txt");
    let blocks = blocks(&data);
    for (header, lines) in &blocks {
        let name = text(header.strip_prefix("cmap ").unwrap()).unwrap();
        checked += check_block(predefined_cmap(&name), lines, &name, false);
    }
    assert!(blocks.len() >= 100);
    assert!(checked > 10_000, "{checked}");
}

#[test]
fn parsed_cmaps_match_the_image() {
    let mut checked = 0;
    // The vectors for `parse`.
    let data = crate::tika::test_fixtures::text("pdf-font-data", "parse.txt");
    let blocks = blocks(&data);
    for (header, lines) in &blocks {
        let input = bytes(header.strip_prefix("case ").unwrap());
        let context = String::from_utf8_lossy(&input).into_owned();
        let outcome = parse_cmap(&input);
        checked += check_block(
            outcome.as_ref().map_err(Clone::clone),
            lines,
            &context,
            true,
        );
    }
    assert!(blocks.len() > 700);
    assert!(checked > 10_000, "{checked}");
}

#[test]
fn every_resource_is_indexed() {
    let names = predefined::resource_names();
    assert_eq!(names.len(), 274);
    assert!(
        names.contains(&"org/apache/fontbox/cmap/Identity-H")
            && names.contains(&"org/apache/fontbox/cmap/CMap.class")
            && names.contains(&"org/"),
        "{names:?}"
    );
    let identity = predefined_cmap("Identity-H").unwrap();
    assert_eq!(identity.to_cid(0x1234), 0x1234);
}

/// The resources whose parse maps a code to a space are the four UCS-2
/// `CMap`s, whose codes are all two bytes (checked against the jar's files
/// by `raw_files_parse_as_the_derived_data`), and `getCodesFromUnicode`
/// answers the last such code.
#[test]
fn space_codes_are_two_bytes() {
    let mut spaced = Vec::new();
    for name in predefined::resource_names() {
        if let Ok(cmap) = predefined::external_cmap(&format!("/{name}"))
            && cmap.space_mapping() != -1
        {
            spaced.push((name, cmap.codes_for_space().map(<[u8]>::to_vec)));
        }
    }
    let prefix = "org/apache/fontbox/cmap/Adobe-";
    assert_eq!(
        spaced,
        [
            (&*format!("{prefix}CNS1-UCS2"), Some(vec![0x44, 0x62])),
            (&*format!("{prefix}GB1-UCS2"), Some(vec![0x56, 0x6F])),
            (&*format!("{prefix}Japan1-UCS2"), Some(vec![0x32, 0xA0])),
            (&*format!("{prefix}Korea1-UCS2"), Some(vec![0x47, 0x4F])),
        ]
    );
    let parsed = parse_cmap(b"1 begincodespacerange <00> <ff> endcodespacerange\n2 beginbfchar <20> <0020> <0003> <0020> endbfchar\n1 beginbfrange <0005> <0006> <0041> endbfrange").unwrap();
    assert_eq!(parsed.codes_for_space(), Some(&[0x00, 0x03][..]));
    assert_eq!(parsed.space_mapping(), 3);
}

/// Resource names as the image's Felix resolves them for `CMapParser`
/// (`cmapprobe.jsp` in the running container).
#[test]
fn resource_names_resolve_as_in_the_image() {
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::PdfError;
    let identity = predefined::external_cmap("Identity-H").unwrap();
    for alias in [
        "/org/apache/fontbox/cmap/Identity-H",
        "//org/apache/fontbox/cmap/Identity-H",
    ] {
        assert!(std::ptr::eq(
            predefined::external_cmap(alias).unwrap(),
            identity
        ));
        // Cached under the name it declares, `Identity-H`: the same map.
        assert!(std::ptr::eq(predefined_cmap(alias).unwrap(), identity));
    }
    // Directories read as empty streams: a `CMap` without a name, which
    // `getPredefinedCMap` cannot cache.
    for directory in [
        "",
        "/org/apache/fontbox/cmap",
        "/org/apache/fontbox/",
        "/org",
    ] {
        let empty = predefined::external_cmap(directory).unwrap();
        assert_eq!(empty.name(), None, "{directory:?}");
        assert_eq!(
            predefined_cmap(directory),
            Err(PdfError::Runtime(
                "java.lang.NullPointerException".to_owned()
            ))
        );
    }
    let fails = |name: &str, message: &str| {
        assert_eq!(
            predefined::external_cmap(name).map(|_| ()),
            Err(PdfError::Io(message.to_owned())),
            "{name:?}"
        );
    };
    fails(
        "/org/apache/fontbox/afm/AFMParser.class",
        "Error: expected hex character and not \0:0",
    );
    fails(
        "/org/apache/fontbox/unicode/Scripts.txt",
        "Invalid number '15.1.0.'",
    );
    fails("/META-INF/MANIFEST.MF", "Invalid number '1759167057735'");
    fails(
        "CMapParser.class",
        "Error: expected hex character and not \0:0",
    );
    fails(
        "/org/apache/fontbox/cff/CFFParser.class",
        "Error: expected the end of a dictionary.",
    );
    for absent in [
        "//",
        "../cmap/Identity-H",
        "./Identity-H",
        "Identity-H/",
        "x/y",
        "NoSuchCMap",
    ] {
        fails(
            absent,
            &format!("Error: Could not find referenced cmap stream {absent}"),
        );
    }
    for outside in [
        "/java/lang/Object.class",
        "/org/apache/commons/logging/Log.class",
        "/x",
    ] {
        assert!(matches!(
            predefined::external_cmap(outside),
            Err(PdfError::Undecidable(Undecidable::Deployment, _))
        ));
    }
}

#[test]
fn java_text_conversions() {
    for (value, expected) in [
        (1.0, "1.0"),
        (3.002, "3.002"),
        (10.5, "10.5"),
        (0.001, "0.001"),
        (0.0001, "1.0E-4"),
        (1.234_567_8e7, "1.2345678E7"),
        (12_345_678.5, "1.23456785E7"),
        (9_999_999.0, "9999999.0"),
        (100.0, "100.0"),
        (0.012_5, "0.0125"),
        // Probed in the image (clean-room WP2 corpus): a tie between two
        // shortest candidates takes the even one, and the smallest
        // subnormal keeps two digits.
        (
            f64::from_bits(0x4315_7A64_A4D2_830D),
            "1.5113867978753952E15",
        ),
        (f64::from_bits(1), "4.9E-324"),
    ] {
        assert_eq!(double_to_string(value), expected);
    }
    let decode = |bytes: &[u8]| utf16_be(bytes).encode_utf16().collect::<Vec<u16>>();
    assert_eq!(decode(&[0xD8, 0x00]), [0xFFFD]);
    assert_eq!(decode(&[0xD8, 0x3D, 0xDE, 0x00]), [0xD83D, 0xDE00]);
    assert_eq!(decode(&[0x00, 0x41, 0x00]), [0x41, 0xFFFD]);
    assert_eq!(to_int(&[1, 2, 3, 4, 5], 5), 0x0203_0405);
    assert_eq!(units("=a\\u0020b"), Some(vec![0x61, 0x20, 0x62]));
}

/// The full parse of every `CMap` file `FontBox` ships equals the derived
/// data. Needs the files: `FROE_FONTBOX_CMAP_DIR` (the jar's
/// `org/apache/fontbox/cmap/` unpacked).
#[test]
#[ignore = "needs FROE_FONTBOX_CMAP_DIR"]
fn raw_files_parse_as_the_derived_data() {
    let directory = std::env::var("FROE_FONTBOX_CMAP_DIR").unwrap();
    let mut compared = 0;
    for name in predefined::resource_names() {
        let Some(name) = name.strip_prefix("org/apache/fontbox/cmap/") else {
            continue;
        };
        let path = std::path::Path::new(&directory).join(name);
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let parsed = parse_cmap(&data);
        let derived = predefined::external_cmap(name);
        match (parsed, derived) {
            (Ok(parsed), Ok(derived)) => assert!(parsed == *derived, "{name}"),
            (Err(parsed), Err(derived)) => assert_eq!(parsed, derived, "{name}"),
            (parsed, derived) => panic!("{name}: {parsed:?} versus {derived:?}"),
        }
        compared += 1;
    }
    assert!(compared >= 98, "{compared}");
}
