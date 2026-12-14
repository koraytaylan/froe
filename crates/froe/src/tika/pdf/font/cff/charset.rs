//! `CFFCharset` (with the parser's `Format1Charset`/`Format2Charset`
//! range mappings for CID fonts), `CFFEncoding` and `FDSelect`.

use std::collections::HashMap;

use super::tables::{
    EXPERT_CHARSET, EXPERT_ENCODING, EXPERT_SUBSET_CHARSET, ISO_ADOBE_CHARSET, STANDARD_ENCODING,
    STANDARD_STRINGS,
};
use crate::java_hash::JavaHashSet;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font_data::encoding::Encoding;

/// `CFFParser.RangeMapping`: GIDs `start..=start+left` to CIDs
/// `first..=first+left`.
#[derive(Clone, Copy, Debug)]
pub(super) struct RangeMapping {
    /// `startValue` (`endValue` serves only the GID → CID direction,
    /// which the fonts do not ask).
    start: i32,
    /// `startMappedValue`.
    mapped_start: i32,
    /// `endMappedValue`.
    mapped_end: i32,
}

impl RangeMapping {
    /// `new RangeMapping(startGID, first, nLeft)`.
    pub(super) fn new(start: i32, first: i32, left: i32) -> Self {
        Self {
            start,
            mapped_start: first,
            mapped_end: first.wrapping_add(left),
        }
    }
}

/// Explicit or predefined glyph mappings of a `CFFCharset`.
#[derive(Debug, Default)]
pub(super) struct MappedCharset {
    /// `isCIDFont()`.
    cid: bool,
    /// `sidOrCidToGid`.
    sid_or_cid_to_gid: HashMap<i32, i32>,
    /// `gidToSid`.
    gid_to_sid: HashMap<i32, i32>,
    /// `nameToSid`.
    name_to_sid: HashMap<String, i32>,
    /// `rangesCID2GID` of a format 1 or 2 CID charset.
    ranges: Option<Vec<RangeMapping>>,
}

/// A `CFFCharset`.
#[derive(Debug)]
pub(super) enum Charset {
    /// `EmptyCharset(numCharStrings)`: lazy identity mapping `0..=count`.
    Empty(i32),
    /// Explicit or predefined glyph mappings.
    Mapped(MappedCharset),
}

impl Charset {
    /// An empty charset.
    pub(super) fn new(cid: bool) -> Self {
        Self::Mapped(MappedCharset {
            cid,
            ..MappedCharset::default()
        })
    }

    /// A predefined charset: the SIDs of GIDs 0, 1, …
    fn predefined(table: &[u16]) -> Self {
        let mut charset = Self::new(false);
        for (gid, sid) in table.iter().enumerate() {
            let sid = i32::from(*sid);
            let name = STANDARD_STRINGS[usize::try_from(sid).unwrap_or_default()];
            charset.add_sid(i32::try_from(gid).unwrap_or(i32::MAX), sid, name);
        }
        charset
    }

    /// `CFFISOAdobeCharset.getInstance()`.
    pub(super) fn iso_adobe() -> Self {
        Self::predefined(&ISO_ADOBE_CHARSET)
    }

    /// `CFFExpertCharset.getInstance()`.
    pub(super) fn expert() -> Self {
        Self::predefined(&EXPERT_CHARSET)
    }

    /// `CFFExpertSubsetCharset.getInstance()`.
    pub(super) fn expert_subset() -> Self {
        Self::predefined(&EXPERT_SUBSET_CHARSET)
    }

    /// `EmptyCharset(numCharStrings)`: CIDs 0 to `count` map to
    /// themselves lazily without populating maps.
    pub(super) fn empty(count: i32) -> Self {
        Self::Empty(count)
    }

    /// Starts the range list of a format 1 or 2 CID charset.
    pub(super) fn start_ranges(&mut self) {
        if let Self::Mapped(mapped) = self {
            mapped.ranges = Some(Vec::new());
        }
    }

    /// `rangesCID2GID.add(mapping)`.
    pub(super) fn add_range(&mut self, mapping: RangeMapping) {
        if let Self::Mapped(mapped) = self
            && let Some(ranges) = &mut mapped.ranges
        {
            ranges.push(mapping);
        }
    }

    /// `addSID(gid, sid, name)` (only called on a Type 1-equivalent
    /// charset).
    pub(super) fn add_sid(&mut self, gid: i32, sid: i32, name: &str) {
        if let Self::Mapped(mapped) = self {
            mapped.sid_or_cid_to_gid.insert(sid, gid);
            mapped.gid_to_sid.insert(gid, sid);
            mapped.name_to_sid.insert(name.to_owned(), sid);
        }
    }

    /// `addCID(gid, cid)` (only called on a CID charset).
    pub(super) fn add_cid(&mut self, gid: i32, cid: i32) {
        if let Self::Mapped(mapped) = self {
            mapped.sid_or_cid_to_gid.insert(cid, gid);
        }
    }

    /// Approximate heap bytes retained by explicit charset tables.
    pub(super) fn allocated_bytes(&self) -> usize {
        match self {
            Self::Empty(_) => 0,
            Self::Mapped(mapped) => mapped
                .sid_or_cid_to_gid
                .len()
                .saturating_mul(std::mem::size_of::<(i32, i32)>())
                .saturating_add(
                    mapped
                        .gid_to_sid
                        .len()
                        .saturating_mul(std::mem::size_of::<(i32, i32)>()),
                )
                .saturating_add(
                    mapped
                        .name_to_sid
                        .len()
                        .saturating_mul(std::mem::size_of::<(String, i32)>()),
                )
                .saturating_add(mapped.ranges.as_ref().map_or(0, |ranges| {
                    ranges
                        .len()
                        .saturating_mul(std::mem::size_of::<RangeMapping>())
                })),
        }
    }

