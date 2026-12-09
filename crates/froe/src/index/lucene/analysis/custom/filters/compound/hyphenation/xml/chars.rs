//! Xerces' character classes: `XMLChar.CHARS` for XML 1.0 and
//! `XML11Char.XML11CHARS` for XML 1.1, as the image's JDK carries them
//! (`data/jdk/xml-chars.txt`).

use std::sync::OnceLock;

/// `MASK_VALID` / `MASK_XML11_VALID`.
const VALID: u8 = 0x01;
/// `MASK_NAME_START` / `MASK_XML11_NAME_START`.
const NAME_START: u8 = 0x04;
/// `MASK_NAME` / `MASK_XML11_NAME`.
const NAME: u8 = 0x08;
/// `MASK_CONTENT` / `MASK_XML11_CONTENT`.
const CONTENT: u8 = 0x20;
/// `MASK_XML11_CONTROL`.
const CONTROL: u8 = 0x10;

const TABLES: &str = include_str!("../../../../data/jdk/xml-chars.txt");

/// The two flag tables, one byte per BMP unit.
struct Flags {
    xml10: Vec<u8>,
    xml11: Vec<u8>,
}

fn flags() -> &'static Flags {
    static FLAGS: OnceLock<Flags> = OnceLock::new();
    FLAGS.get_or_init(|| {
        let mut runs: [Vec<(usize, u8)>; 2] = [Vec::new(), Vec::new()];
        for line in TABLES.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split('\t');
            let (Some(table), Some(start), Some(value)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let (Ok(start), Ok(value)) = (
                usize::from_str_radix(start, 16),
                u8::from_str_radix(value, 16),
            ) else {
                continue;
            };
            runs[usize::from(table == "xml11")].push((start, value));
        }
        let expand = |runs: &[(usize, u8)]| {
            let mut table = vec![0_u8; 0x1_0000];
            for (index, &(start, value)) in runs.iter().enumerate() {
                let end = runs.get(index + 1).map_or(0x1_0000, |&(next, _)| next);
                table[start..end].fill(value);
            }
            table
        };
        Flags {
            xml10: expand(&runs[0]),
            xml11: expand(&runs[1]),
        }
    })
}

/// The flags of one BMP unit under the version's table.
fn flag(unit: u16, xml11: bool) -> u8 {
    let flags = flags();
    let table = if xml11 { &flags.xml11 } else { &flags.xml10 };
    table[usize::from(unit)]
}

/// A name start character: XML 1.0 by unit; XML 1.1 also a supplementary
/// character below U+F0000, given its two units.
pub(super) fn name_start_length(first: u16, second: Option<u16>, xml11: bool) -> usize {
    if flag(first, xml11) & NAME_START != 0 {
        return 1;
    }
    usize::from(xml11 && supplementary_name(first, second)) * 2
}

/// A name character, as [`name_start_length`].
pub(super) fn name_length(first: u16, second: Option<u16>, xml11: bool) -> usize {
    if flag(first, xml11) & NAME != 0 {
        return 1;
    }
    usize::from(xml11 && supplementary_name(first, second)) * 2
}

/// `isXML11NameHighSurrogate` with a low surrogate after it: U+10000 to
/// U+EFFFF.
fn supplementary_name(first: u16, second: Option<u16>) -> bool {
    (0xD800..=0xDB7F).contains(&first) && second.is_some_and(|low| (0xDC00..=0xDFFF).contains(&low))
}

/// `isXML11ValidLiteral` (XML 1.1) or `XMLChar.isValid` for one BMP unit,
/// surrogates excluded: what may appear as itself.
pub(super) fn is_valid_literal(unit: u16, xml11: bool) -> bool {
    let flags = flag(unit, xml11);
    flags & VALID != 0 && (!xml11 || flags & CONTROL == 0)
}

/// `isXML11Valid`, which a character reference or an internal entity's
/// replacement text may carry: the restricted controls included.
pub(super) fn is_valid_reference(point: u32, xml11: bool) -> bool {
    match u16::try_from(point) {
        Ok(unit) if !(0xD800..=0xDFFF).contains(&unit) => flag(unit, xml11) & VALID != 0,
        Ok(_) => false,
        Err(_) => point <= 0x10_FFFF,
    }
}

/// `isContent` / `isXML11Content` for one BMP unit: what a content scan
/// runs over, surrogates excluded.
pub(super) fn is_content(unit: u16, xml11: bool) -> bool {
    flag(unit, xml11) & CONTENT != 0
}

/// `isNCNameStart` / `isXML11NCNameStart`: a name start that is not a
/// colon; in XML 1.1 a high surrogate of a name character too.
pub(super) fn is_local_name_start(unit: u16, xml11: bool) -> bool {
    if unit == u16::from(b':') {
        return false;
    }
    flag(unit, xml11) & NAME_START != 0 || xml11 && (0xD800..=0xDB7F).contains(&unit)
}
