//! `CFFParser.parse`: the header, the `INDEX`es, each font's Top DICT,
//! charset, encoding (Type 1-equivalent fonts), Private DICTs and FD
//! selector (CID-keyed fonts). Every font of the program is parsed (for its
//! exceptions); the caller keeps the first.

use std::collections::HashMap;
use std::rc::Rc;

use super::charset::{CffEncoding, Charset, FdSelect, RangeMapping};
use super::dict::{Dict, latin1, read_dict, read_dict_sized, read_index, read_string_index};
use super::input::Input;
use super::tables::STANDARD_STRINGS;
use super::{CffFont, FontKind, Private};
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::charstring::Number;

/// The largest zero-padded `CFF ` table copy the port makes: past it the
/// JVM's allocation would depend on its heap.
const PADDED_COPY_LIMIT: usize = 1 << 26;

/// Aggregate bytes allowed across `INDEX`/font allocations while parsing a
/// CFF `FontSet`: beyond this the JVM heap decides.
const CFF_MEMORY_LIMIT: usize = 64 << 20;

/// `CFFParser`'s state while parsing one program.
struct Parser {
    /// `stringIndex`.
    strings: Option<Vec<String>>,
    /// Cached `CharStrings` `INDEX`es keyed by file offset.
    char_strings: HashMap<i32, Rc<Vec<Vec<u8>>>>,
    /// Cached `Private` DICTs keyed by `(size, offset)`.
    privates: HashMap<(i32, i32), Rc<Private>>,
    /// Cumulative bytes allocated across `INDEX`/font structures.
    allocated_bytes: usize,
}

/// `new CFFParser().parse(bytes, source).get(0)`.
pub(super) fn parse(bytes: &[u8]) -> PdfResult<CffFont> {
    let tagged;
    let mut input = Input::new(bytes);
    let tag = latin1(input.read_bytes(4)?);
    match tag.as_str() {
        "OTTO" => {
            tagged = tagged_table(&mut input, bytes)?;
            input = Input::new(&tagged);
        }
        "ttcf" => {
            return Err(PdfError::Io(
                "True Type Collection fonts are not supported.".to_owned(),
            ));
        }
        "\u{0}\u{1}\u{0}\u{0}" => {
            return Err(PdfError::Io(
                "OpenType fonts containing a true type font are not supported.".to_owned(),
            ));
        }
        _ => input.set_position(0),
    }
    read_header(&mut input)?;
    let names = read_string_index(&mut input)?
        .ok_or_else(|| PdfError::Io("Name index missing in CFF font".to_owned()))?;
    let top_dicts = read_index(&mut input)?;
    let mut parser = Parser {
        strings: read_string_index(&mut input)?,
        char_strings: HashMap::new(),
        privates: HashMap::new(),
        allocated_bytes: 0,
    };
    let global_subrs = read_index(&mut input)?.map(Rc::new);
    if let Some(subrs) = &global_subrs {
        parser.account_bytes(index_allocated_bytes(subrs))?;
    }
    let mut first = None;
    for (index, name) in names.iter().enumerate() {
        let top = top_dicts
            .as_ref()
            .ok_or_else(|| PdfError::Runtime("NullPointerException: no Top DICT INDEX".to_owned()))?
            .get(index)
            .ok_or_else(|| {
                PdfError::Runtime(format!(
                    "ArrayIndexOutOfBoundsException: Index {index} out of bounds"
                ))
            })?;
        let font =
            parser.parse_font(&mut input, name, top, global_subrs.as_ref().map(Rc::clone))?;
        first.get_or_insert(font);
    }
    first.ok_or_else(|| {
        PdfError::Runtime(
            "IndexOutOfBoundsException: Index 0 out of bounds for length 0".to_owned(),
        )
    })
}

/// `createTaggedCFFDataInput`: the `CFF ` table of an OpenType font
/// (`Arrays.copyOfRange` over the given offset and length).
fn tagged_table(input: &mut Input<'_>, bytes: &[u8]) -> PdfResult<Vec<u8>> {
    let table_count = input.read_short()?;
    for _ in 0..3 {
        input.read_short()?;
    }
    for _ in 0..table_count.max(0) {
        let tag = latin1(input.read_bytes(4)?);
        read_long(input)?;
        let offset = read_long(input)?;
        let length = read_long(input)?;
        if tag == "CFF " {
            return copy_of_range(bytes, offset as i32, offset.wrapping_add(length) as i32);
        }
    }
    Err(PdfError::Io(
        "CFF tag not found in this OpenType font.".to_owned(),
    ))
}

