//! libjpeg 6b's Huffman entropy decoders: sequential (`jdhuff.c`) and
//! progressive (`jdphuff.c`), with their shared bit reader — a port of the
//! Independent JPEG Group's release 6b (IJG licence, see `THIRD-PARTY.md`).
//! The image's JDK bundles the same code; its copies differ from 6b only in
//! how the `extend_offset` table is spelled, not in its values.
//!
//! Nothing here fails: corrupt data only warns (`JWRN_HUFF_BAD_CODE`,
//! `JWRN_HIT_MARKER`). A marker inside the entropy data stops the reader:
//! it pads with zero bits, sets `insufficient_data`, and every later MCU of
//! the scan (but a DC refinement, which never checks) decodes nothing.
//! The bit buffer is libjpeg's 32-bit `INT32`, filled to at least 25 bits.

use super::markers::NATURAL_ORDER;
use super::native::{Decompress, HuffmanTable, library_error};
use crate::tika::pdf::cos::PdfResult;

/// `MIN_GET_BITS`.
const MINIMUM_BITS: i32 = 25;
/// `HUFF_LOOKAHEAD`.
const LOOKAHEAD: i32 = 8;

/// `d_derived_tbl`.
#[derive(Clone, Debug)]
pub(super) struct DerivedTable {
    /// `maxcode[1..=17]`.
    maximum_code: [i32; 18],
    /// `valoffset[1..=16]`.
    value_offset: [i32; 17],
    /// `look_nbits`.
    lookahead_length: [u8; 256],
    /// `look_sym`.
    lookahead_symbol: [u8; 256],
    /// The table's `huffval`.
    values: [u8; 256],
}

/// `JERR_BAD_HUFF_TABLE`.
fn bad_table() -> crate::tika::pdf::cos::PdfError {
    library_error("Bogus Huffman table definition".to_owned())
}

/// `jpeg_make_d_derived_tbl`.
pub(super) fn derive_table(
    decompress: &Decompress<'_>,
    is_dc: bool,
    number: i32,
) -> PdfResult<DerivedTable> {
    let missing = || library_error(format!("Huffman table 0x{number:02x} was not defined"));
    let slot = usize::try_from(number)
        .ok()
        .filter(|&slot| slot < 4)
        .ok_or_else(missing)?;
    let tables = if is_dc {
        &decompress.dc_tables
    } else {
        &decompress.ac_tables
    };
    let table: &HuffmanTable = tables[slot].as_ref().ok_or_else(missing)?;
    let mut sizes: Vec<i32> = Vec::with_capacity(257);
    for (length, &bit_count) in table.bits.iter().enumerate().skip(1) {
        let count = usize::from(bit_count);
        if sizes.len() + count > 256 {
            return Err(bad_table());
        }
        sizes.extend(std::iter::repeat_n(length as i32, count));
    }
    let codes = canonical_codes(&sizes)?;
    let mut derived = DerivedTable {
        maximum_code: [-1; 18],
        value_offset: [0; 17],
        lookahead_length: [0; 256],
        lookahead_symbol: [0; 256],
        values: table.values,
    };
    let mut position = 0usize;
    for (length, &bit_count) in table.bits.iter().enumerate().skip(1) {
        let count = usize::from(bit_count);
        if count > 0 {
            derived.value_offset[length] = position as i32 - codes[position] as i32;
            position += count;
            derived.maximum_code[length] = codes[position - 1] as i32;
        }
    }
    derived.maximum_code[17] = 0xfffff;
    fill_lookahead(&mut derived, table, &codes);
    if is_dc
        && table.values[..sizes.len()]
            .iter()
            .any(|&symbol| symbol > 15)
    {
        return Err(bad_table());
    }
    Ok(derived)
}

/// The canonical codes for the code lengths, or `JERR_BAD_HUFF_TABLE` for
/// an over-subscribed length.
fn canonical_codes(sizes: &[i32]) -> PdfResult<Vec<u32>> {
    let mut codes = Vec::with_capacity(sizes.len());
    let mut code = 0u32;
    let mut size = sizes.first().copied().unwrap_or(0);
    let mut position = 0usize;
    while position < sizes.len() {
        while position < sizes.len() && sizes[position] == size {
            codes.push(code);
            code += 1;
            position += 1;
        }
        if i64::from(code) >= 1i64 << size {
            return Err(bad_table());
        }
        code <<= 1;
        size += 1;
    }
    Ok(codes)
}

