//! `Predictor` (`PDFBox` 2.0.35): `wrapPredictor`, `PredictorOutputStream`
//! and `decodePredictorRow`, with Java's `int` arithmetic, shift masking
//! and array bounds checks.

use super::{DecodeParameters, MAXIMUM_DECODED, check_size};
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The stream a filter writes its decoded bytes to: the output itself, or
/// a `PredictorOutputStream` in front of it.
pub(super) enum Sink {
    /// No predictor (`/Predictor` absent or ≤ 1).
    Plain(Vec<u8>),
    /// `PredictorOutputStream`.
    Predicted(Box<PredictorStream>),
}

impl Sink {
    /// `Predictor.wrapPredictor(out, decodeParams)`.
    pub(super) fn new(parameters: &DecodeParameters) -> PdfResult<Self> {
        let predictor = parameters.int("Predictor", -1)?;
        if predictor <= 1 {
            return Ok(Self::Plain(Vec::new()));
        }
        let colors = parameters.int("Colors", 1)?.min(32);
        let bits_per_component = parameters.int("BitsPerComponent", 8)?;
        let columns = parameters.int("Columns", 1)?;
        PredictorStream::new(predictor, colors, bits_per_component, columns)
            .map(|stream| Self::Predicted(Box::new(stream)))
    }

    /// `write(byte[], int, int)`.
    pub(super) fn write(&mut self, bytes: &[u8]) -> PdfResult<()> {
        match self {
            Self::Plain(output) => {
                output.extend_from_slice(bytes);
                check_size(output.len())
            }
            Self::Predicted(stream) => stream.write(bytes),
        }
    }

    /// `flush()`: completes a predictor's last row with zeros.
    pub(super) fn flush(&mut self) -> PdfResult<()> {
        match self {
            Self::Plain(_) => Ok(()),
            Self::Predicted(stream) => stream.flush(),
        }
    }

    /// The bytes written through to the underlying stream.
    pub(super) fn into_output(self) -> Vec<u8> {
        match self {
            Self::Plain(output) => output,
            Self::Predicted(stream) => stream.output,
        }
    }
}

/// `PredictorOutputStream`.
pub(super) struct PredictorStream {
    /// The current predictor (per row for PNG predictors).
    predictor: i32,
    /// `/Colors`, at most 32.
    colors: i32,
    /// `/BitsPerComponent`.
    bits_per_component: i32,
    /// `/Columns`.
    columns: i32,
    /// Whether every row starts with its own predictor byte (≥ 10).
    predictor_per_row: bool,
    /// The row being filled.
    current_row: Vec<u8>,
    /// The previous row.
    last_row: Vec<u8>,
    /// Bytes in the current row.
    current_row_data: usize,
    /// Whether the current row's predictor byte was read.
    predictor_read: bool,
    /// Total input bytes fed into [`Self::write`].
    input_bytes: usize,
    /// The underlying stream.
    output: Vec<u8>,
}

/// Maximum input bytes accepted for an empty-row PNG predictor before
/// refusing as a hang (each byte produces zero output bytes).
const MAX_EMPTY_ROW_INPUT: usize = 1 << 20;

/// `java.lang.ArrayIndexOutOfBoundsException` as the JVM words it.
fn out_of_bounds(index: i32, length: usize) -> PdfError {
    PdfError::Runtime(format!(
        "java.lang.ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {length}"
    ))
}

/// A Java array index: the slot, or the JVM's exception.
fn slot(index: i32, length: usize) -> PdfResult<usize> {
    usize::try_from(index)
        .ok()
        .filter(|&slot| slot < length)
        .ok_or_else(|| out_of_bounds(index, length))
}

/// `array[index]` as a Java `byte` (sign extended to `int`).
fn read(array: &[u8], index: i32) -> PdfResult<i32> {
    Ok(i32::from(array[slot(index, array.len())?].cast_signed()))
}

/// `array[index] & 0xff`.
fn read_unsigned(array: &[u8], index: i32) -> PdfResult<i32> {
    Ok(i32::from(array[slot(index, array.len())?]))
}

/// `array[index] = (byte) value`.
fn store(array: &mut [u8], index: i32, value: i32) -> PdfResult<()> {
    let at = slot(index, array.len())?;
    array[at] = value.to_le_bytes()[0];
    Ok(())
}

