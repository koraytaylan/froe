//! Unit tests of the normaliser's own invariants; its parity with the
//! pinned JDK is `tests/clean_room_wp1_unicode_tests.rs`.

use super::{
    Form, canonical_decomposition, combining_class, compose_pair, normalize, normalize_utf16,
};

#[test]
fn hangul_syllables_decompose_and_recompose_algorithmically() {
    assert_eq!(canonical_decomposition(0xAC00), Some(vec![0x1100, 0x1161]));
    assert_eq!(
        canonical_decomposition(0xAC01),
        Some(vec![0x1100, 0x1161, 0x11A8])
    );
    assert_eq!(compose_pair(0x1100, 0x1161), Some(0xAC00));
    assert_eq!(compose_pair(0xAC00, 0x11A8), Some(0xAC01));
    assert_eq!(compose_pair(0xAC01, 0x11A8), None);
    assert_eq!(normalize("\u{1100}\u{1161}\u{11A8}", Form::Nfc), "\u{AC01}");
}

#[test]
fn marks_are_ordered_and_composed() {
    assert_eq!(combining_class(0x0301), 230);
    assert_eq!(combining_class(0x0327), 202);
    assert_eq!(
        normalize("a\u{0301}\u{0327}", Form::Nfd),
        "a\u{0327}\u{0301}"
    );
    assert_eq!(normalize("\u{212B}", Form::Nfc), "\u{00C5}");
    assert_eq!(normalize("\u{FB01}", Form::Nfkc), "fi");
    assert_eq!(normalize("\u{FB01}", Form::Nfc), "\u{FB01}");
    // An excluded composition stays decomposed.
    assert_eq!(normalize("\u{0958}", Form::Nfc), "\u{0915}\u{093C}");
}

#[test]
fn unpaired_surrogates_pass_through_as_starters() {
    let units = [0x61, 0xD800, 0x0301, 0xDC00];
    assert_eq!(normalize_utf16(&units, Form::Nfc), units);
    assert_eq!(
        normalize_utf16(&[0x65, 0x0301, 0xDBFF], Form::Nfc),
        [0xE9, 0xDBFF]
    );
}
