//! `sun.text.BreakDictionary`: the Thai word list as a compressed trie,
//! read from `thai_dict` as `setupDictionary` reads it.
//!
//! The trie is a state machine. A character maps to a column (through a
//! `CompactByteArray`, or a supplementary run table above the BMP); a row
//! is a state; a cell is populated when the row's flag bits say so — or,
//! for a row with a single populated column, when the column is the
//! negated flag index. An unpopulated cell is state 0, which is both the
//! root and the "no word continues this way" state; -1 marks the end of a
//! word, and column 0 is the end-of-word column.

use super::tables::{CompactByteArray, Reader, SupplementaryTable};

/// `BreakDictionary.supportedVersion`.
const SUPPORTED_VERSION: i32 = 1;

/// The decoded dictionary.
#[derive(Debug)]
pub(super) struct Dictionary {
    columns: CompactByteArray,
    supplementary_columns: SupplementaryTable,
    column_count: usize,
    table: Vec<i16>,
    row_index: Vec<i16>,
    row_flags: Vec<i32>,
    row_flags_index: Vec<i16>,
    row_shifts: Vec<i8>,
}

impl Dictionary {
    /// Reads a dictionary file.
    pub(super) fn parse(bytes: &[u8]) -> Self {
        let mut reader = Reader::new(bytes);
        assert_eq!(reader.int(), SUPPORTED_VERSION, "unsupported dictionary");
        let length = reader.length();
        assert_eq!(reader.remaining(), length, "Dictionary size is wrong");

        let count = reader.length();
        let column_indices = reader.shorts(count);
        let count = reader.length();
        let column_values = reader.signed_bytes(count);
        let column_count = reader.length();
        let _column_groups = reader.int();
        let count = reader.length();
        let row_index = reader.shorts(count);
        let count = reader.length();
        let row_flags_index = reader.shorts(count);
        let count = reader.length();
        let row_flags = reader.ints(count);
        let count = reader.length();
        let row_shifts = reader.signed_bytes(count);
        let count = reader.length();
        let table = reader.shorts(count);
        let count = reader.length();
        let supplementary = reader.ints(count);
        assert_eq!(reader.position(), bytes.len(), "trailing dictionary data");

        Self {
            columns: CompactByteArray::new(column_indices, column_values),
            supplementary_columns: SupplementaryTable::new(supplementary),
            column_count,
            table,
            row_index,
            row_flags,
            row_flags_index,
            row_shifts,
        }
    }

    /// `getNextStateFromCharacter(row, ch)`.
    pub(super) fn next_state_for(&self, row: i32, point: u32) -> i32 {
        let column = if point < 0x1_0000 {
            self.columns.element_at(point as u16)
        } else {
            self.supplementary_columns.value(point)
        };
        self.next_state(row, column)
    }

    /// `getNextState(row, col)`.
    pub(super) fn next_state(&self, row: i32, column: i32) -> i32 {
        if !self.is_populated(row, column) {
            return 0;
        }
        let row = row as usize;
        let stored_row = i32::from(self.row_index[row]);
        let shifted = column + i32::from(self.row_shifts[row]);
        let cell = stored_row as usize * self.column_count + shifted as usize;
        i32::from(self.table[cell])
    }

    /// `cellIsPopulated(row, col)`.
    fn is_populated(&self, row: i32, column: i32) -> bool {
        let flags_index = i32::from(self.row_flags_index[row as usize]);
        if flags_index < 0 {
            return column == -flags_index;
        }
        let flags = self.row_flags[(flags_index + (column >> 5)) as usize];
        flags & (1 << (column & 0x1f)) != 0
    }
}