/// The 8-bit lookahead tables.
fn fill_lookahead(derived: &mut DerivedTable, table: &HuffmanTable, codes: &[u32]) {
    let mut position = 0usize;
    for length in 1..=LOOKAHEAD as usize {
        for _ in 0..table.bits[length] {
            let shift = LOOKAHEAD as usize - length;
            let first = (codes[position] as usize) << shift;
            for lookahead in first..first + (1 << shift) {
                if let Some(slot) = derived.lookahead_length.get_mut(lookahead) {
                    *slot = length as u8;
                    derived.lookahead_symbol[lookahead] = table.values[position];
                }
            }
            position += 1;
        }
    }
}

/// Which decoder a scan uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `decode_mcu` (`jdhuff.c`).
    Sequential,
    /// `decode_mcu_DC_first`.
    DcFirst,
    /// `decode_mcu_AC_first`.
    AcFirst,
    /// `decode_mcu_DC_refine`.
    DcRefine,
    /// `decode_mcu_AC_refine`.
    AcRefine,
}

/// The bit reader (`bitread_perm_state`) and `insufficient_data`.
#[derive(Debug, Default)]
struct BitReader {
    /// `get_buffer`.
    buffer: u32,
    /// `bits_left`.
    bits_left: i32,
    /// `insufficient_data`.
    insufficient: bool,
}

impl BitReader {
    /// `jpeg_fill_bit_buffer`.
    fn fill(&mut self, decompress: &mut Decompress<'_>, wanted: i32) {
        if decompress.frame.unread_marker == 0 {
            while self.bits_left < MINIMUM_BITS {
                let mut byte = decompress.source_byte();
                if byte == 0xff {
                    loop {
                        byte = decompress.source_byte();
                        if byte != 0xff {
                            break;
                        }
                    }
                    if byte != 0 {
                        decompress.frame.unread_marker = i32::from(byte);
                        self.pad(wanted);
                        return;
                    }
                    byte = 0xff;
                }
                self.buffer = (self.buffer << 8) | u32::from(byte);
                self.bits_left += 8;
            }
            return;
        }
        self.pad(wanted);
    }

    /// The zero bits that stand in for data past a marker.
    fn pad(&mut self, wanted: i32) {
        if wanted > self.bits_left {
            self.insufficient = true;
            self.buffer <<= MINIMUM_BITS - self.bits_left;
            self.bits_left = MINIMUM_BITS;
        }
    }

    /// `CHECK_BIT_BUFFER` then `GET_BITS`.
    fn read_bits(&mut self, decompress: &mut Decompress<'_>, count: i32) -> i32 {
        if self.bits_left < count {
            self.fill(decompress, count);
        }
        self.bits_left -= count;
        ((self.buffer >> self.bits_left) & ((1u32 << count) - 1)) as i32
    }

    /// `HUFF_DECODE`.
    fn decode_symbol(&mut self, decompress: &mut Decompress<'_>, table: &DerivedTable) -> i32 {
        let mut minimum = LOOKAHEAD + 1;
        if self.bits_left < LOOKAHEAD {
            self.fill(decompress, 0);
            if self.bits_left < LOOKAHEAD {
                minimum = 1;
            }
        }
        if minimum != 1 {
            let look = ((self.buffer >> (self.bits_left - LOOKAHEAD)) & 0xff) as usize;
            let length = i32::from(table.lookahead_length[look]);
            if length != 0 {
                self.bits_left -= length;
                return i32::from(table.lookahead_symbol[look]);
            }
        }
        self.decode_slow(decompress, table, minimum)
    }

    /// `jpeg_huff_decode`: 0 (a warning) for a code longer than 16 bits.
    fn decode_slow(
        &mut self,
        decompress: &mut Decompress<'_>,
        table: &DerivedTable,
        minimum: i32,
    ) -> i32 {
        let mut length = minimum as usize;
        let mut code = self.read_bits(decompress, minimum);
        while code > table.maximum_code[length] {
            code = (code << 1) | self.read_bits(decompress, 1);
            length += 1;
        }
        if length > 16 {
            return 0;
        }
        // A code at most `maxcode[l]` indexes a defined symbol.
        table.values[(code + table.value_offset[length]) as usize & 0xff].into()
    }

