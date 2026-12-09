//! The encodings against the image (`encodings.txt`, written by
//! `tests/fixtures/tika/generator/PdfFontDataVectors.java`): both maps of
//! every built-in encoding, of `Type1Encoding` for five AFMs, and of
//! `DictionaryEncoding`s built from small dictionaries.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::super::afm::standard14_afm;
use super::super::test_support::text;
use super::{
    DictionaryEncoding, Encoding, mac_expert_encoding, mac_os_roman_encoding, mac_roman_encoding,
    standard_encoding, symbol_encoding, type1_encoding, win_ansi_encoding, zapf_dingbats_encoding,
};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfResult};

/// The lines the generator writes for an encoding's maps.
fn lines(encoding: &Encoding) -> Vec<String> {
    let names: BTreeMap<_, _> = encoding.code_to_name_map().iter().collect();
    let codes: BTreeMap<_, _> = encoding.name_to_code_map().iter().collect();
    names
        .into_iter()
        .map(|(code, name)| format!("n {code} {name}"))
        .chain(
            codes
                .into_iter()
                .map(|(name, code)| format!("i {name} {code}")),
        )
        .collect()
}

/// Builds the `DictionaryEncoding` a `dict|…` label describes.
fn dictionary_encoding(label: &str) -> PdfResult<DictionaryEncoding> {
    let parts: Vec<&str> = label.split('|').collect();
    let mut dictionary = Dictionary::new();
    if parts[2] != "-" {
        dictionary.set("BaseEncoding", Object::Name(Rc::from(parts[2])));
    }
    if parts[3] != "-" {
        let items = parts[3]
            .split(',')
            .map(|item| {
                if let Some(name) = item.strip_prefix('/') {
                    Object::Name(Rc::from(name))
                } else if item.starts_with('(') {
                    Object::String(Rc::from(&item.as_bytes()[1..item.len() - 1]))
                } else if item == "null" {
                    Object::Null
                } else {
                    Object::Integer(item.parse().unwrap())
                }
            })
            .collect();
        dictionary.set("Differences", Object::Array(Rc::new(items)));
    }
    let objects = Objects::default();
    match parts[1] {
        "type3" => DictionaryEncoding::for_type3(&dictionary, &objects),
        "nonsymbolic" => DictionaryEncoding::new(&dictionary, &objects, true, None),
        "symbolic-none" => DictionaryEncoding::new(&dictionary, &objects, false, None),
        "symbolic-Symbol" => {
            DictionaryEncoding::new(&dictionary, &objects, false, Some(symbol_encoding()))
        }
        "symbolic-ZapfDingbats" => {
            DictionaryEncoding::new(&dictionary, &objects, false, Some(zapf_dingbats_encoding()))
        }
        other => panic!("{other}"),
    }
}

/// The encoding a label names (and its differences, for a dictionary).
fn encoding(label: &str) -> PdfResult<(Encoding, Option<String>)> {
    let built_in = match label {
        "StandardEncoding" => standard_encoding(),
        "WinAnsiEncoding" => win_ansi_encoding(),
        "MacRomanEncoding" => mac_roman_encoding(),
        "MacOSRomanEncoding" => mac_os_roman_encoding(),
        "MacExpertEncoding" => mac_expert_encoding(),
        "SymbolEncoding" => symbol_encoding(),
        "ZapfDingbatsEncoding" => zapf_dingbats_encoding(),
        _ if label.starts_with("Type1-") => {
            return Ok((type1_encoding(standard14_afm(&label[6..]).unwrap()), None));
        }
        _ => {
            let encoding = dictionary_encoding(label)?;
            let differences: BTreeMap<_, _> = encoding.differences().iter().collect();
            let differences: Vec<String> = differences
                .into_iter()
                .map(|(code, name)| format!("{code}={name}"))
                .collect();
            let differences = format!("differences {{{}}}", differences.join(", "));
            return Ok((encoding.encoding().clone(), Some(differences)));
        }
    };
    Ok((built_in.clone(), None))
}

#[test]
fn encodings_match_the_image() {
    let vectors = crate::tika::test_fixtures::text("pdf-font-data", "encodings.txt");
    let mut lines_in = vectors.lines().peekable();
    let mut blocks = 0;
    while let Some(header) = lines_in.next() {
        let fields: Vec<&str> = header.split(' ').collect();
        assert_eq!(fields[0], "encoding", "{header}");
        let body: Vec<&str> = lines_in
            .by_ref()
            .take_while(|line| *line != "end")
            .collect();
        blocks += 1;
        let outcome = encoding(fields[1]);
        if fields[2].starts_with('!') {
            assert!(outcome.is_err(), "{header}");
            continue;
        }
        let (encoding, differences) = outcome.unwrap();
        assert_eq!(
            Some(encoding.encoding_name().to_owned()),
            text(fields[2]),
            "{header}"
        );
        assert_eq!(lines(&encoding), body, "{header}");
        if let Some(differences) = differences {
            assert_eq!(lines_in.next(), Some(differences.as_str()), "{header}");
        }
    }
    assert_eq!(blocks, 26);
}

#[test]
fn names_and_lookups() {
    let win_ansi = win_ansi_encoding();
    assert_eq!(win_ansi.name(0o200), "Euro");
    assert_eq!(win_ansi.name(0x81), "bullet");
    assert_eq!(win_ansi.name(0x20), "space");
    assert_eq!(win_ansi.name(0x1F), ".notdef");
    assert!(win_ansi.contains_name("nbspace") && !win_ansi.contains_code(0x1F));
    assert!(super::instance("SymbolEncoding").is_none());
    assert_eq!(
        super::instance("MacExpertEncoding"),
        Some(mac_expert_encoding())
    );
}
