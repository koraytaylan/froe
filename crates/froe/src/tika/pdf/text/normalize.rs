//! `PDFTextStripper.normalizeWord`, `handleDirection` and the list-item
//! patterns `isParagraphSeparation` matches.

use crate::tika::pdf::cos::PdfResult;

use super::bidi::handle_direction;
use super::strings::{reverse, trim};
use super::unicode::presentation_form_nfkc;

/// `normalizeWord(word)`: presentation forms in U+FB00–U+FDFF and
/// U+FE70–U+FEFF replaced by their NFKC (trimmed; reversed from U+FB1D
/// when longer than one unit; U+FDF2 after an alef spelled out), then
/// `handleDirection`.
pub(crate) fn normalize_word(word: &[u16]) -> PdfResult<Vec<u16>> {
    let mut builder: Option<Vec<u16>> = None;
    let mut start = 0;
    for (index, &unit) in word.iter().enumerate() {
        if (0xFB00..=0xFDFF).contains(&unit) || (0xFE70..=0xFEFF).contains(&unit) {
            let target = builder.get_or_insert_with(|| Vec::with_capacity(word.len() * 2));
            target.extend_from_slice(&word[start..index]);
            if unit == 0xFDF2
                && index > 0
                && (word[index - 1] == 0x0627 || word[index - 1] == 0xFE8D)
            {
                target.extend_from_slice(&[0x0644, 0x0644, 0x0647]);
            } else {
                let normalized = presentation_form_nfkc(unit)?;
                let normalized = trim(&normalized);
                if unit >= 0xFB1D && normalized.len() > 1 {
                    target.extend(reverse(normalized));
                } else {
                    target.extend_from_slice(normalized);
                }
            }
            start = index + 1;
        }
    }
    let result = match builder {
        None => word.to_vec(),
        Some(mut target) => {
            target.extend_from_slice(&word[start..]);
            target
        }
    };
    Ok(handle_direction(&result))
}

/// The index of the first of `LIST_ITEM_EXPRESSIONS` the whole text
/// matches (`matchPattern`), `None` when none does. Java's `\d` is ASCII.
pub(crate) fn list_item_pattern(text: &[u16]) -> Option<usize> {
    let patterns: [fn(&[u16]) -> bool; 10] = [
        |text| text == [u16::from(b'.')],
        |text| digits_then(text, b'.'),
        |text| {
            text.len() >= 3
                && text[0] == u16::from(b'[')
                && text[text.len() - 1] == u16::from(b']')
                && all_digits(&text[1..text.len() - 1])
        },
        |text| digits_then(text, b')'),
        |text| one_of_then(text, |unit| (0x41..=0x5A).contains(&unit), b'.'),
        |text| one_of_then(text, |unit| (0x61..=0x7A).contains(&unit), b'.'),
        |text| one_of_then(text, |unit| (0x41..=0x5A).contains(&unit), b')'),
        |text| one_of_then(text, |unit| (0x61..=0x7A).contains(&unit), b')'),
        |text| letters_then(text, b"IVXL"),
        |text| letters_then(text, b"ivxl"),
    ];
    patterns.iter().position(|matches| matches(text))
}

/// `[0-9]+` over the whole slice.
fn all_digits(text: &[u16]) -> bool {
    !text.is_empty() && text.iter().all(|&unit| (0x30..=0x39).contains(&unit))
}

/// `\d+` followed by `last`.
fn digits_then(text: &[u16], last: u8) -> bool {
    text.len() >= 2
        && text[text.len() - 1] == u16::from(last)
        && all_digits(&text[..text.len() - 1])
}

/// One unit of a class followed by `last`.
fn one_of_then(text: &[u16], class: fn(u16) -> bool, last: u8) -> bool {
    text.len() == 2 && class(text[0]) && text[1] == u16::from(last)
}

/// `[letters]+\.`.
fn letters_then(text: &[u16], letters: &[u8]) -> bool {
    text.len() >= 2
        && text[text.len() - 1] == u16::from(b'.')
        && text[..text.len() - 1]
            .iter()
            .all(|&unit| letters.iter().any(|&letter| u16::from(letter) == unit))
}