/// `Predictor.calculateRowLength`, in Java `int` arithmetic.
fn row_length(colors: i32, bits_per_component: i32, columns: i32) -> i32 {
    let bits_per_pixel = colors.wrapping_mul(bits_per_component);
    columns.wrapping_mul(bits_per_pixel).wrapping_add(7) / 8
}

/// `getBitSeq(by, startBit, bitSize)`.
fn get_bit_sequence(byte: i32, start_bit: i32, bit_size: i32) -> i32 {
    let mask = 1_i32.wrapping_shl(bit_size.cast_unsigned()).wrapping_sub(1);
    (byte.cast_unsigned().wrapping_shr(start_bit.cast_unsigned())).cast_signed() & mask
}

/// `calcSetBitSeq(by, startBit, bitSize, val)`.
fn set_bit_sequence(byte: i32, start_bit: i32, bit_size: i32, value: i32) -> i32 {
    let mask = 1_i32.wrapping_shl(bit_size.cast_unsigned()).wrapping_sub(1);
    let truncated = value & mask;
    let mask = !mask.wrapping_shl(start_bit.cast_unsigned());
    (byte & mask) | truncated.wrapping_shl(start_bit.cast_unsigned())
}

impl PredictorStream {
    /// The constructor: two rows of `calculateRowLength` bytes.
    fn new(predictor: i32, colors: i32, bits_per_component: i32, columns: i32) -> PdfResult<Self> {
        let length = row_length(colors, bits_per_component, columns);
        let Ok(length) = usize::try_from(length) else {
            return Err(PdfError::Runtime(format!(
                "java.lang.NegativeArraySizeException: {length}"
            )));
        };
        if length > MAXIMUM_DECODED {
            return Err(super::heap(&format!("a predictor row of {length} bytes")));
        }
        Ok(Self {
            predictor,
            colors,
            bits_per_component,
            columns,
            predictor_per_row: predictor >= 10,
            current_row: vec![0; length],
            last_row: vec![0; length],
            current_row_data: 0,
            predictor_read: false,
            input_bytes: 0,
            output: Vec::new(),
        })
    }

    /// `write(byte[], int, int)`.
    fn write(&mut self, bytes: &[u8]) -> PdfResult<()> {
        self.input_bytes = self.input_bytes.saturating_add(bytes.len());
        if self.current_row.is_empty() && self.input_bytes > MAX_EMPTY_ROW_INPUT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Hang,
                "a PNG predictor with empty rows exceeds the input byte limit".to_owned(),
            ));
        }
        if self.input_bytes > MAXIMUM_DECODED.saturating_mul(2) {
            return Err(super::heap(&format!(
                "a predictor input beyond {} bytes",
                MAXIMUM_DECODED.saturating_mul(2)
            )));
        }
        let mut offset = 0;
        while offset < bytes.len() {
            if self.predictor_per_row && self.current_row_data == 0 && !self.predictor_read {
                self.predictor = i32::from(bytes[offset].cast_signed()) + 10;
                offset += 1;
                self.predictor_read = true;
            } else {
                let room = self.current_row.len() - self.current_row_data;
                if room == 0 && !self.predictor_per_row {
                    return Err(PdfError::Undecidable(
                        crate::tika::Undecidable::Hang,
                        "a TIFF predictor with empty rows: PDFBox never returns".to_owned(),
                    ));
                }
                let count = room.min(bytes.len() - offset);
                self.current_row[self.current_row_data..self.current_row_data + count]
                    .copy_from_slice(&bytes[offset..offset + count]);
                self.current_row_data += count;
                offset += count;
                if self.current_row_data == self.current_row.len() {
                    self.decode_and_write_row()?;
                }
            }
        }
        Ok(())
    }

    /// `decodeAndWriteRow` and `flipRows`.
    fn decode_and_write_row(&mut self) -> PdfResult<()> {
        decode_row(
            self.predictor,
            self.colors,
            self.bits_per_component,
            self.columns,
            &mut self.current_row,
            &self.last_row,
        )?;
        self.output.extend_from_slice(&self.current_row);
        check_size(self.output.len())?;
        std::mem::swap(&mut self.current_row, &mut self.last_row);
        self.current_row_data = 0;
        self.predictor_read = false;
        Ok(())
    }

    /// `flush()`: the last row, completed with zeros.
    fn flush(&mut self) -> PdfResult<()> {
        if self.current_row_data > 0 {
            self.current_row[self.current_row_data..].fill(0);
            self.decode_and_write_row()?;
        }
        Ok(())
    }
}

