//! `FontBox` 2.0.35's `CMap` (`org.apache.fontbox.cmap`): codespace ranges,
//! code → CID and code → Unicode mappings, as `CMapParser` fills them and
//! `PDFBox`'s fonts read them.
//!
//! [`parse_cmap`] is `CMapManager.parseCMap` (an embedded `CMap` stream,
//! e.g. a `/ToUnicode`); [`predefined_cmap`] is
//! `CMapManager.getPredefinedCMap` (a name such as `Identity-H` or
//! `UniJIS-UCS2-H`), served from the parsed form of the `CMap` files
//! `FontBox` ships (`predefined.rs`).

mod java_text;
mod parser;
mod predefined;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use super::super::cos::{PdfError, PdfResult};

/// `CMapManager.parseCMap(stream)` (`new CMapParser().parse`) of an
/// embedded `CMap` stream's decoded bytes.
pub(crate) fn parse_cmap(data: &[u8]) -> PdfResult<CMap> {
    parser::parse(data)
}

/// `CMapManager.getPredefinedCMap(name)`: see [`predefined`].
pub(crate) fn predefined_cmap(name: &str) -> PdfResult<&'static CMap> {
    predefined::predefined(name)
}

/// `CodespaceRange`: per byte, the inclusive bounds a code's byte must lie
/// in (a rectangular range for multi-byte codes).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CodespaceRange {
    /// The lower bound of each byte.
    start: Vec<u8>,
    /// The upper bound of each byte; its length is the code length.
    end: Vec<u8>,
}

impl CodespaceRange {
    /// `new CodespaceRange(startBytes, endBytes)`: a one-byte `<00>` start
    /// stands for zeros of the end's length; other length mismatches throw
    /// an `IllegalArgumentException` (which `CMapParser` wraps in an
    /// `IOException`).
    pub(crate) fn new(start: &[u8], end: &[u8]) -> PdfResult<Self> {
        let start = if start.len() != end.len() && start == [0] {
            vec![0; end.len()]
        } else if start.len() != end.len() {
            return Err(PdfError::Io(
                "java.lang.IllegalArgumentException: The start and the end values must not have \
                 different lengths."
                    .to_owned(),
            ));
        } else {
            start.to_vec()
        };
        Ok(Self {
            start,
            end: end.to_vec(),
        })
    }

    /// Builds a range from bounds of equal length (the predefined data).
    fn from_bounds(start: Vec<u8>, end: Vec<u8>) -> Self {
        Self { start, end }
    }

    /// `getCodeLength`.
    pub(crate) fn code_length(&self) -> usize {
        self.end.len()
    }

    /// `isFullMatch(code, codeLen)`: the length matches and every byte is
    /// within its bounds.
    pub(crate) fn is_full_match(&self, code: &[u8], length: usize) -> bool {
        length == self.code_length()
            && (0..length)
                .all(|index| self.start[index] <= code[index] && code[index] <= self.end[index])
    }
}

/// `CIDRange`: consecutive codes (as Java `char`s) mapped to consecutive
/// CIDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CidRange {
    /// The first code.
    from: u16,
    /// The last code (may lie below `from`: such a range matches nothing).
    to: u16,
    /// The CID of `from`.
    cid: i32,
}

impl CidRange {
    /// `map(char)`: the CID, or -1 when outside the range.
    fn map(self, code: u16) -> i32 {
        if self.from <= code && code <= self.to {
            self.cid
                .wrapping_add(i32::from(code) - i32::from(self.from))
        } else {
            -1
        }
    }

    /// `extend`: grows the range when the new one continues it.
    fn extend(&mut self, from: u16, to: u16, cid: i32) -> bool {
        let continues_codes = i32::from(from) == i32::from(self.to) + 1;
        let continues_cids = cid
            == self
                .cid
                .wrapping_add(i32::from(self.to))
                .wrapping_sub(i32::from(self.from))
                .wrapping_add(1);
        if continues_codes && continues_cids {
            self.to = to;
            true
        } else {
            false
        }
    }
}