/// `readLong`: `(readCard16() << 16) | readCard16()` in `int`, widened.
fn read_long(input: &mut Input<'_>) -> PdfResult<i64> {
    let high = input.read_unsigned_short()?;
    let low = input.read_unsigned_short()?;
    Ok(i64::from(high << 16 | low))
}

/// `Arrays.copyOfRange(bytes, from, to)`: zero-padded past the end.
fn copy_of_range(bytes: &[u8], from: i32, to: i32) -> PdfResult<Vec<u8>> {
    if from > to {
        return Err(PdfError::Runtime(format!(
            "IllegalArgumentException: {from} > {to}"
        )));
    }
    let start = usize::try_from(from)
        .ok()
        .filter(|&start| start <= bytes.len())
        .ok_or_else(|| {
            PdfError::Runtime(format!(
                "ArrayIndexOutOfBoundsException: Range [{from}, {to}) out of bounds"
            ))
        })?;
    let length = usize::try_from(to.wrapping_sub(from)).unwrap_or_default();
    if length > bytes.len() - start && length > PADDED_COPY_LIMIT {
        return Err(PdfError::Undecidable(
            crate::tika::Undecidable::Heap,
            "an OpenType CFF table far past the end of the font".to_owned(),
        ));
    }
    let mut copy = vec![0; length];
    let available = (bytes.len() - start).min(length);
    copy[..available].copy_from_slice(&bytes[start..start + available]);
    Ok(copy)
}

/// `readHeader`.
fn read_header(input: &mut Input<'_>) -> PdfResult<()> {
    for _ in 0..3 {
        input.read_unsigned_byte()?;
    }
    input.read_offset_size()?;
    Ok(())
}

/// A required entry's first operand `intValue()`, or an `IOException`.
fn required_int(dict: &Dict, name: &str, message: &str) -> PdfResult<i32> {
    dict.first_int(name)
        .ok_or_else(|| PdfError::Io(message.to_owned()))
}

impl Parser {
    /// `readString(index)`.
    fn read_string(&self, index: i32) -> PdfResult<String> {
        if index < 0 {
            return Err(PdfError::Io(
                "Invalid negative index when reading a string".to_owned(),
            ));
        }
        if let Some(name) = usize::try_from(index)
            .ok()
            .and_then(|sid| STANDARD_STRINGS.get(sid))
        {
            return Ok((*name).to_owned());
        }
        let local = usize::try_from(index - 391).unwrap_or(usize::MAX);
        if let Some(name) = self.strings.as_ref().and_then(|strings| strings.get(local)) {
            return Ok(name.clone());
        }
        Ok(format!("SID{index}"))
    }

    /// `getString(dict, name)`, for its exception.
    fn check_string(&self, dict: &Dict, name: &str) -> PdfResult<()> {
        if let Some(sid) = dict.first_int(name) {
            self.read_string(sid)?;
        }
        Ok(())
    }