/// `Predictor.decodePredictorRow`.
pub(super) fn decode_row(
    predictor: i32,
    colors: i32,
    bits_per_component: i32,
    columns: i32,
    row: &mut [u8],
    last: &[u8],
) -> PdfResult<()> {
    if predictor == 1 {
        return Ok(());
    }
    let bits_per_pixel = colors.wrapping_mul(bits_per_component);
    let bytes_per_pixel = bits_per_pixel.wrapping_add(7) / 8;
    match predictor {
        2 => tiff(colors, bits_per_component, columns, bytes_per_pixel, row),
        11 => png_sub(bytes_per_pixel, row),
        12 => png_up(row, last),
        13 => png_average(bytes_per_pixel, row, last),
        14 => png_paeth(bytes_per_pixel, row, last),
        _ => Ok(()),
    }
}

/// A row's length as a Java `int`.
fn length_of(row: &[u8]) -> i32 {
    i32::try_from(row.len()).unwrap_or(i32::MAX)
}

/// Predictor 2 (TIFF), every branch of it.
fn tiff(
    colors: i32,
    bits_per_component: i32,
    columns: i32,
    bytes_per_pixel: i32,
    row: &mut [u8],
) -> PdfResult<()> {
    let length = length_of(row);
    match bits_per_component {
        8 => {
            let mut p = bytes_per_pixel;
            while p < length {
                let sub = read_unsigned(row, p)?;
                let left = read_unsigned(row, p.wrapping_sub(bytes_per_pixel))?;
                store(row, p, sub + left)?;
                p += 1;
            }
            Ok(())
        }
        16 => {
            let mut p = bytes_per_pixel;
            while p < length - 1 {
                let sub = (read_unsigned(row, p)? << 8) + read_unsigned(row, p + 1)?;
                let back = p.wrapping_sub(bytes_per_pixel);
                let left =
                    (read_unsigned(row, back)? << 8) + read_unsigned(row, back.wrapping_add(1))?;
                store(row, p, ((sub + left) >> 8) & 0xff)?;
                store(row, p + 1, (sub + left) & 0xff)?;
                p = p.wrapping_add(2);
            }
            Ok(())
        }
        1 if colors == 1 => {
            tiff_bits(row);
            Ok(())
        }
        _ => tiff_packed(colors, bits_per_component, columns, row),
    }
}

/// Predictor 2 for one 1-bit component: bit by bit across the row.
fn tiff_bits(row: &mut [u8]) {
    for p in 0..row.len() {
        for bit in (0..8).rev() {
            if p == 0 && bit == 7 {
                continue;
            }
            let sub = (row[p] >> bit) & 1;
            let left = if bit == 7 {
                row[p - 1] & 1
            } else {
                (row[p] >> (bit + 1)) & 1
            };
            if (sub + left) & 1 == 0 {
                row[p] &= !(1 << bit);
            } else {
                row[p] |= 1 << bit;
            }
        }
    }
}

/// Predictor 2's general branch (2, 4 and any other bit count).
fn tiff_packed(colors: i32, bits: i32, columns: i32, row: &mut [u8]) -> PdfResult<()> {
    let elements = columns.wrapping_mul(colors);
    let mut p = colors;
    while p < elements {
        let byte_sub = p.wrapping_mul(bits) / 8;
        let bit_sub = 8_i32
            .wrapping_sub(p.wrapping_mul(bits) % 8)
            .wrapping_sub(bits);
        let previous = p.wrapping_sub(colors);
        let byte_left = previous.wrapping_mul(bits) / 8;
        let bit_left = 8_i32
            .wrapping_sub(previous.wrapping_mul(bits) % 8)
            .wrapping_sub(bits);
        let sub = get_bit_sequence(read(row, byte_sub)?, bit_sub, bits);
        let left = get_bit_sequence(read(row, byte_left)?, bit_left, bits);
        let current = read(row, byte_sub)?;
        store(
            row,
            byte_sub,
            set_bit_sequence(current, bit_sub, bits, sub.wrapping_add(left)),
        )?;
        p += 1;
    }
    Ok(())
}