/// Indexed codespace ranges for O(1) lookup by `(code_length, first_byte)`.
#[derive(Clone, Debug)]
struct CodespaceIndex {
    /// Whether any 0-byte codespace range exists.
    has_zero: bool,
    /// For 1-byte codes: whether `first_byte` matches any 1-byte range.
    one_byte: [bool; 256],
    /// For 2-, 3-, and 4-byte codes (slots 0, 1, 2): indices into
    /// `CMap::codespace_ranges` grouped by `first_byte`.
    multi_byte: [Option<Box<[Vec<usize>; 256]>>; 3],
    /// Indices into `CMap::codespace_ranges` for lengths greater than 4.
    overflow: Vec<usize>,
}

impl Default for CodespaceIndex {
    fn default() -> Self {
        Self {
            has_zero: false,
            one_byte: [false; 256],
            multi_byte: [None, None, None],
            overflow: Vec::new(),
        }
    }
}

impl CodespaceIndex {
    /// Builds the dispatch index over `ranges`, deduplicating identical ranges.
    fn build(ranges: &[CodespaceRange]) -> Self {
        let mut index = Self::default();
        let mut seen = HashSet::with_capacity(ranges.len());
        for (slot, range) in ranges.iter().enumerate() {
            if !seen.insert(range) {
                continue;
            }
            let len = range.code_length();
            if len == 0 {
                index.has_zero = true;
                continue;
            }
            if range.start.iter().zip(&range.end).any(|(s, e)| s > e) {
                continue;
            }
            let (first_start, first_end) = (range.start[0], range.end[0]);
            if len == 1 {
                for byte in first_start..=first_end {
                    index.one_byte[usize::from(byte)] = true;
                }
            } else if len <= 4 {
                let table = index.multi_byte[len - 2]
                    .get_or_insert_with(|| Box::new(std::array::from_fn(|_| Vec::new())));
                for byte in first_start..=first_end {
                    table[usize::from(byte)].push(slot);
                }
            } else {
                index.overflow.push(slot);
            }
        }
        index
    }

    /// Whether any indexed codespace range fully matches `bytes[..count]`.
    fn matches(&self, ranges: &[CodespaceRange], bytes: &[u8], count: usize) -> bool {
        match count {
            0 => self.has_zero,
            1 => self.one_byte[usize::from(bytes[0])],
            2..=4 => self.multi_byte[count - 2].as_ref().is_some_and(|table| {
                table[usize::from(bytes[0])]
                    .iter()
                    .any(|&slot| ranges[slot].is_full_match(bytes, count))
            }),
            _ => self
                .overflow
                .iter()
                .any(|&slot| ranges[slot].is_full_match(bytes, count)),
        }
    }
}

/// `org.apache.fontbox.cmap.CMap`. Of the inverse Unicode map
/// (`getCodesFromUnicode`) the port keeps the entry for a space, the one
/// text extraction asks for (`PDCIDFontType2.encode(32)`).
#[derive(Clone, Debug)]
pub(crate) struct CMap {
    /// `wmode`.
    wmode: i32,
    /// `cmapName`.
    name: Option<String>,
    /// `cmapVersion`.
    version: Option<String>,
    /// `cmapType`.
    cmap_type: i32,
    /// `registry`.
    registry: Option<String>,
    /// `ordering`.
    ordering: Option<String>,
    /// `supplement`.
    supplement: i32,
    /// `minCodeLength` (starts at 4).
    min_code_length: usize,
    /// `maxCodeLength` (starts at 0).
    max_code_length: usize,
    /// `codespaceRanges`, in order.
    codespace_ranges: Vec<CodespaceRange>,
    /// Seen codespace ranges for O(1) deduplication on insert.
    codespace_seen: HashSet<CodespaceRange>,
    /// Lazy O(1) dispatch index over `codespace_ranges`.
    codespace_index: OnceLock<CodespaceIndex>,
    /// `charToUnicode`.
    char_to_unicode: HashMap<i32, String>,
    /// `codeToCid`.
    code_to_cid: HashMap<i32, i32>,
    /// `codeToCidRanges`, in order.
    code_to_cid_ranges: Vec<CidRange>,
    /// `unicodeToByteCodes.get(" ")`: the codes of the last own mapping to
    /// a single space (`useCmap` copies neither this nor `spaceMapping`).
    space_codes: Option<Vec<u8>>,
    /// `spaceMapping` (-1 when no code maps to a single space).
    space_mapping: i32,
}