    /// Accounts `bytes` toward the cumulative CFF allocation limit.
    fn account_bytes(&mut self, bytes: usize) -> PdfResult<()> {
        self.allocated_bytes = self.allocated_bytes.saturating_add(bytes);
        if self.allocated_bytes > CFF_MEMORY_LIMIT {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "CFF font allocation exceeds heap limit".to_owned(),
            ));
        }
        Ok(())
    }

    /// Returns a cached `CharStrings` `INDEX` for `offset`, reading and
    /// accounting for its allocation only on first sight.
    fn read_cached_char_strings(
        &mut self,
        input: &mut Input<'_>,
        offset: i32,
    ) -> PdfResult<Rc<Vec<Vec<u8>>>> {
        if let Some(cached) = self.char_strings.get(&offset) {
            return Ok(Rc::clone(cached));
        }
        input.set_position(offset);
        let index = read_index(input)?
            .ok_or_else(|| PdfError::Io("CharStringsIndex is missing".to_owned()))?;
        self.account_bytes(index_allocated_bytes(&index))?;
        let shared = Rc::new(index);
        self.char_strings.insert(offset, Rc::clone(&shared));
        Ok(shared)
    }

    /// `parseFont(input, name, topDictIndex)`.
    fn parse_font(
        &mut self,
        input: &mut Input<'_>,
        name: &str,
        top_bytes: &[u8],
        global_subrs: Option<Rc<Vec<Vec<u8>>>>,
    ) -> PdfResult<CffFont> {
        self.account_bytes(std::mem::size_of::<CffFont>().saturating_add(name.len()))?;
        let top = read_dict(&mut Input::new(top_bytes))?;
        if top.entry("SyntheticBase").is_some() {
            return Err(PdfError::Io("Synthetic Fonts are not supported".to_owned()));
        }
        let cid = top.entry("ROS").is_some();
        if let Some(ros) = top.entry("ROS") {
            if ros.len() < 3 {
                return Err(PdfError::Io("ROS entry must have 3 elements".to_owned()));
            }
            self.read_string(ros[0].int_value())?;
            self.read_string(ros[1].int_value())?;
        }
        for key in [
            "version",
            "Notice",
            "Copyright",
            "FullName",
            "FamilyName",
            "Weight",
        ] {
            self.check_string(&top, key)?;
        }
        let default_matrix = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0].map(Number::Double);
        let mut font_matrix = top
            .array("FontMatrix")
            .unwrap_or_else(|| default_matrix.to_vec());
        let font_bounding_box = top
            .array("FontBBox")
            .unwrap_or_else(|| vec![Number::Integer(0); 4]);
        let offset = required_int(&top, "CharStrings", "CharStrings is missing or empty")?;
        let char_strings = self.read_cached_char_strings(input, offset)?;
        let count = i32::try_from(char_strings.len()).unwrap_or(i32::MAX);
        let charset = self.font_charset(input, &top, cid, count)?;
        let kind = if cid {
            let (kind, private_matrix) = self.parse_cid_dicts(input, &top, count)?;
            if top.array("FontMatrix").is_none() {
                if let Some(matrix) = private_matrix {
                    font_matrix = matrix;
                }
            } else if let Some(matrix) = private_matrix {
                concatenate_matrix(&mut font_matrix, &matrix)?;
            }
            kind
        } else {
            self.parse_type1_dicts(input, &top, &charset)?
        };
        Ok(CffFont::new(
            name,
            font_matrix,
            font_bounding_box,
            char_strings,
            global_subrs,
            charset,
            kind,
        ))
    }

    /// The `charset` entry: a predefined charset, one read at its offset,
    /// or the default.
    fn font_charset(
        &mut self,
        input: &mut Input<'_>,
        top: &Dict,
        cid: bool,
        count: i32,
    ) -> PdfResult<Charset> {
        match top.first_int("charset") {
            Some(0) if !cid => Ok(Charset::iso_adobe()),
            Some(1) if !cid => Ok(Charset::expert()),
            Some(2) if !cid => Ok(Charset::expert_subset()),
            Some(offset) => {
                input.set_position(offset);
                let charset = self.read_charset(input, count, cid)?;
                self.account_bytes(charset.allocated_bytes())?;
                Ok(charset)
            }
            None if cid => Ok(Charset::empty(count)),
            None => Ok(Charset::iso_adobe()),
        }
    }

    /// `readCharset`: formats 0, 1 and 2.
    fn read_charset(&self, input: &mut Input<'_>, count: i32, cid: bool) -> PdfResult<Charset> {
        let format = input.read_unsigned_byte()?;
        if !(0..=2).contains(&format) {
            return Err(PdfError::Io(format!("Incorrect charset format {format}")));
        }
        let mut charset = Charset::new(cid);
        if cid {
            charset.add_cid(0, 0);
            if format > 0 {
                charset.start_ranges();
            }
        } else {
            charset.add_sid(0, 0, ".notdef");
        }
        let mut gid = 1;
        while gid < count {
            let first = input.read_unsigned_short()?;
            if format == 0 {
                if cid {
                    charset.add_cid(gid, first);
                } else {
                    charset.add_sid(gid, first, &self.read_string(first)?);
                }
                gid += 1;
                continue;
            }
            let left = if format == 1 {
                input.read_unsigned_byte()?
            } else {
                input.read_unsigned_short()?
            };
            if cid {
                charset.add_range(RangeMapping::new(gid, first, left));
            } else {
                for offset in 0..=left {
                    let sid = first + offset;
                    charset.add_sid(gid + offset, sid, &self.read_string(sid)?);
                }
            }
            gid = gid.wrapping_add(left).wrapping_add(1);
        }
        Ok(charset)
    }

    /// `parseType1Dicts`: the encoding and the Private DICT.
    fn parse_type1_dicts(
        &mut self,
        input: &mut Input<'_>,
        top: &Dict,
        charset: &Charset,
    ) -> PdfResult<FontKind> {
        let encoding = match top.first_int("Encoding").unwrap_or(0) {
            0 => CffEncoding::standard(),
            1 => CffEncoding::expert(),
            offset => {
                input.set_position(offset);
                self.read_encoding(input, charset)?
            }
        };
        let private = top
            .entry("Private")
            .filter(|operands| operands.len() >= 2)
            .ok_or_else(|| PdfError::Io("Private dictionary entry missing for font".to_owned()))?;
        let private = self.read_cached_private(input, private)?;
        Ok(FontKind::Type1 { encoding, private })
    }

    /// `readEncoding`: formats 0 and 1, with supplements.
    fn read_encoding(&self, input: &mut Input<'_>, charset: &Charset) -> PdfResult<CffEncoding> {
        let format = input.read_unsigned_byte()?;
        let base_format = format & 0x7f;
        if base_format > 1 {
            return Err(PdfError::Io(format!(
                "Invalid encoding base format {base_format}"
            )));
        }
        let mut encoding = CffEncoding::new();
        let count = input.read_unsigned_byte()?;
        encoding.add(0, ".notdef");
        if base_format == 0 {
            for gid in 1..=count {
                let code = input.read_unsigned_byte()?;
                let sid = charset.sid_for_gid(gid);
                encoding.add(code, &self.read_string(sid)?);
            }
        } else {
            let mut gid = 1;
            for _ in 0..count {
                let first = input.read_unsigned_byte()?;
                let left = input.read_unsigned_byte()?;
                for offset in 0..=left {
                    let sid = charset.sid_for_gid(gid);
                    encoding.add(first + offset, &self.read_string(sid)?);
                    gid += 1;
                }
            }
        }
        if format & 0x80 != 0 {
            let supplements = input.read_unsigned_byte()?;
            for _ in 0..supplements {
                let code = input.read_unsigned_byte()?;
                let sid = input.read_unsigned_short()?;
                let name = self.read_string(sid)?;
                encoding.add(code, &name);
            }
        }
        Ok(encoding)
    }

    /// `parseCIDFontDicts`: the FD array's Private DICTs and the FD
    /// selector; with the first FD's `FontMatrix` (`null` when it has
    /// none, absent when there is no FD).
    fn parse_cid_dicts(
        &mut self,
        input: &mut Input<'_>,
        top: &Dict,
        count: i32,
    ) -> PdfResult<(FontKind, Option<Vec<Number>>)> {
        let offset = required_int(top, "FDArray", "FDArray is missing for a CIDKeyed Font.")?;
        input.set_position(offset);
        let fd_index = read_index(input)?.ok_or_else(|| {
            PdfError::Io("Font dict index is missing for a CIDKeyed Font".to_owned())
        })?;
        self.account_bytes(
            index_allocated_bytes(&fd_index).saturating_add(
                fd_index
                    .len()
                    .saturating_mul(std::mem::size_of::<Option<Rc<Private>>>()),
            ),
        )?;
        let mut privates = Vec::with_capacity(fd_index.len());
        let mut first_matrix = None;
        for (index, bytes) in fd_index.iter().enumerate() {
            let font_dict = read_dict(&mut Input::new(bytes))?;
            self.check_string(&font_dict, "FontName")?;
            if index == 0 {
                first_matrix = font_dict.array("FontMatrix");
            }
            match font_dict
                .entry("Private")
                .filter(|operands| operands.len() >= 2)
            {
                Some(entry) => {
                    privates.push(Some(self.read_cached_private(input, entry)?));
                }
                None => privates.push(None),
            }
        }
        if privates.iter().all(Option::is_none) {
            return Err(PdfError::Io(
                "Font DICT invalid without \"Private\" entry".to_owned(),
            ));
        }
        let offset = required_int(top, "FDSelect", "FDSelect is missing or empty")?;
        input.set_position(offset);
        let fd_select = read_fd_select(input, count)?;
        self.account_bytes(fd_select.allocated_bytes())?;
        Ok((
            FontKind::Cid {
                fd_select,
                privates,
            },
            first_matrix,
        ))
    }

    /// Returns a cached [`Private`] DICT for `(size, offset)`, parsing and
    /// accounting for its retained allocation only on first sight.
    fn read_cached_private(
        &mut self,
        input: &mut Input<'_>,
        entry: &[Number],
    ) -> PdfResult<Rc<Private>> {
        let key = (entry[0].int_value(), entry[1].int_value());
        if let Some(cached) = self.privates.get(&key) {
            return Ok(Rc::clone(cached));
        }
        let private = read_private(input, entry)?;
        self.account_bytes(private_allocated_bytes(&private))?;
        let parsed = Rc::new(private);
        self.privates.insert(key, Rc::clone(&parsed));
        Ok(parsed)
    }
}

