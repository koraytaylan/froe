//! The tables against the image's JDK for sampled code points
//! (`unicode.txt`, written by
//! `tests/fixtures/tika/generator/PdfFontDataVectors.java`).

use super::super::test_support::text;
use super::{
    bidi_class, character_directionality, diacritic_nfkc, hex_digit, is_diacritic_type,
    presentation_form_nfkc,
};

/// A Java directionality number as the tables filter it.
fn interesting(value: i32) -> Option<u8> {
    matches!(value, 1 | 2 | 6 | 14..=22).then_some(value as u8)
}

#[test]
fn tables_match_the_image() {
    let mut checked = 0;
    let vectors = crate::tika::test_fixtures::text("pdf-font-data", "unicode.txt");
    for line in vectors.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let code_point = u32::from_str_radix(fields[0], 16).unwrap();
        let java_directionality: i32 = fields[2].parse().unwrap();
        let icu: i32 = fields[3].parse().unwrap();
        assert_eq!(
            character_directionality(code_point),
            interesting(java_directionality),
            "{line}"
        );
        assert_eq!(bidi_class(code_point), interesting(icu), "{line}");
        if let Ok(unit) = u16::try_from(code_point) {
            let digit: i32 = fields[1].parse().unwrap();
            assert_eq!(hex_digit(unit).map_or(-1, i32::from), digit, "{line}");
            assert_eq!(is_diacritic_type(unit), fields[4] == "true", "{line}");
            let nfkc = text(fields[5]);
            if is_diacritic_type(unit) {
                assert_eq!(diacritic_nfkc(unit), nfkc, "{line}");
            }
            if presentation_form_nfkc(unit).is_some() {
                assert_eq!(presentation_form_nfkc(unit), nfkc, "{line}");
            }
        }
        checked += 1;
    }
    assert!(checked > 10_000, "{checked}");
}