    /// `GET_BITS(s)` then `HUFF_EXTEND`.
    fn receive_extend(&mut self, decompress: &mut Decompress<'_>, size: i32) -> i32 {
        let value = self.read_bits(decompress, size);
        if value < 1 << (size - 1) {
            value + ((-1) << size) + 1
        } else {
            value
        }
    }
}

/// The entropy decoder of one scan.
#[derive(Debug)]
pub(super) struct Entropy {
    /// Which decoder the scan uses.
    mode: Mode,
    /// The bit reader.
    bits: BitReader,
    /// `restarts_to_go`.
    restarts_to_go: u32,
    /// `last_dc_val`, per scan component.
    last_dc: [i32; 4],
    /// `EOBRUN`.
    end_of_band_run: u32,
    /// The DC table of each scan component (sequential, DC first).
    dc_tables: Vec<Option<DerivedTable>>,
    /// The AC table of each scan component (sequential, AC scans).
    ac_tables: Vec<Option<DerivedTable>>,
    /// `MCU_membership`: each MCU block's scan component.
    membership: Vec<usize>,
    /// `Ss`.
    spectral_start: usize,
    /// `Se`.
    spectral_end: usize,
    /// `Al`.
    approximation_low: i32,
}

impl Entropy {
    /// `start_pass_huff_decoder` / `start_pass_phuff_decoder` for the
    /// current scan.
    pub(super) fn start_pass(
        decompress: &mut Decompress<'_>,
        membership: Vec<usize>,
    ) -> PdfResult<Self> {
        let mode = if decompress.frame.progressive {
            progressive_mode(decompress)?
        } else {
            Mode::Sequential
        };
        let mut dc_tables = Vec::with_capacity(decompress.scan.components.len());
        let mut ac_tables = Vec::with_capacity(decompress.scan.components.len());
        for &index in &decompress.scan.components {
            let component = &decompress.frame.components.as_deref().unwrap_or(&[])[index];
            let (dc_number, ac_number) = (component.dc_table_number, component.ac_table_number);
            let dc = if matches!(mode, Mode::Sequential | Mode::DcFirst) {
                Some(derive_table(decompress, true, dc_number)?)
            } else {
                None
            };
            let ac = if matches!(mode, Mode::Sequential | Mode::AcFirst | Mode::AcRefine) {
                Some(derive_table(decompress, false, ac_number)?)
            } else {
                None
            };
            dc_tables.push(dc);
            ac_tables.push(ac);
        }
        Ok(Self {
            mode,
            bits: BitReader::default(),
            restarts_to_go: decompress.frame.restart_interval,
            last_dc: [0; 4],
            end_of_band_run: 0,
            dc_tables,
            ac_tables,
            membership,
            spectral_start: decompress.scan.spectral_start as usize,
            spectral_end: decompress.scan.spectral_end as usize,
            approximation_low: decompress.scan.approximation_low,
        })
    }

    /// Whether the bit reader hit a marker with no restart interval to resume from.
    pub(super) fn is_exhausted(&self, decompress: &Decompress<'_>) -> bool {
        self.bits.insufficient && decompress.frame.restart_interval == 0
    }

    /// `decode_mcu` for the scan's decoder over the MCU's blocks.
    pub(super) fn decode_mcu(&mut self, decompress: &mut Decompress<'_>, blocks: &mut [[i16; 64]]) {
        if decompress.frame.restart_interval != 0 && self.restarts_to_go == 0 {
            self.process_restart(decompress);
        }
        if self.bits.insufficient {
            self.restarts_to_go = self.restarts_to_go.wrapping_sub(1);
            return;
        }
        match self.mode {
            Mode::DcRefine => self.decode_dc_refine(decompress, blocks),
            Mode::Sequential => self.decode_sequential(decompress, blocks),
            Mode::DcFirst => self.decode_dc_first(decompress, blocks),
            Mode::AcFirst => self.decode_ac_first(decompress, &mut blocks[0]),
            Mode::AcRefine => self.decode_ac_refine(decompress, &mut blocks[0]),
        }
        self.restarts_to_go = self.restarts_to_go.wrapping_sub(1);
    }