/// `readPrivateDict` over the `Private` entry's (size, offset), with the
/// local `Subrs` when its offset is a positive `Integer`.
fn read_private(input: &mut Input<'_>, entry: &[Number]) -> PdfResult<Private> {
    let offset = entry[1].int_value();
    input.set_position(offset);
    let size = entry[0].int_value();
    let dict = read_dict_sized(input, size)?;
    let mut subrs = None;
    if let Some(Number::Integer(subrs_offset)) = dict.number("Subrs")
        && subrs_offset > 0
    {
        input.set_position(offset.wrapping_add(subrs_offset));
        subrs = read_index(input)?;
    }
    Ok(Private {
        default_width: dict.number("defaultWidthX").unwrap_or(Number::Integer(0)),
        nominal_width: dict.number("nominalWidthX").unwrap_or(Number::Integer(0)),
        subrs,
    })
}

/// Bytes retained by one parsed `INDEX` (`Vec<Vec<u8>>`).
fn index_allocated_bytes(items: &[Vec<u8>]) -> usize {
    items
        .len()
        .saturating_mul(std::mem::size_of::<Vec<u8>>())
        .saturating_add(items.iter().map(Vec::len).sum::<usize>())
}

/// Bytes retained by one parsed [`Private`] DICT and its local `Subrs` `INDEX`.
fn private_allocated_bytes(private: &Private) -> usize {
    let mut bytes = std::mem::size_of::<Private>();
    if let Some(subrs) = &private.subrs {
        bytes = bytes.saturating_add(index_allocated_bytes(subrs));
    }
    bytes
}

