//! The multi-byte charsets (spec part B): which decoder each uses, the
//! states of the shifting families, and the step tables they walk.
//!
//! Most multi-byte charsets are decoded by walking the step tables the
//! probe recorded (`data/multi-byte.tsv`, `data/gb18030.tsv`; see
//! [`super::trie`]). The tables cover the stateless families (double-byte,
//! EUC, HKSCS, IBM EUC, JIS X 0213, GB18030) completely. For the shifting
//! families (EBCDIC SO/SI, ISO-2022-JP, -CN and -KR) they cover every state
//! the probe entered by a prefix; this module says where each shift,
//! escape and step leads, as probed (`questions/wp4b.md`). `x-ISCII91`
//! and `x-JISAutoDetect` have their own decoders.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use super::decoder::DecodeLoop;
use super::iscii::Iscii;
use super::jis_auto::JisAutoDetect;
use super::steps::{Stateless, States, Steps};
use super::trie::{Cell, Trie};

const TABLES: &str = include_str!("data/multi-byte.tsv");
const GB18030: &str = include_str!("data/gb18030.tsv");

/// The parsed step tables, by charset, parsed when first used.
static TRIES: LazyLock<Mutex<HashMap<&'static str, &'static Trie>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The step tables of the charset `name`.
pub(super) fn trie(name: &'static str) -> &'static Trie {
    let mut tries = TRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    tries.entry(name).or_insert_with(|| {
        let text = if name == "GB18030" { GB18030 } else { TABLES };
        Box::leak(Box::new(Trie::parse(text, name)))
    })
}

/// A multi-byte family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    /// Step tables, no state.
    Stateless,
    /// EBCDIC with SO/SI double-byte mode.
    Ebcdic,
    /// ISO-2022-JP and its variants.
    Iso2022Jp,
    /// ISO-2022-CN and its variants.
    Iso2022Cn,
    /// ISO-2022-KR.
    Iso2022Kr,
    /// `x-ISCII91`.
    Iscii,
    /// `x-JISAutoDetect`.
    JisAutoDetect,
}

impl Family {
    /// The family of the multi-byte charset `name`, if it is one.
    pub(super) fn of(name: &str) -> Option<Self> {
        Some(match name {
            "x-IBM930" | "x-IBM933" | "x-IBM935" | "x-IBM937" | "x-IBM939" | "x-IBM1364" => {
                Self::Ebcdic
            }
            "ISO-2022-JP"
            | "ISO-2022-JP-2"
            | "x-windows-50220"
            | "x-windows-50221"
            | "x-windows-iso2022jp" => Self::Iso2022Jp,
            "ISO-2022-CN" | "x-ISO-2022-CN-CNS" | "x-ISO-2022-CN-GB" => Self::Iso2022Cn,
            "ISO-2022-KR" => Self::Iso2022Kr,
            "x-ISCII91" => Self::Iscii,
            "x-JISAutoDetect" => Self::JisAutoDetect,
            "Big5" | "Big5-HKSCS" | "EUC-JP" | "EUC-KR" | "GB18030" | "GB2312" | "GBK"
            | "JIS_X0212-1990" | "Shift_JIS" | "windows-31j" | "x-Big5-HKSCS-2001"
            | "x-Big5-Solaris" | "x-euc-jp-linux" | "x-EUC-TW" | "x-eucJP-Open" | "x-IBM1381"
            | "x-IBM1383" | "x-IBM29626C" | "x-IBM300" | "x-IBM33722" | "x-IBM834" | "x-IBM942"
            | "x-IBM942C" | "x-IBM943" | "x-IBM943C" | "x-IBM948" | "x-IBM949" | "x-IBM949C"
            | "x-IBM950" | "x-IBM964" | "x-IBM970" | "x-JIS0208" | "x-Johab" | "x-MS932_0213"
            | "x-MS950-HKSCS" | "x-MS950-HKSCS-XP" | "x-mswin-936" | "x-PCK" | "x-SJIS_0213"
            | "x-windows-949" | "x-windows-950" => Self::Stateless,
            _ => return None,
        })
    }

    /// A fresh decoder of this family for the charset `name`.
    pub(super) fn decoder(self, name: &'static str) -> Box<dyn DecodeLoop> {
        match self {
            Self::Stateless => Box::new(Steps::new(trie(name), Stateless)),
            Self::Ebcdic => Box::new(Steps::new(trie(name), Ebcdic::default())),
            Self::Iso2022Jp => Box::new(Steps::new(trie(name), Iso2022Jp::default())),
            Self::Iso2022Cn => Box::new(Steps::new(trie(name), Iso2022Cn::default())),
            Self::Iso2022Kr => Box::new(Steps::new(trie(name), Iso2022Kr::default())),
            Self::Iscii => Box::new(Iscii::default()),
            Self::JisAutoDetect => Box::new(JisAutoDetect::default()),
        }
    }
}