impl PartialEq for CMap {
    fn eq(&self, other: &Self) -> bool {
        self.wmode == other.wmode
            && self.name == other.name
            && self.version == other.version
            && self.cmap_type == other.cmap_type
            && self.registry == other.registry
            && self.ordering == other.ordering
            && self.supplement == other.supplement
            && self.min_code_length == other.min_code_length
            && self.max_code_length == other.max_code_length
            && self.codespace_ranges == other.codespace_ranges
            && self.char_to_unicode == other.char_to_unicode
            && self.code_to_cid == other.code_to_cid
            && self.code_to_cid_ranges == other.code_to_cid_ranges
            && self.space_codes == other.space_codes
            && self.space_mapping == other.space_mapping
    }
}

impl Default for CMap {
    fn default() -> Self {
        Self {
            wmode: 0,
            name: None,
            version: None,
            cmap_type: -1,
            registry: None,
            ordering: None,
            supplement: 0,
            min_code_length: 4,
            max_code_length: 0,
            codespace_ranges: Vec::new(),
            codespace_seen: HashSet::new(),
            codespace_index: OnceLock::new(),
            char_to_unicode: HashMap::new(),
            code_to_cid: HashMap::new(),
            code_to_cid_ranges: Vec::new(),
            space_mapping: -1,
            space_codes: None,
        }
    }
}

/// `CMap.toInt(data, dataLen)`: big-endian, Java `int` overflow included.
pub(crate) fn to_int(data: &[u8], length: usize) -> i32 {
    data[..length]
        .iter()
        .fold(0i32, |code, &byte| (code << 8) | i32::from(byte))
}

impl CMap {
    /// `hasCIDMappings`.
    pub(crate) fn has_cid_mappings(&self) -> bool {
        !self.code_to_cid.is_empty() || !self.code_to_cid_ranges.is_empty()
    }

    /// `hasUnicodeMappings`.
    pub(crate) fn has_unicode_mappings(&self) -> bool {
        !self.char_to_unicode.is_empty()
    }

    /// `toUnicode(code)`.
    pub(crate) fn to_unicode(&self, code: i32) -> Option<&str> {
        self.char_to_unicode.get(&code).map(String::as_str)
    }

    /// `readCode(in)` over a `ByteArrayInputStream` holding `data` at
    /// `*position` (as `PDFStreamEngine.showText` calls it): reads the
    /// shortest code length, then byte by byte up to the longest until a
    /// codespace range matches; with no match it moves back to just after
    /// the shortest length and answers those bytes (Adobe Reader's way).
    /// A read past the end yields the byte `0xFF`. With no codespace range
    /// the Java throws `IndexOutOfBoundsException`; with only zero-length
    /// ranges it answers 0 and consumes nothing.
    pub(crate) fn read_code(&self, data: &[u8], position: &mut usize) -> PdfResult<i32> {
        let (minimum, maximum) = (self.min_code_length, self.max_code_length);
        if minimum > maximum {
            return Err(PdfError::Runtime(format!(
                "java.lang.IndexOutOfBoundsException: Range [0, 0 + {minimum}) out of bounds for \
                 length {maximum}"
            )));
        }
        let mut bytes = vec![0u8; maximum];
        let available = data.len().saturating_sub(*position).min(minimum);
        bytes[..available].copy_from_slice(&data[*position..*position + available]);
        *position += available;
        let mark = *position;
        // `for (int i = minCodeLength - 1; i < maxCodeLength; i++)`, byteCount = i + 1.
        for count in minimum..=maximum {
            if self.matches(&bytes, count) {
                return Ok(to_int(&bytes, count));
            }
            if count < maximum {
                bytes[count] = match data.get(*position) {
                    Some(byte) => {
                        *position += 1;
                        *byte
                    }
                    None => 0xFF,
                };
            }
        }
        *position = mark;
        Ok(to_int(&bytes, minimum))
    }

    /// Whether any codespace range fully matches the first `count` bytes.
    fn matches(&self, bytes: &[u8], count: usize) -> bool {
        let index = self
            .codespace_index
            .get_or_init(|| CodespaceIndex::build(&self.codespace_ranges));
        index.matches(&self.codespace_ranges, bytes, count)
    }