    /// `process_restart`.
    fn process_restart(&mut self, decompress: &mut Decompress<'_>) {
        self.bits.bits_left = 0;
        decompress.read_restart_marker();
        self.last_dc = [0; 4];
        self.end_of_band_run = 0;
        self.restarts_to_go = decompress.frame.restart_interval;
        if decompress.frame.unread_marker == 0 {
            self.bits.insufficient = false;
        }
    }

    /// The DC value of one block: the decoded difference plus the scan
    /// component's last value.
    fn decode_dc(&mut self, decompress: &mut Decompress<'_>, member: usize) -> i32 {
        let Some(table) = self.dc_tables[member].as_ref() else {
            return self.last_dc[member];
        };
        let size = self.bits.decode_symbol(decompress, table);
        let difference = if size == 0 {
            0
        } else {
            self.bits.receive_extend(decompress, size)
        };
        let value = difference.wrapping_add(self.last_dc[member]);
        self.last_dc[member] = value;
        value
    }

    /// `decode_mcu` (sequential): every component is needed (the JDK never
    /// asks for grayscale out of colour), so nothing is skipped.
    fn decode_sequential(&mut self, decompress: &mut Decompress<'_>, blocks: &mut [[i16; 64]]) {
        for (block_number, block) in blocks.iter_mut().enumerate() {
            let member = self.membership[block_number];
            block[0] = self.decode_dc(decompress, member) as i16;
            let Some(table) = self.ac_tables[member].take() else {
                continue;
            };
            let mut k = 1usize;
            while k < 64 {
                let symbol = self.bits.decode_symbol(decompress, &table);
                let (run, size) = ((symbol >> 4) as usize, symbol & 15);
                if size != 0 {
                    k += run;
                    block[NATURAL_ORDER[k]] = self.bits.receive_extend(decompress, size) as i16;
                } else if run == 15 {
                    k += 15;
                } else {
                    break;
                }
                k += 1;
            }
            self.ac_tables[member] = Some(table);
        }
    }

    /// `decode_mcu_DC_first`.
    fn decode_dc_first(&mut self, decompress: &mut Decompress<'_>, blocks: &mut [[i16; 64]]) {
        for (block_number, block) in blocks.iter_mut().enumerate() {
            let member = self.membership[block_number];
            let value = self.decode_dc(decompress, member);
            block[0] = value.wrapping_shl(self.approximation_low as u32) as i16;
        }
    }

    /// The end-of-band run an `EOBr` symbol starts (`1 << r` plus `r` bits).
    fn read_band_run(&mut self, decompress: &mut Decompress<'_>, run: i32) -> u32 {
        let mut length = 1u32 << run;
        if run != 0 {
            length += self.bits.read_bits(decompress, run) as u32;
        }
        length
    }

    /// `decode_mcu_AC_first`.
    fn decode_ac_first(&mut self, decompress: &mut Decompress<'_>, block: &mut [i16; 64]) {
        if self.end_of_band_run > 0 {
            self.end_of_band_run -= 1;
            return;
        }
        let Some(table) = self.ac_tables[0].take() else {
            return;
        };
        let mut k = self.spectral_start;
        while k <= self.spectral_end {
            let symbol = self.bits.decode_symbol(decompress, &table);
            let (run, size) = (symbol >> 4, symbol & 15);
            if size != 0 {
                k += run as usize;
                let value = self.bits.receive_extend(decompress, size);
                block[NATURAL_ORDER[k]] = value.wrapping_shl(self.approximation_low as u32) as i16;
            } else if run == 15 {
                k += 15;
            } else {
                self.end_of_band_run = self.read_band_run(decompress, run) - 1;
                break;
            }
            k += 1;
        }
        self.ac_tables[0] = Some(table);
    }

