//! `FontBox`'s `PfbParser`: a PFB file's ASCII and binary records joined
//! into the two segments `Type1Parser` reads (a short trailing ASCII
//! record with `cleartomark` goes last, outside both).

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `PFB_HEADER_LENGTH`.
const HEADER_LENGTH: usize = 18;
/// `START_MARKER`.
const START_MARKER: i32 = 0x80;
/// `ASCII_MARKER`.
const ASCII_MARKER: i32 = 0x01;
/// `BINARY_MARKER`.
const BINARY_MARKER: i32 = 0x02;
/// `EOF_MARKER`.
const EOF_MARKER: i32 = 0x03;

/// `ByteArrayInputStream` over the file.
struct Input<'a> {
    /// The file.
    bytes: &'a [u8],
    /// `pos`.
    position: usize,
}

impl Input<'_> {
    /// `read()`: a byte, or -1 at the end.
    fn read(&mut self) -> i32 {
        match self.bytes.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }
}

/// `new PfbParser(bytes)` then `getSegment1()` and `getSegment2()`.
pub(super) fn segments(pfb: &[u8]) -> PdfResult<(Vec<u8>, Vec<u8>)> {
    if pfb.len() < HEADER_LENGTH {
        return Err(PdfError::Io("PFB header missing".to_owned()));
    }
    let records = records(pfb)?;
    let mut first = Vec::new();
    for (index, (kind, record)) in records.iter().enumerate() {
        let trailer = index == records.len() - 1
            && record.len() < 600
            && record.windows(11).any(|window| window == b"cleartomark");
        if *kind == ASCII_MARKER && !trailer {
            first.extend_from_slice(record);
        }
    }
    let mut second = Vec::new();
    for (kind, record) in &records {
        if *kind == BINARY_MARKER {
            second.extend_from_slice(record);
        }
    }
    Ok((first, second))
}

/// The loop of `parsePfb`: each record's type and bytes.
fn records(pfb: &[u8]) -> PdfResult<Vec<(i32, &[u8])>> {
    let mut input = Input {
        bytes: pfb,
        position: 0,
    };
    let mut records = Vec::new();
    let mut total: i64 = 0;
    loop {
        let marker = input.read();
        if marker == -1 && total > 0 {
            break;
        }
        if marker != START_MARKER {
            return Err(PdfError::Io("Start marker missing".to_owned()));
        }
        let kind = input.read();
        if kind == EOF_MARKER {
            break;
        }
        if kind != ASCII_MARKER && kind != BINARY_MARKER {
            return Err(PdfError::Io(format!("Incorrect record type: {kind}")));
        }
        let mut size = input.read();
        size = size.wrapping_add(input.read() << 8);
        size = size.wrapping_add(input.read() << 16);
        size = size.wrapping_add(input.read().wrapping_shl(24));
        if i64::from(size) > i64::try_from(pfb.len()).unwrap_or(i64::MAX) {
            return Err(PdfError::Io(format!(
                "record size {size} would be larger than the input"
            )));
        }
        let Ok(length) = usize::try_from(size) else {
            return Err(PdfError::Runtime(format!(
                "NegativeArraySizeException: {size}"
            )));
        };
        // `in.read(ar)`: -1 at the end (even for an empty record), else
        // what is left up to the size.
        let start = input.position;
        if start >= pfb.len() {
            return Err(PdfError::Io("EOF while reading PFB font".to_owned()));
        }
        let end = (start + length).min(pfb.len());
        if end - start != length {
            return Err(PdfError::Io("EOF while reading PFB font".to_owned()));
        }
        input.position = end;
        total += i64::from(size);
        records.push((kind, &pfb[start..end]));
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::segments;
    use crate::tika::pdf::cos::PdfError;

    fn record(kind: u8, bytes: &[u8]) -> Vec<u8> {
        let mut record = vec![0x80, kind];
        record.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_le_bytes());
        record.extend_from_slice(bytes);
        record
    }

    #[test]
    fn records_join_into_segments() {
        let mut pfb = record(1, b"%!FontType1 header");
        pfb.extend(record(2, b"\x01\x02"));
        pfb.extend(record(1, b"more"));
        pfb.extend(record(2, b"\x03"));
        pfb.extend(record(1, b"0000 cleartomark"));
        pfb.extend([0x80, 3]);
        let (first, second) = segments(&pfb).unwrap();
        assert_eq!(first, b"%!FontType1 headermore");
        assert_eq!(second, b"\x01\x02\x03");
        assert!(matches!(segments(b"short"), Err(PdfError::Io(_))));
        let mut truncated = record(1, b"%!FontType1 header");
        truncated.truncate(10);
        truncated.resize(20, 0);
        assert!(matches!(segments(&truncated), Err(PdfError::Io(_))));
    }
}
