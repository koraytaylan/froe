//! `java.io.Reader` as a token stream's input, and the char filters'
//! offset correction.
//!
//! The ported char filters are readers over readers, exactly as Lucene's:
//! a tokenizer pulls in its own buffer sizes, and a filter builds its
//! offset-correction map as it is read. A correction asked for before the
//! filter has read far enough sees a shorter map, so the filters are not
//! applied eagerly to the whole value — the pull order is part of the
//! output.

use super::error::AnalysisResult;

/// A `Reader`, plus `CharFilter.correctOffset` for the filters among them.
pub(crate) trait CharStream {
    /// `read(buffer, 0, buffer.len())`: how many units were read, or `None`
    /// for Java's `-1` at the end of the input.
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>>;

    /// `read()`: one unit, or `None` at the end. `Reader.read()`'s own body
    /// reads a one-unit array.
    fn read_unit(&mut self) -> AnalysisResult<Option<u16>> {
        let mut unit = [0u16; 1];
        Ok(self.read(&mut unit)?.map(|_| unit[0]))
    }

    /// `CharFilter.correctOffset`; a plain reader corrects nothing.
    fn correct_offset(&self, offset: i32) -> i32 {
        offset
    }

    /// `close()`.
    fn close(&mut self) -> AnalysisResult<()> {
        Ok(())
    }
}

/// `Analyzer`'s `ReusableStringReader`, which is what a field's string
/// value reaches the chain through.
pub(crate) struct StringReader {
    units: Vec<u16>,
    position: usize,
}

impl StringReader {
    /// A reader over `units`.
    pub(crate) fn new(units: Vec<u16>) -> Self {
        Self { units, position: 0 }
    }
}

impl CharStream for StringReader {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        if self.position >= self.units.len() {
            return Ok(None);
        }
        let count = buffer.len().min(self.units.len() - self.position);
        buffer[..count].copy_from_slice(&self.units[self.position..self.position + count]);
        self.position += count;
        Ok(Some(count))
    }

    fn close(&mut self) -> AnalysisResult<()> {
        // "this prevents NPE when reading after close!"
        self.position = self.units.len();
        Ok(())
    }
}

/// `BaseCharFilter`'s correction map: at each recorded output offset, the
/// cumulative difference to add to reach the input offset.
#[derive(Default)]
pub(crate) struct OffsetCorrections {
    offsets: Vec<i32>,
    differences: Vec<i32>,
}

impl OffsetCorrections {
    /// `BaseCharFilter.correct`, binary search and all — including its
    /// behaviour on a map that is not ascending, which a filter can build
    /// with assertions off.
    pub(crate) fn correct(&self, offset: i32) -> i32 {
        if self.offsets.is_empty() || offset < self.offsets[0] {
            return offset;
        }
        let last = self.offsets.len() - 1;
        if offset >= self.offsets[last] {
            return offset.wrapping_add(self.differences[last]);
        }
        let mut high = last as i64;
        let mut low = 0i64;
        let mut middle = 0usize;
        while high >= low {
            middle = ((low + high) as u64 >> 1) as usize;
            match offset.cmp(&self.offsets[middle]) {
                std::cmp::Ordering::Less => high = middle as i64 - 1,
                std::cmp::Ordering::Greater => low = middle as i64 + 1,
                std::cmp::Ordering::Equal => return offset.wrapping_add(self.differences[middle]),
            }
        }
        if offset < self.offsets[middle] {
            if middle == 0 {
                offset
            } else {
                offset.wrapping_add(self.differences[middle - 1])
            }
        } else {
            offset.wrapping_add(self.differences[middle])
        }
    }

    /// `getLastCumulativeDiff()`.
    pub(crate) fn last_cumulative_difference(&self) -> i32 {
        self.differences.last().copied().unwrap_or(0)
    }

    /// `addOffCorrectMap`: a new entry, or an overwrite of the last one when
    /// it is at the same offset.
    pub(crate) fn add(&mut self, offset: i32, cumulative_difference: i32) {
        if self.offsets.last() == Some(&offset) {
            if let Some(last) = self.differences.last_mut() {
                *last = cumulative_difference;
            }
        } else {
            self.offsets.push(offset);
            self.differences.push(cumulative_difference);
        }
    }
}

/// `CharFilter.correctOffset` for a filter over `input`: its own
/// correction, then the input's.
pub(crate) fn chain_correction(own: i32, input: &dyn CharStream) -> i32 {
    input.correct_offset(own)
}