    /// `decode_mcu_DC_refine`: one bit per block, stopping once bits are exhausted.
    fn decode_dc_refine(&mut self, decompress: &mut Decompress<'_>, blocks: &mut [[i16; 64]]) {
        let bit = 1i32 << self.approximation_low;
        for block in blocks.iter_mut() {
            if self.bits.insufficient {
                break;
            }
            if self.bits.read_bits(decompress, 1) != 0 {
                block[0] = (i32::from(block[0]) | bit) as i16;
            }
        }
    }

    /// `decode_mcu_AC_refine`.
    fn decode_ac_refine(&mut self, decompress: &mut Decompress<'_>, block: &mut [i16; 64]) {
        let Some(table) = self.ac_tables[0].take() else {
            return;
        };
        let positive = 1i32 << self.approximation_low;
        let negative = (-1i32) << self.approximation_low;
        let mut k = self.spectral_start;
        if self.end_of_band_run == 0 {
            while k <= self.spectral_end {
                let symbol = self.bits.decode_symbol(decompress, &table);
                let (mut run, mut value) = (symbol >> 4, symbol & 15);
                if value != 0 {
                    value = if self.bits.read_bits(decompress, 1) != 0 {
                        positive
                    } else {
                        negative
                    };
                } else if run != 15 {
                    self.end_of_band_run = self.read_band_run(decompress, run);
                    break;
                }
                k = self.refine_until_zero(decompress, block, k, &mut run);
                if value != 0 {
                    block[NATURAL_ORDER[k]] = value as i16;
                }
                k += 1;
            }
        }
        if self.end_of_band_run > 0 {
            while k <= self.spectral_end {
                self.refine_one(decompress, block, NATURAL_ORDER[k]);
                k += 1;
            }
            self.end_of_band_run -= 1;
        }
        self.ac_tables[0] = Some(table);
    }

    /// The refinement's inner `do` loop: corrects the nonzero coefficients
    /// and passes `run` zero ones, stopping at the zero after them (or past
    /// `Se`); returns where it stopped.
    fn refine_until_zero(
        &mut self,
        decompress: &mut Decompress<'_>,
        block: &mut [i16; 64],
        mut k: usize,
        run: &mut i32,
    ) -> usize {
        loop {
            let position = NATURAL_ORDER[k];
            if block[position] == 0 {
                *run -= 1;
                if *run < 0 {
                    return k;
                }
            } else {
                self.refine_one(decompress, block, position);
            }
            k += 1;
            if k > self.spectral_end {
                return k;
            }
        }
    }

    /// One correction bit for a nonzero coefficient (none for a zero one).
    fn refine_one(
        &mut self,
        decompress: &mut Decompress<'_>,
        block: &mut [i16; 64],
        position: usize,
    ) {
        let coefficient = i32::from(block[position]);
        if coefficient == 0 {
            return;
        }
        let positive = 1i32 << self.approximation_low;
        if self.bits.read_bits(decompress, 1) != 0 && coefficient & positive == 0 {
            let step = if coefficient >= 0 {
                positive
            } else {
                -positive
            };
            block[position] = (coefficient + step) as i16;
        }
    }
}

/// `start_pass_phuff_decoder`'s parameter checks and `coef_bits` updates.
fn progressive_mode(decompress: &mut Decompress<'_>) -> PdfResult<Mode> {
    let scan = &decompress.scan;
    let (start, end) = (scan.spectral_start, scan.spectral_end);
    let (high, low) = (scan.approximation_high, scan.approximation_low);
    let is_dc = start == 0;
    let mut bad = if is_dc {
        end != 0
    } else {
        start > end || end >= 64 || scan.components.len() != 1
    };
    if high != 0 && low != high - 1 {
        bad = true;
    }
    if low > 13 {
        bad = true;
    }
    if bad {
        return Err(library_error(format!(
            "Invalid progressive parameters Ss={start} Se={end} Ah={high} Al={low}"
        )));
    }
    if let Some(bits) = decompress.input.coefficient_bits.as_mut() {
        for &index in &scan.components {
            bits[index][start as usize..=end as usize].fill(low);
        }
    }
    Ok(match (is_dc, high == 0) {
        (true, true) => Mode::DcFirst,
        (false, true) => Mode::AcFirst,
        (true, false) => Mode::DcRefine,
        (false, false) => Mode::AcRefine,
    })
}
