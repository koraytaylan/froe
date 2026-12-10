//! The two resources JDK 21's Thai word break iterator is built from, and
//! their decoding.
//!
//! `BreakIterator.getWordInstance(new Locale("th"))` on the image's JDK
//! 21.0.10 is a `sun.text.DictionaryBasedBreakIterator` over two
//! resources of the `jdk.localedata` module, copied byte for byte out of
//! the image's own module image by `ThaiBreakData.java` (kept in
//! `tests/fixtures/lucene-custom-analysis/`):
//!
//! * `sun/text/resources/ext/WordBreakIteratorData_th`, sha256
//!   `c295e2797a3cb07074c9f84a5b59fccf7328ca595659f8cfa5be46226b97b710`:
//!   the rule tables (`RuleBasedBreakIterator.setupTables`);
//! * `sun/text/resources/ext/thai_dict`, sha256
//!   `c5129c3875aecbdf860005efb4a720d94eddbd19e5ea63bbc1f0d378a9482e7a`:
//!   the word dictionary (`BreakDictionary.setupDictionary`).
//!
//! Both are big-endian, as `ByteBuffer` reads them. The decoding follows
//! the layout those two methods (and `CompactByteArray`,
//! `SupplementaryCharacterData`) read — `OpenJDK` `jdk-21.0.10-ga`,
//! `src/java.base/share/classes/sun/text/`.

use std::sync::OnceLock;

/// `RuleBasedBreakIterator.IGNORE`.
pub(super) const IGNORE: i32 = -1;