    /// `toCID(code)`: the single mappings first, then the ranges in order
    /// (each sees `(char) code`), else 0.
    pub(crate) fn to_cid(&self, code: i32) -> i32 {
        if let Some(cid) = self.code_to_cid.get(&code) {
            return *cid;
        }
        self.code_to_cid_ranges
            .iter()
            .map(|range| range.map(code as u16))
            .find(|cid| *cid != -1)
            .unwrap_or(0)
    }

    /// `addCharMapping(codes, unicode)`. Empty codes throw
    /// `ArrayIndexOutOfBoundsException` (`CMapStrings.getByteValue`).
    fn add_char_mapping(&mut self, codes: &[u8], unicode: String) -> PdfResult<()> {
        if codes.is_empty() {
            return Err(index_out_of_bounds(0, 0));
        }
        let code = to_int(codes, codes.len());
        if unicode == " " {
            self.space_mapping = code;
            self.space_codes = Some(codes.to_vec());
        }
        self.char_to_unicode.insert(code, unicode);
        Ok(())
    }

    /// `addCIDMapping(code, cid)`, which stores `codeToCid.put(cid, code)`:
    /// the parser passes (CID, code), so the map is code → CID after all.
    fn add_cid_mapping(&mut self, code: i32, cid: i32) {
        self.code_to_cid.insert(cid, code);
    }

    /// `addCIDRange(from, to, cid)`: extends the last range when it
    /// continues it.
    fn add_cid_range(&mut self, from: u16, to: u16, cid: i32) {
        let extended = self
            .code_to_cid_ranges
            .last_mut()
            .is_some_and(|last| last.extend(from, to, cid));
        if !extended {
            self.code_to_cid_ranges.push(CidRange { from, to, cid });
        }
    }

    /// `addCodespaceRange` (deduplicating identical ranges).
    fn add_codespace_range(&mut self, range: CodespaceRange) {
        self.max_code_length = self.max_code_length.max(range.code_length());
        self.min_code_length = self.min_code_length.min(range.code_length());
        if self.codespace_seen.insert(range.clone()) {
            self.codespace_ranges.push(range);
            self.codespace_index.take();
        }
    }

    /// `useCmap(cmap)`: appends its codespace and CID ranges and copies its
    /// single mappings over this one's.
    fn use_cmap(&mut self, other: &CMap) {
        for range in &other.codespace_ranges {
            self.add_codespace_range(range.clone());
        }
        self.char_to_unicode.extend(
            other
                .char_to_unicode
                .iter()
                .map(|(code, unicode)| (*code, unicode.clone())),
        );
        self.code_to_cid
            .extend(other.code_to_cid.iter().map(|(code, cid)| (*code, *cid)));
        self.code_to_cid_ranges
            .extend(other.code_to_cid_ranges.iter().copied());
    }

    /// `getWMode`.
    pub(crate) fn wmode(&self) -> i32 {
        self.wmode
    }

    /// `getName`.
    pub(crate) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// `getVersion`.
    #[cfg(test)]
    pub(crate) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// `getType`.
    #[cfg(test)]
    pub(crate) fn cmap_type(&self) -> i32 {
        self.cmap_type
    }

    /// `getRegistry`.
    pub(crate) fn registry(&self) -> Option<&str> {
        self.registry.as_deref()
    }

    /// `getOrdering`.
    pub(crate) fn ordering(&self) -> Option<&str> {
        self.ordering.as_deref()
    }

    /// `getSupplement`.
    #[cfg(test)]
    pub(crate) fn supplement(&self) -> i32 {
        self.supplement
    }

    /// `getSpaceMapping`.
    pub(crate) fn space_mapping(&self) -> i32 {
        self.space_mapping
    }

    /// `getCodesFromUnicode(" ")`.
    pub(crate) fn codes_for_space(&self) -> Option<&[u8]> {
        self.space_codes.as_deref()
    }

    /// The private `minCodeLength`.
    #[cfg(test)]
    pub(crate) fn min_code_length(&self) -> usize {
        self.min_code_length
    }

    /// The private `maxCodeLength`.
    #[cfg(test)]
    pub(crate) fn max_code_length(&self) -> usize {
        self.max_code_length
    }
}

/// Java's `ArrayIndexOutOfBoundsException` for `index` in an array of
/// `length`.
fn index_out_of_bounds(index: i64, length: usize) -> PdfError {
    PdfError::Runtime(format!(
        "java.lang.ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {length}"
    ))
}