    /// `getSIDForGID(gid)`: 0 when unmapped.
    pub(super) fn sid_for_gid(&self, gid: i32) -> i32 {
        match self {
            Self::Empty(_) => 0,
            Self::Mapped(mapped) => mapped.gid_to_sid.get(&gid).copied().unwrap_or(0),
        }
    }

    /// `getGIDForSID(sid)` / the base `getGIDForCID(cid)`: 0 when unmapped.
    fn mapped_gid(&self, sid_or_cid: i32) -> i32 {
        match self {
            Self::Empty(count) => {
                if (0..=*count).contains(&sid_or_cid) {
                    sid_or_cid
                } else {
                    0
                }
            }
            Self::Mapped(mapped) => mapped
                .sid_or_cid_to_gid
                .get(&sid_or_cid)
                .copied()
                .unwrap_or(0),
        }
    }

    /// `getGIDForCID(cid)`: the range mappings of a format 1 or 2
    /// charset first.
    pub(super) fn gid_for_cid(&self, cid: i32) -> i32 {
        if let Self::Mapped(mapped) = self
            && mapped.cid
            && let Some(ranges) = &mapped.ranges
            && let Some(mapping) = ranges
                .iter()
                .find(|mapping| cid >= mapping.mapped_start && cid <= mapping.mapped_end)
        {
            return mapping
                .start
                .wrapping_add(cid.wrapping_sub(mapping.mapped_start));
        }
        self.mapped_gid(cid)
    }

    /// `CFFType1Font.nameToGID(name)`: `getGIDForSID(getSID(name))`.
    pub(super) fn name_to_gid(&self, name: &str) -> i32 {
        match self {
            Self::Empty(_) => 0,
            Self::Mapped(mapped) => {
                self.mapped_gid(mapped.name_to_sid.get(name).copied().unwrap_or(0))
            }
        }
    }
}

/// A `CFFEncoding`: `addCharacterEncoding(code, name)` calls in order.
#[derive(Debug)]
pub(super) struct CffEncoding {
    /// The codes, in the order `codeToName` (a `HashMap(250)`) iterates.
    order: JavaHashSet<i32>,
    /// `codeToName`.
    names: HashMap<i32, String>,
}

impl CffEncoding {
    /// An empty encoding.
    pub(super) fn new() -> Self {
        Self {
            order: JavaHashSet::with_initial_capacity(250),
            names: HashMap::new(),
        }
    }

    /// A predefined encoding: the SIDs of codes 0 to 255.
    fn predefined(table: &[u16; 256]) -> Self {
        let mut encoding = Self::new();
        for (code, sid) in (0..).zip(table) {
            encoding.add(code, STANDARD_STRINGS[usize::from(*sid)]);
        }
        encoding
    }

    /// `CFFStandardEncoding.getInstance()`.
    pub(super) fn standard() -> Self {
        Self::predefined(&STANDARD_ENCODING)
    }

    /// `CFFExpertEncoding.getInstance()`.
    pub(super) fn expert() -> Self {
        Self::predefined(&EXPERT_ENCODING)
    }

    /// `add(code, sid, name)`: `codeToName.put(code, name)`.
    pub(super) fn add(&mut self, code: i32, name: &str) {
        if self.names.insert(code, name.to_owned()).is_none() {
            self.order.insert(code);
        }
    }

    /// `Type1Encoding.fromFontBox(encoding)`: `add` in `codeToName`'s
    /// iteration order.
    pub(super) fn to_type1_encoding(&self) -> Encoding {
        let mut encoding = Encoding::new("built-in (Type 1)");
        for code in self.order.iter() {
            if let Some(name) = self.names.get(code) {
                encoding.add(*code, name);
            }
        }
        encoding
    }
}

/// An `FDSelect`.
#[derive(Debug)]
pub(super) enum FdSelect {
    /// `Format0FDSelect`: the FD of each GID.
    Format0(Vec<i32>),
    /// `Format3FDSelect`: (first GID, FD) ranges and the sentinel.
    Format3 {
        /// `range3`.
        ranges: Vec<(i32, i32)>,
        /// `sentinel`.
        sentinel: i32,
    },
}

impl FdSelect {
    /// Approximate heap bytes retained by this `FDSelect`.
    pub(super) fn allocated_bytes(&self) -> usize {
        match self {
            Self::Format0(fds) => fds.len().saturating_mul(std::mem::size_of::<i32>()),
            Self::Format3 { ranges, .. } => ranges
                .len()
                .saturating_mul(std::mem::size_of::<(i32, i32)>()),
        }
    }

    /// `getFDIndex(gid)`: 0 when unmapped, -1 past the sentinel.
    pub(super) fn fd_index(&self, gid: i32) -> PdfResult<i32> {
        match self {
            Self::Format0(fds) => {
                if gid < i32::try_from(fds.len()).unwrap_or(i32::MAX) {
                    usize::try_from(gid)
                        .ok()
                        .and_then(|index| fds.get(index))
                        .copied()
                        .ok_or_else(|| {
                            PdfError::Runtime(format!(
                                "ArrayIndexOutOfBoundsException: Index {gid} out of bounds"
                            ))
                        })
                } else {
                    Ok(0)
                }
            }
            Self::Format3 { ranges, sentinel } => {
                for (index, &(first, fd)) in ranges.iter().enumerate() {
                    if first <= gid {
                        match ranges.get(index + 1) {
                            Some(&(next, _)) => {
                                if next > gid {
                                    return Ok(fd);
                                }
                            }
                            None => return Ok(if *sentinel > gid { fd } else { -1 }),
                        }
                    }
                }
                Ok(0)
            }
        }
    }
}