/// `readFDSelect`: formats 0 and 3 (another is an
/// `IllegalArgumentException`).
fn read_fd_select(input: &mut Input<'_>, count: i32) -> PdfResult<FdSelect> {
    match input.read_unsigned_byte()? {
        0 => {
            let mut fds = Vec::new();
            for _ in 0..count {
                fds.push(input.read_unsigned_byte()?);
            }
            Ok(FdSelect::Format0(fds))
        }
        3 => {
            let range_count = input.read_unsigned_short()?;
            let mut ranges = Vec::new();
            for _ in 0..range_count {
                let first = input.read_unsigned_short()?;
                let fd = input.read_unsigned_byte()?;
                ranges.push((first, fd));
            }
            let sentinel = input.read_unsigned_short()?;
            Ok(FdSelect::Format3 { ranges, sentinel })
        }
        _ => Err(PdfError::Runtime("IllegalArgumentException".to_owned())),
    }
}

/// `concatenateMatrix(matrixDest, matrixConcat)`, its `b1 * d1` slip
/// included; a matrix shorter than six numbers throws.
fn concatenate_matrix(destination: &mut [Number], concat: &[Number]) -> PdfResult<()> {
    let value = |numbers: &[Number], index: usize| -> PdfResult<f64> {
        numbers
            .get(index)
            .map(|number| double_value(*number))
            .ok_or_else(|| {
                PdfError::Runtime(format!(
                    "IndexOutOfBoundsException: Index {index} out of bounds for length {}",
                    numbers.len()
                ))
            })
    };
    let [a1, b1, c1, d1, x1, y1] = [0, 1, 2, 3, 4, 5].map(|index| value(destination, index));
    let [a1, b1, c1, d1, x1, y1] = [a1?, b1?, c1?, d1?, x1?, y1?];
    let [a2, b2, c2, d2, x2, y2] = [0, 1, 2, 3, 4, 5].map(|index| value(concat, index));
    let [a2, b2, c2, d2, x2, y2] = [a2?, b2?, c2?, d2?, x2?, y2?];
    let result = [
        a1 * a2 + b1 * c2,
        a1 * b2 + b1 * d1,
        c1 * a2 + d1 * c2,
        c1 * b2 + d1 * d2,
        x1 * a2 + y1 * c2 + x2,
        x1 * b2 + y1 * d2 + y2,
    ];
    for (slot, value) in destination.iter_mut().zip(result) {
        *slot = Number::Double(value);
    }
    Ok(())
}