/// PNG Sub.
fn png_sub(bytes_per_pixel: i32, row: &mut [u8]) -> PdfResult<()> {
    let length = length_of(row);
    let mut p = bytes_per_pixel;
    while p < length {
        let sub = read(row, p)?;
        let left = read(row, p.wrapping_sub(bytes_per_pixel))?;
        store(row, p, sub + left)?;
        p += 1;
    }
    Ok(())
}

/// PNG Up.
fn png_up(row: &mut [u8], last: &[u8]) -> PdfResult<()> {
    for p in 0..length_of(row) {
        let up = read_unsigned(row, p)?;
        let prior = read_unsigned(last, p)?;
        store(row, p, (up + prior) & 0xff)?;
    }
    Ok(())
}

/// PNG Average.
fn png_average(bytes_per_pixel: i32, row: &mut [u8], last: &[u8]) -> PdfResult<()> {
    for p in 0..length_of(row) {
        let average = read_unsigned(row, p)?;
        let back = p.wrapping_sub(bytes_per_pixel);
        let left = if back >= 0 {
            read_unsigned(row, back)?
        } else {
            0
        };
        let up = read_unsigned(last, p)?;
        #[expect(
            clippy::manual_midpoint,
            reason = "Java's (left + up) / 2 on non-negative ints"
        )]
        let half = (left + up) / 2;
        store(row, p, (average + half) & 0xff)?;
    }
    Ok(())
}

/// PNG Paeth.
fn png_paeth(bytes_per_pixel: i32, row: &mut [u8], last: &[u8]) -> PdfResult<()> {
    for p in 0..length_of(row) {
        let paeth = read_unsigned(row, p)?;
        let back = p.wrapping_sub(bytes_per_pixel);
        let a = if back >= 0 {
            read_unsigned(row, back)?
        } else {
            0
        };
        let b = read_unsigned(last, p)?;
        let c = if back >= 0 {
            read_unsigned(last, back)?
        } else {
            0
        };
        let value = a + b - c;
        let (distance_a, distance_b, distance_c) =
            ((value - a).abs(), (value - b).abs(), (value - c).abs());
        let chosen = if distance_a <= distance_b && distance_a <= distance_c {
            a
        } else if distance_b <= distance_c {
            b
        } else {
            c
        };
        store(row, p, (paeth + chosen) & 0xff)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{MAXIMUM_DECODED, PredictorStream};
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, Stream};
    use crate::tika::pdf::filter::decode_stream;
    use crate::zlib::{CompressionLevel, Deflater, FlushMode, Wrapper};

    /// Compresses `input` into a zlib-wrapped Flate stream.
    fn deflate_zlib(input: &[u8]) -> Vec<u8> {
        let mut deflater = Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Zlib);
        deflater.set_input(input);
        deflater.finish();
        let mut compressed = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let written = deflater.deflate(&mut chunk, FlushMode::None).unwrap();
            compressed.extend_from_slice(&chunk[..written]);
            if deflater.finished() {
                break;
            }
        }
        compressed
    }

    #[test]
    fn empty_row_png_predictor_bomb_terminates_promptly_with_hang() {
        // 20 MiB of zeros compressed into a tiny Flate stream with /Predictor 10 /Columns 0.
        let zeros = vec![0u8; 20 << 20];
        let compressed = deflate_zlib(&zeros);
        assert!(compressed.len() < 64 * 1024);

        let mut decode_parms = Dictionary::new();
        decode_parms.set("Predictor", Object::Integer(10));
        decode_parms.set("Columns", Object::Integer(0));

        let mut dictionary = Dictionary::new();
        dictionary.set("Filter", Object::Name(Rc::from("FlateDecode")));
        dictionary.set("DecodeParms", Object::Dictionary(Rc::new(decode_parms)));

        let stream = Stream {
            dictionary,
            data: Rc::from(compressed),
        };
        let err = decode_stream(&stream, &Objects::default()).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Hang, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn predictor_stream_enforces_overall_input_cap() {
        let mut stream = PredictorStream::new(10, 1, 8, 1).unwrap();
        stream.input_bytes = MAXIMUM_DECODED.saturating_mul(2);
        let err = stream.write(&[0]).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }
}