/// EBCDIC SO/SI: `0E` enters double-byte mode, `0F` leaves it (spec
/// §2.3.7).
#[derive(Default)]
struct Ebcdic {
    double: bool,
}

impl States for Ebcdic {
    fn state(&self) -> &'static str {
        if self.double { "so" } else { "initial" }
    }

    fn stepped(&mut self, step: &[u8], cell: Cell) {
        if let Cell::Shift { .. } = cell {
            self.double = match step {
                [0x0E] => true,
                [0x0F] => false,
                _ => panic!("unknown EBCDIC shift {step:02x?}"),
            };
        }
    }

    fn reset(&mut self) {
        self.double = false;
    }
}

/// The ISO-2022-JP modes (spec §2.3.12), by the probe's state names.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum JpMode {
    #[default]
    Ascii,
    Roman,
    Kana,
    Jis0208,
    Jis0212,
}

/// ISO-2022-JP: escapes select the mode; `0E` saves the mode and selects
/// half-width katakana, `0F` returns to the saved mode (probed: an escape
/// after `0E` changes the mode but not the saved one; a second `0E` saves
/// katakana).
#[derive(Default)]
struct Iso2022Jp {
    mode: JpMode,
    saved: JpMode,
}

impl States for Iso2022Jp {
    fn state(&self) -> &'static str {
        match self.mode {
            JpMode::Ascii => "initial",
            JpMode::Roman => "roman",
            JpMode::Kana => "kana",
            JpMode::Jis0208 => "j0208",
            JpMode::Jis0212 => "j0212",
        }
    }

    fn stepped(&mut self, step: &[u8], cell: Cell) {
        if let Cell::Shift { .. } = cell {
            self.mode = match step {
                [0x1B, 0x28, 0x42] => JpMode::Ascii,
                [0x1B, 0x28, 0x4A] => JpMode::Roman,
                [0x1B, 0x28, 0x49] => JpMode::Kana,
                [0x1B, 0x24, 0x40 | 0x42] => JpMode::Jis0208,
                [0x1B, 0x24, 0x28, 0x44] => JpMode::Jis0212,
                [0x0E] => {
                    self.saved = self.mode;
                    JpMode::Kana
                }
                [0x0F] => self.saved,
                _ => panic!("unknown ISO-2022-JP shift {step:02x?}"),
            };
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// ISO-2022-CN (spec §2.3.13): `0E`/`0F` shift; the shifted set is CNS
/// 11643 plane 1 after `ESC $ ) G` and GB 2312 after any other step that
/// starts with `ESC` (probed: designations, `ESC N`/`ESC O` characters and
/// malformed or unmappable escapes alike).
#[derive(Default)]
struct Iso2022Cn {
    shifted: bool,
    cns: bool,
}

impl States for Iso2022Cn {
    fn state(&self) -> &'static str {
        match (self.shifted, self.cns) {
            (false, _) => "initial",
            (true, false) => "so",
            (true, true) => "cnsso",
        }
    }

    fn stepped(&mut self, step: &[u8], cell: Cell) {
        if step.first() == Some(&0x1B) {
            self.cns = step == [0x1B, 0x24, 0x29, 0x47];
        }
        if let Cell::Shift { .. } = cell {
            match step {
                [0x0E] => self.shifted = true,
                [0x0F] => self.shifted = false,
                [0x1B, ..] => {}
                _ => panic!("unknown ISO-2022-CN shift {step:02x?}"),
            }
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// ISO-2022-KR (spec §2.3.13): `0E`/`0F` shift; `ESC $ ) C` changes
/// nothing.
#[derive(Default)]
struct Iso2022Kr {
    shifted: bool,
}

impl States for Iso2022Kr {
    fn state(&self) -> &'static str {
        if self.shifted { "so" } else { "initial" }
    }

    fn stepped(&mut self, step: &[u8], cell: Cell) {
        if let Cell::Shift { .. } = cell {
            match step {
                [0x0E] => self.shifted = true,
                [0x0F] => self.shifted = false,
                [0x1B, 0x24, 0x29, 0x43] => {}
                _ => panic!("unknown ISO-2022-KR shift {step:02x?}"),
            }
        }
    }

    fn reset(&mut self) {
        self.shifted = false;
    }
}