/// `Number.doubleValue()`.
fn double_value(number: Number) -> f64 {
    match number {
        Number::Integer(value) => f64::from(value),
        Number::Float(value) => f64::from(value),
        Number::Double(value) => value,
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::parse;
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::PdfError;
    use crate::tika::pdf::font::cff::FontKind;

    /// Appends a 5-byte CFF integer operand (`b0 = 29`).
    fn push_int(out: &mut Vec<u8>, value: i32) {
        out.push(29);
        out.extend_from_slice(&value.to_be_bytes());
    }

    /// Builds a minimal CID-keyed CFF font with `fd_count` `FDArray`
    /// entries, either all aliasing one `Private` DICT (`distinct = false`)
    /// or each pointing to its own `Private` DICT (`distinct = true`),
    /// sharing one `Subrs` `INDEX` containing a single `subr_len`-byte
    /// subroutine.
    fn build_cid_cff(fd_count: usize, subr_len: usize, distinct: bool) -> Vec<u8> {
        let mut out = Vec::new();
        // Header: major 1, minor 0, hdrSize 4, offSize 4.
        out.extend_from_slice(&[1, 0, 4, 4]);
        // Name INDEX: ["A"].
        out.extend_from_slice(&[0, 1, 1, 1, 2, b'A']);
        // Top DICT INDEX (25-byte Top DICT): offsets fixed below.
        let charstrings_offset: i32 = 44;
        let fd_select_offset: i32 = 50;
        let fd_array_offset: i32 = 58;
        let mut top_dict = Vec::with_capacity(25);
        top_dict.extend_from_slice(&[139, 139, 139, 12, 30]); // ROS (0, 0, 0)
        push_int(&mut top_dict, charstrings_offset);
        top_dict.push(17); // CharStrings
        push_int(&mut top_dict, fd_array_offset);
        top_dict.extend_from_slice(&[12, 36]); // FDArray
        push_int(&mut top_dict, fd_select_offset);
        top_dict.extend_from_slice(&[12, 37]); // FDSelect
        debug_assert_eq!(top_dict.len(), 25);
        out.extend_from_slice(&[0, 1, 1, 1, 26]);
        out.extend_from_slice(&top_dict);
        // Empty String INDEX and Global Subrs INDEX.
        out.extend_from_slice(&[0, 0, 0, 0]);
        debug_assert_eq!(out.len(), charstrings_offset as usize);
        // CharStrings INDEX: 1 glyph (endchar = 14).
        out.extend_from_slice(&[0, 1, 1, 1, 2, 14]);
        debug_assert_eq!(out.len(), fd_select_offset as usize);
        // FDSelect format 3: 1 range [0..1) -> FD 0.
        out.extend_from_slice(&[3, 0, 1, 0, 0, 0, 0, 1]);
        debug_assert_eq!(out.len(), fd_array_offset as usize);

        // FDArray INDEX: 11 bytes per Font DICT (`Private` (6, offset)).
        let fd_array_size = 2 + 1 + 4 * (fd_count + 1) + 11 * fd_count;
        let privates_base = fd_array_offset + i32::try_from(fd_array_size).unwrap();
        let private_count = if distinct { fd_count } else { 1 };
        let subrs_offset = privates_base + i32::try_from(private_count * 6).unwrap();

        let fd_count_u16 = u16::try_from(fd_count).unwrap();
        out.extend_from_slice(&fd_count_u16.to_be_bytes());
        out.push(4);
        for index in 0..=fd_count {
            let offset = 1 + u32::try_from(index * 11).unwrap();
            out.extend_from_slice(&offset.to_be_bytes());
        }
        for index in 0..fd_count {
            let private_slot = if distinct { index } else { 0 };
            let private_offset = privates_base + i32::try_from(private_slot * 6).unwrap();
            push_int(&mut out, 6);
            push_int(&mut out, private_offset);
            out.push(18); // Private
        }
        debug_assert_eq!(out.len(), privates_base as usize);

        for index in 0..private_count {
            let private_offset = privates_base + i32::try_from(index * 6).unwrap();
            push_int(&mut out, subrs_offset - private_offset);
            out.push(19); // Subrs
        }
        debug_assert_eq!(out.len(), subrs_offset as usize);

        // Local Subrs INDEX: 1 subroutine of `subr_len` bytes (`return` = 11).
        out.extend_from_slice(&[0, 1, 4]);
        out.extend_from_slice(&1_u32.to_be_bytes());
        let end = 1 + u32::try_from(subr_len).unwrap();
        out.extend_from_slice(&end.to_be_bytes());
        out.resize(out.len() + subr_len, 11);
        out
    }

    #[test]
    fn aliased_fd_array_shares_private_allocation() {
        let bytes = build_cid_cff(10_000, 32 * 1024, false);
        let font = parse(&bytes).expect("aliased FDArray should stay under heap cap");
        assert_eq!(font.width_of_glyph(0).unwrap().to_bits(), 0.0_f32.to_bits());
        let FontKind::Cid { privates, .. } = &font.kind else {
            panic!("expected CID font");
        };
        assert_eq!(privates.len(), 10_000);
        let first = privates[0].as_ref().expect("FD 0 should have Private");
        assert!(
            privates
                .iter()
                .all(|entry| Rc::ptr_eq(entry.as_ref().unwrap(), first))
        );
    }

    #[test]
    fn distinct_fd_array_privates_exceeding_heap_cap_fail() {
        let bytes = build_cid_cff(65, 1024 * 1024, true);
        let err = parse(&bytes).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    /// Appends a CFF `INDEX` containing `items` using 4-byte offsets.
    fn push_index_4(out: &mut Vec<u8>, items: &[&[u8]]) {
        out.extend_from_slice(&u16::try_from(items.len()).unwrap().to_be_bytes());
        if items.is_empty() {
            return;
        }
        out.push(4);
        let mut offset = 1_u32;
        out.extend_from_slice(&offset.to_be_bytes());
        for item in items {
            offset += u32::try_from(item.len()).unwrap();
            out.extend_from_slice(&offset.to_be_bytes());
        }
        for item in items {
            out.extend_from_slice(item);
        }
    }

    /// Builds a multi-font CID CFF `FontSet` with omitted `charset`, shared
    /// `Global Subrs` (containing one `global_subr_len`-byte subroutine), and
    /// either one shared `CharStrings` `INDEX` or one per font.
    fn build_multi_font_cid_cff(
        font_count: usize,
        glyph_count: usize,
        global_subr_len: usize,
        distinct_charstrings: bool,
    ) -> Vec<u8> {
        let mut out = vec![1, 0, 4, 4];
        let names = vec![b"F".as_slice(); font_count];
        push_index_4(&mut out, &names);

        let top_dicts_offset = out.len();
        let top_dict_len = 25;
        let top_dicts_size = 3 + 4 * (font_count + 1) + font_count * top_dict_len;
        out.resize(top_dicts_offset + top_dicts_size, 0);

        // Empty String INDEX.
        out.extend_from_slice(&[0, 0]);
        // Global Subrs INDEX: 1 subroutine (`return` = 11).
        let global_subr = vec![11_u8; global_subr_len];
        push_index_4(&mut out, &[&global_subr]);

        let fd_select_offset = i32::try_from(out.len()).unwrap();
        out.extend_from_slice(&[3, 0, 1, 0, 0, 0]);
        out.extend_from_slice(&u16::try_from(glyph_count).unwrap().to_be_bytes());

        let private_offset = i32::try_from(out.len()).unwrap();
        out.extend_from_slice(&[139, 20]); // defaultWidthX = 0

        let fd_array_offset = i32::try_from(out.len()).unwrap();
        let mut font_dict = Vec::new();
        push_int(&mut font_dict, 2);
        push_int(&mut font_dict, private_offset);
        font_dict.push(18);
        push_index_4(&mut out, &[&font_dict]);

        // CharStrings INDEX(es): first glyph calls global subr 0 (`-107 callgsubr endchar`).
        let first_glyph = [28_u8, 0xff, 0x95, 29, 14];
        let other_glyph = [14_u8];
        let mut glyph_slices = Vec::with_capacity(glyph_count);
        glyph_slices.push(first_glyph.as_slice());
        glyph_slices.resize(glyph_count, other_glyph.as_slice());

        let charstrings_count = if distinct_charstrings { font_count } else { 1 };
        let mut charstrings_offsets = Vec::with_capacity(charstrings_count);
        for _ in 0..charstrings_count {
            charstrings_offsets.push(i32::try_from(out.len()).unwrap());
            push_index_4(&mut out, &glyph_slices);
        }

        // Fill in Top DICT INDEX now that all table offsets are known.
        let mut top_index = Vec::with_capacity(top_dicts_size);
        let mut top_dicts = Vec::with_capacity(font_count);
        for index in 0..font_count {
            let cs_offset = charstrings_offsets[if distinct_charstrings { index } else { 0 }];
            let mut dict = Vec::with_capacity(top_dict_len);
            dict.extend_from_slice(&[139, 139, 139, 12, 30]); // ROS (0, 0, 0)
            push_int(&mut dict, cs_offset);
            dict.push(17);
            push_int(&mut dict, fd_array_offset);
            dict.extend_from_slice(&[12, 36]);
            push_int(&mut dict, fd_select_offset);
            dict.extend_from_slice(&[12, 37]);
            debug_assert_eq!(dict.len(), top_dict_len);
            top_dicts.push(dict);
        }
        let top_refs: Vec<&[u8]> = top_dicts.iter().map(Vec::as_slice).collect();
        push_index_4(&mut top_index, &top_refs);
        debug_assert_eq!(top_index.len(), top_dicts_size);
        out[top_dicts_offset..top_dicts_offset + top_dicts_size].copy_from_slice(&top_index);
        out
    }

    #[test]
    fn multi_font_cff_shares_global_subrs_charstrings_and_lazy_charset() {
        let bytes = build_multi_font_cid_cff(4_000, 1_000, 16 * 1024, false);
        let font = parse(&bytes).expect("shared multi-font CFF should parse cleanly");
        assert_eq!(font.name(), "F");
        assert!(matches!(font.charset, super::Charset::Empty(1_000)));
        assert_eq!(font.charset.gid_for_cid(0), 0);
        assert_eq!(font.charset.gid_for_cid(999), 999);
        assert_eq!(font.charset.gid_for_cid(1_001), 0);
        assert_eq!(font.width_of_glyph(0).unwrap().to_bits(), 0.0_f32.to_bits());
        assert_eq!(
            font.width_of_glyph(500).unwrap().to_bits(),
            0.0_f32.to_bits()
        );
        assert!(font.width_of_glyph(1_000).is_err());
    }

    #[test]
    fn multi_font_cff_distinct_charstrings_exceeding_heap_cap_fail() {
        let bytes = build_multi_font_cid_cff(1_200, 2_500, 1, true);
        let err = parse(&bytes).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }
}
