//! `GlyphList.toUnicode` against the image (`glyphs.txt`, written by
//! `tests/fixtures/tika/generator/PdfFontDataVectors.java`): every listed
//! name through `LegacyPDFStreamEngine`'s list and the Zapf Dingbats list,
//! and tricky names through all three lists.

use super::super::test_support::{text, units};
use super::{GlyphList, adobe_glyph_list, text_extraction_glyph_list, zapf_dingbats};

/// A name field: itself, or `?` and an encoded string.
fn name(field: &str) -> String {
    match field.strip_prefix('?') {
        Some(encoded) => text(encoded).unwrap(),
        None => field.to_owned(),
    }
}

/// Checks one list's answer for a name.
fn check(list: &GlyphList, name: &str, expected: &str) {
    assert_eq!(list.to_unicode(name), text(expected), "{name:?}");
}

#[test]
fn glyph_lists_match_the_image() {
    let lists = [
        adobe_glyph_list(),
        text_extraction_glyph_list(),
        zapf_dingbats(),
    ];
    let mut checked = 0;
    let vectors = crate::tika::test_fixtures::text("pdf-font-data", "glyphs.txt");
    for line in vectors.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        match fields[0] {
            "size" => {
                let list = lists[fields[1].parse::<usize>().unwrap()];
                assert_eq!(list.name_to_unicode.len().to_string(), fields[2]);
            }
            "all" => {
                let name = name(fields[1]);
                check(lists[1], &name, fields[2]);
                check(lists[2], &name, fields[3]);
                checked += 2;
            }
            "name" => {
                // Names with lone surrogates cannot reach the port as `&str`.
                let Ok(name) = String::from_utf16(&units(fields[1]).unwrap()) else {
                    continue;
                };
                for (list, expected) in lists.iter().zip(&fields[2..]) {
                    check(list, &name, expected);
                    checked += 1;
                }
            }
            _ => panic!("{line}"),
        }
    }
    assert!(checked > 9000, "{checked}");
}