/// A big-endian reader that fails instead of underflowing.
struct Cursor<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn short(&mut self) -> Option<i16> {
        self.take(2)
            .map(|bytes| i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn int(&mut self) -> Option<i32> {
        self.take(4)
            .map(|bytes| i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn length(&mut self) -> Option<usize> {
        usize::try_from(self.int()?).ok()
    }

    fn shorts(&mut self, count: usize) -> Option<Vec<i16>> {
        (0..count).map(|_| self.short()).collect()
    }

    fn ints(&mut self, count: usize) -> Option<Vec<i32>> {
        (0..count).map(|_| self.int()).collect()
    }

    fn signed_bytes(&mut self, count: usize) -> Option<Vec<i8>> {
        self.take(count)
            .map(|bytes| bytes.iter().map(|&byte| byte as i8).collect())
    }
}

/// `CompactByteArray`: a BMP map in 512 blocks of 128.
pub(super) struct CompactByteArray {
    indices: Vec<i16>,
    values: Vec<i8>,
}

impl CompactByteArray {
    /// `elementAt(char)`.
    pub(super) fn element_at(&self, unit: u16) -> i8 {
        let block = (self.indices[usize::from(unit >> 7)] as u16) as usize;
        self.values
            .get(block + usize::from(unit & 0x7f))
            .copied()
            .unwrap_or(IGNORE as i8)
    }
}

/// `SupplementaryCharacterData`: ranges above the BMP, each entry
/// `start << 8 | value`.
pub(super) struct SupplementaryCharacterData {
    table: Vec<i32>,
}

impl SupplementaryCharacterData {
    /// `getValue(codePoint)`: the binary search of the Java class, with
    /// a bound on its otherwise unbounded loop (never reached on the
    /// JDK's own data, whose last entry starts past U+10FFFF).
    pub(super) fn value(&self, point: u32) -> i32 {
        let point = point as i32;
        let (mut low, mut high) = (0usize, self.table.len().saturating_sub(1));
        for _ in 0..64 {
            let middle = usize::midpoint(low, high);
            let (Some(&start), Some(&end)) = (self.table.get(middle), self.table.get(middle + 1))
            else {
                return IGNORE;
            };
            if point < start >> 8 {
                high = middle;
            } else if point > (end >> 8) - 1 {
                low = middle;
            } else {
                let value = start & 0xff;
                return if value == 0xff { IGNORE } else { value };
            }
        }
        IGNORE
    }
}

/// The rule tables of `RuleBasedBreakIterator`, with the dictionary
/// category flags `DictionaryBasedBreakIterator` takes from their
/// additional data.
pub(super) struct RuleTables {
    pub(super) state_table: Vec<i16>,
    pub(super) backwards_state_table: Vec<i16>,
    pub(super) end_states: Vec<bool>,
    pub(super) lookahead_states: Vec<bool>,
    pub(super) categories: CompactByteArray,
    pub(super) supplementary_categories: SupplementaryCharacterData,
    pub(super) category_count: usize,
    pub(super) dictionary_categories: Vec<bool>,
}

/// The `BIdata\0` label and version 1.
const LABEL: &[u8; 8] = b"BIdata\0\x01";

fn decode_rules(bytes: &[u8]) -> Option<RuleTables> {
    let mut cursor = Cursor { bytes, at: 0 };
    if cursor.take(8)? != LABEL {
        return None;
    }
    let length = cursor.length()?;
    if cursor.at + length != bytes.len() {
        return None;
    }
    let state_length = cursor.length()?;
    let backwards_length = cursor.length()?;
    let end_length = cursor.length()?;
    let lookahead_length = cursor.length()?;
    let bmp_length = cursor.length()?;
    let supplementary_length = cursor.length()?;
    let additional_length = cursor.length()?;
    let _checksum = cursor.take(8)?;
    let state_table = cursor.shorts(state_length)?;
    let backwards_state_table = cursor.shorts(backwards_length)?;
    let end_states = cursor
        .take(end_length)?
        .iter()
        .map(|&byte| byte == 1)
        .collect::<Vec<_>>();
    let lookahead_states = cursor
        .take(lookahead_length)?
        .iter()
        .map(|&byte| byte == 1)
        .collect();
    let indices = cursor.shorts(512)?;
    let values = cursor.signed_bytes(bmp_length)?;
    let supplementary = cursor.ints(supplementary_length)?;
    let dictionary_categories = cursor
        .take(additional_length)?
        .iter()
        .map(|&byte| byte == 1)
        .collect();
    let category_count = state_table.len().checked_div(end_states.len())?;
    Some(RuleTables {
        state_table,
        backwards_state_table,
        end_states,
        lookahead_states,
        categories: CompactByteArray { indices, values },
        supplementary_categories: SupplementaryCharacterData {
            table: supplementary,
        },
        category_count,
        dictionary_categories,
    })
}

/// `BreakDictionary`: a state machine over dictionary columns, stored as
/// a sparse row-compressed table.
pub(super) struct BreakDictionary {
    columns: CompactByteArray,
    supplementary_columns: SupplementaryCharacterData,
    column_count: usize,
    table: Vec<i16>,
    row_index: Vec<i16>,
    row_index_flags: Vec<i32>,
    row_index_flags_index: Vec<i16>,
    row_index_shifts: Vec<i8>,
}

impl BreakDictionary {
    /// `getNextStateFromCharacter(row, ch)`.
    pub(super) fn next_state_from_character(&self, row: i32, point: u32) -> i32 {
        let column = if point < 0x1_0000 {
            i32::from(self.columns.element_at(point as u16))
        } else {
            self.supplementary_columns.value(point)
        };
        self.next_state(row, column)
    }

    /// `getNextState(row, col)`; an index outside the tables reads as an
    /// unpopulated cell.
    pub(super) fn next_state(&self, row: i32, column: i32) -> i32 {
        let Ok(row) = usize::try_from(row) else {
            return 0;
        };
        if !self.is_populated(row, column) {
            return 0;
        }
        let (Some(&base), Some(&shift)) = (self.row_index.get(row), self.row_index_shifts.get(row))
        else {
            return 0;
        };
        let cell =
            i64::from(base) * self.column_count as i64 + i64::from(column) + i64::from(shift);
        usize::try_from(cell)
            .ok()
            .and_then(|cell| self.table.get(cell))
            .map_or(0, |&state| i32::from(state))
    }

    /// `cellIsPopulated(row, col)`.
    fn is_populated(&self, row: usize, column: i32) -> bool {
        let Some(&flags_index) = self.row_index_flags_index.get(row) else {
            return false;
        };
        if flags_index < 0 {
            return column == -i32::from(flags_index);
        }
        let word = i64::from(flags_index) + i64::from(column >> 5);
        let flags = usize::try_from(word)
            .ok()
            .and_then(|word| self.row_index_flags.get(word))
            .copied()
            .unwrap_or(0);
        flags & (1 << (column & 0x1f)) != 0
    }
}

fn decode_dictionary(bytes: &[u8]) -> Option<BreakDictionary> {
    let mut cursor = Cursor { bytes, at: 0 };
    if cursor.int()? != 1 {
        return None;
    }
    let length = cursor.length()?;
    if cursor.at + length != bytes.len() {
        return None;
    }
    let count = cursor.length()?;
    let indices = cursor.shorts(count)?;
    let count = cursor.length()?;
    let values = cursor.signed_bytes(count)?;
    let column_count = cursor.length()?;
    let _column_group_count = cursor.int()?;
    let count = cursor.length()?;
    let row_index = cursor.shorts(count)?;
    let count = cursor.length()?;
    let row_index_flags_index = cursor.shorts(count)?;
    let count = cursor.length()?;
    let row_index_flags = cursor.ints(count)?;
    let count = cursor.length()?;
    let row_index_shifts = cursor.signed_bytes(count)?;
    let count = cursor.length()?;
    let table = cursor.shorts(count)?;
    let count = cursor.length()?;
    let supplementary = cursor.ints(count)?;
    if indices.len() != 512 {
        return None;
    }
    Some(BreakDictionary {
        columns: CompactByteArray { indices, values },
        supplementary_columns: SupplementaryCharacterData {
            table: supplementary,
        },
        column_count,
        table,
        row_index,
        row_index_flags,
        row_index_flags_index,
        row_index_shifts,
    })
}

/// The decoded rule tables, with the dictionary of a
/// `DictionaryBasedBreakIterator`; `None` for a plain
/// `RuleBasedBreakIterator`.
pub(super) struct ThaiBreakData {
    pub(super) rules: RuleTables,
    pub(super) dictionary: Option<BreakDictionary>,
}

static DATA: OnceLock<Option<ThaiBreakData>> = OnceLock::new();

/// The Thai break data, decoded once; `None` only if the embedded bytes
/// were not what the JDK ships.
pub(super) fn thai_break_data() -> Option<&'static ThaiBreakData> {
    DATA.get_or_init(|| {
        Some(ThaiBreakData {
            rules: decode_rules(include_bytes!(
                "../../data/jdk/thai/WordBreakIteratorData_th"
            ))?,
            dictionary: Some(decode_dictionary(include_bytes!(
                "../../data/jdk/thai/thai_dict"
            ))?),
        })
    })
    .as_ref()
}

static WORD_DATA: OnceLock<Option<ThaiBreakData>> = OnceLock::new();

/// The base word break data, decoded once: `java.base`'s
/// `sun/text/resources/WordBreakIteratorData` (18884 bytes, sha256
/// `5357c31b14c2c32cf958131c80991e8fd91b5dc1a36e6da365bc3e795bcc2c94`),
/// copied out of the image's JDK by `WordBreakData.java`. Every locale
/// without break data of its own — `fr_FR`, `nl_NL` and the root locale
/// on the image — gets a `RuleBasedBreakIterator` over it.
///
/// # Panics
///
/// Never: the embedded bytes are the JDK's, which decode (the Thai
/// module's tests run every iterator over them).
pub(super) fn word_break_data() -> &'static ThaiBreakData {
    WORD_DATA
        .get_or_init(|| {
            Some(ThaiBreakData {
                rules: decode_rules(include_bytes!("../../data/jdk/WordBreakIteratorData"))?,
                dictionary: None,
            })
        })
        .as_ref()
        .expect("the JDK's base word break data decodes")
}
