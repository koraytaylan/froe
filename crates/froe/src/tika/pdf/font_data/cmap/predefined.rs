//! The `CMap` resources `FontBox` ships, as `CMapParser.getExternalCMap`
//! opens them (`getClass().getResourceAsStream(name)`, relative to
//! `org/apache/fontbox/cmap/`), and `CMapManager.getPredefinedCMap`.
//!
//! `predefined.bin` holds, for every entry of the image's
//! `fontbox-2.0.35.jar` by its full path (directories included: Felix
//! answers them as empty streams), what the image's
//! `new CMapParser(false).parse` makes of its bytes — what
//! `parsePredefined` does with the stream ([`external_cmap`] resolves the
//! name as Felix does).
//! `tests/fixtures/tika/generator/PdfFontDataTables.java` wrote it in the
//! image's JVM (`tests/fixtures/tika/pdf-font-data/README.md`). Layout,
//! integers as LEB128 varints (`zz`: zigzag-encoded `int`), strings as a
//! varint byte length and UTF-8:
//!
//! - `FROECMAP`, the resource count, then per resource its name and a
//!   kind byte: 0 = parsed, then the body's byte length and the body;
//!   1 = `IOException`, then its message; 2 = another throwable, then its
//!   class name and message.
//! - A body: `zz` `WMode`; optional (flag byte + string) name and version;
//!   `zz` type; optional registry and ordering; `zz` supplement, minimum
//!   and maximum code length, space mapping; the base (0, or 1 + the index
//!   of the resource whose state this one extends: the target of its
//!   `usecmap`).
//! - Codespace ranges: how many of the base's lead, then the count and
//!   each own range (length, start bytes, end bytes).
//! - `charToUnicode` entries not in the base (or different): runs of
//!   consecutive codes whose strings rise by one in their last unit — each
//!   the code's `zz` delta from the previous run's end, the length, the
//!   first string's unit count, its first unit as a `zz` delta from the
//!   previous run's first unit and its other units.
//! - `codeToCid` likewise: runs of consecutive codes with consecutive
//!   CIDs, as code delta, length and the CID's delta from the previous
//!   run's end.
//! - CID ranges: how many of the base's lead, then the count and each own
//!   range as `zz` deltas (from − previous to, to − from, cid − previous
//!   cid).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use super::super::super::cos::{PdfError, PdfResult};
use super::{CMap, CidRange, CodespaceRange};

/// The derived data.
static DATA: &[u8] = include_bytes!("predefined.bin");

/// One resource of the jar's `cmap` directory.
struct Resource {
    /// The file name (the name `getResourceAsStream` resolves).
    name: String,
    /// What parsing it gives.
    outcome: Outcome,
    /// The decoded `CMap` of a parsed resource.
    cell: OnceLock<PdfResult<CMap>>,
}

/// What `CMapParser.parse` made of a resource.
enum Outcome {
    /// A `CMap`, decoded from these bytes of [`DATA`] on first use.
    Parsed(Range<usize>),
    /// The exception parsing threw.
    Failed(PdfError),
}

/// The resources, read from [`DATA`] once.
fn resources() -> &'static [Resource] {
    static RESOURCES: OnceLock<Vec<Resource>> = OnceLock::new();
    RESOURCES.get_or_init(|| index(DATA).expect("predefined.bin decodes"))
}

/// The data is not what the generator writes: a build defect, which the
/// tests (they decode every resource) rule out.
fn corrupt() -> PdfError {
    panic!("predefined.bin is not what PdfFontDataTables.java writes")
}

/// A cursor over [`DATA`].
struct Reader<'a> {
    /// The bytes.
    data: &'a [u8],
    /// The next byte.
    position: usize,
}

impl Reader<'_> {
    /// One byte.
    fn byte(&mut self) -> PdfResult<u8> {
        let byte = *self.data.get(self.position).ok_or_else(corrupt)?;
        self.position += 1;
        Ok(byte)
    }

    /// `count` bytes.
    fn bytes(&mut self, count: usize) -> PdfResult<&[u8]> {
        let end = self.position.checked_add(count).ok_or_else(corrupt)?;
        let bytes = self.data.get(self.position..end).ok_or_else(corrupt)?;
        self.position = end;
        Ok(bytes)
    }

    /// An unsigned LEB128 varint.
    fn varint(&mut self) -> PdfResult<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(corrupt())
    }

    /// A varint as a `usize`.
    fn count(&mut self) -> PdfResult<usize> {
        usize::try_from(self.varint()?).map_err(|_| corrupt())
    }

    /// A zigzag-encoded `int`.
    fn zigzag(&mut self) -> PdfResult<i32> {
        let value = u32::try_from(self.varint()?).map_err(|_| corrupt())?;
        Ok(((value >> 1) as i32) ^ -((value & 1) as i32))
    }

    /// A string.
    fn string(&mut self) -> PdfResult<String> {
        let length = self.count()?;
        let bytes = self.bytes(length)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| corrupt())
    }

    /// A flagged optional string.
    fn optional_string(&mut self) -> PdfResult<Option<String>> {
        Ok(match self.byte()? {
            0 => None,
            _ => Some(self.string()?),
        })
    }

    /// A UTF-16 unit.
    fn unit(&mut self) -> PdfResult<u16> {
        u16::try_from(self.varint()?).map_err(|_| corrupt())
    }
}

/// Reads the resource table.
fn index(data: &[u8]) -> PdfResult<Vec<Resource>> {
    let mut reader = Reader { data, position: 0 };
    if reader.bytes(8)? != b"FROECMAP" {
        return Err(corrupt());
    }
    let count = reader.count()?;
    let mut resources = Vec::with_capacity(count);
    for _ in 0..count {
        let name = reader.string()?;
        let outcome = match reader.byte()? {
            0 => {
                let length = reader.count()?;
                let start = reader.position;
                reader.bytes(length)?;
                Outcome::Parsed(start..start + length)
            }
            1 => Outcome::Failed(PdfError::Io(reader.string()?)),
            _ => {
                let class = reader.string()?;
                let message = reader.string()?;
                Outcome::Failed(PdfError::Runtime(format!("{class}: {message}")))
            }
        };
        resources.push(Resource {
            name,
            outcome,
            cell: OnceLock::new(),
        });
    }
    Ok(resources)
}

/// The parsed `CMap` of resource `index`.
fn parsed(index: usize) -> PdfResult<&'static CMap> {
    let resource = resources().get(index).ok_or_else(corrupt)?;
    match &resource.outcome {
        Outcome::Parsed(body) => resource
            .cell
            .get_or_init(|| decode(&DATA[body.clone()]))
            .as_ref()
            .map_err(Clone::clone),
        Outcome::Failed(error) => Err(error.clone()),
    }
}

/// Decodes a body.
fn decode(body: &[u8]) -> PdfResult<CMap> {
    let mut reader = Reader {
        data: body,
        position: 0,
    };
    let mut cmap = CMap {
        wmode: reader.zigzag()?,
        name: reader.optional_string()?,
        version: reader.optional_string()?,
        cmap_type: reader.zigzag()?,
        registry: reader.optional_string()?,
        ordering: reader.optional_string()?,
        supplement: reader.zigzag()?,
        min_code_length: usize::try_from(reader.zigzag()?).map_err(|_| corrupt())?,
        max_code_length: usize::try_from(reader.zigzag()?).map_err(|_| corrupt())?,
        space_mapping: reader.zigzag()?,
        ..CMap::default()
    };
    let base = match reader.count()? {
        0 => None,
        index => Some(parsed(index - 1)?),
    };
    if let Some(base) = base {
        cmap.char_to_unicode.clone_from(&base.char_to_unicode);
        cmap.code_to_cid.clone_from(&base.code_to_cid);
    }
    read_codespace(&mut reader, base, &mut cmap)?;
    read_unicode(&mut reader, &mut cmap.char_to_unicode)?;
    read_cids(&mut reader, &mut cmap.code_to_cid)?;
    read_ranges(&mut reader, base, &mut cmap)?;
    // Only the `Adobe-*-UCS2` files map codes to Unicode, every code two
    // bytes (`<XXXX>`), so the space's codes are its mapping's two bytes
    // (`space_codes_are_two_bytes`).
    if cmap.space_mapping != -1 {
        let [_, _, high, low] = cmap.space_mapping.to_be_bytes();
        cmap.space_codes = Some(vec![high, low]);
    }
    Ok(cmap)
}

/// The base's leading ranges (`count` of them) for a list.
fn leading<T: Clone>(
    base: Option<&CMap>,
    list: impl Fn(&CMap) -> &[T],
    count: usize,
) -> PdfResult<Vec<T>> {
    match base {
        None if count == 0 => Ok(Vec::new()),
        None => Err(corrupt()),
        Some(base) => Ok(list(base).get(..count).ok_or_else(corrupt)?.to_vec()),
    }
}

/// The codespace ranges.
fn read_codespace(reader: &mut Reader<'_>, base: Option<&CMap>, cmap: &mut CMap) -> PdfResult<()> {
    let prefix = reader.count()?;
    cmap.codespace_ranges = leading(base, |base| &base.codespace_ranges, prefix)?;
    for _ in 0..reader.count()? {
        let length = reader.count()?;
        let start = reader.bytes(length)?.to_vec();
        let end = reader.bytes(length)?.to_vec();
        cmap.codespace_ranges
            .push(CodespaceRange::from_bounds(start, end));
    }
    Ok(())
}

/// The `charToUnicode` runs.
fn read_unicode(reader: &mut Reader<'_>, map: &mut HashMap<i32, String>) -> PdfResult<()> {
    let (mut previous_end, mut previous_unit) = (0i32, 0i32);
    for _ in 0..reader.count()? {
        let key = previous_end.wrapping_add(reader.zigzag()?);
        let length = reader.count()?;
        let unit_count = reader.count()?;
        let mut units = Vec::with_capacity(unit_count);
        if unit_count > 0 {
            previous_unit = previous_unit.wrapping_add(reader.zigzag()?);
            units.push(u16::try_from(previous_unit).map_err(|_| corrupt())?);
            for _ in 1..unit_count {
                units.push(reader.unit()?);
            }
        }
        for offset in 0..length {
            if offset > 0 {
                let last = units.last_mut().ok_or_else(corrupt)?;
                *last = last.checked_add(1).ok_or_else(corrupt)?;
            }
            let text = String::from_utf16(&units).map_err(|_| corrupt())?;
            map.insert(key.wrapping_add(offset as i32), text);
        }
        previous_end = key.wrapping_add(length as i32);
    }
    Ok(())
}

/// The `codeToCid` runs.
fn read_cids(reader: &mut Reader<'_>, map: &mut HashMap<i32, i32>) -> PdfResult<()> {
    let (mut previous_end, mut previous_cid_end) = (0i32, 0i32);
    for _ in 0..reader.count()? {
        let key = previous_end.wrapping_add(reader.zigzag()?);
        let length = reader.count()? as i32;
        let cid = previous_cid_end.wrapping_add(reader.zigzag()?);
        for offset in 0..length {
            map.insert(key.wrapping_add(offset), cid.wrapping_add(offset));
        }
        previous_end = key.wrapping_add(length);
        previous_cid_end = cid.wrapping_add(length);
    }
    Ok(())
}

/// The CID ranges.
fn read_ranges(reader: &mut Reader<'_>, base: Option<&CMap>, cmap: &mut CMap) -> PdfResult<()> {
    let prefix = reader.count()?;
    cmap.code_to_cid_ranges = leading(base, |base| &base.code_to_cid_ranges, prefix)?;
    let (mut previous_to, mut previous_cid) = (0i32, 0i32);
    for _ in 0..reader.count()? {
        let from = previous_to.wrapping_add(reader.zigzag()?);
        let to = from.wrapping_add(reader.zigzag()?);
        let cid = previous_cid.wrapping_add(reader.zigzag()?);
        cmap.code_to_cid_ranges.push(CidRange {
            from: u16::try_from(from).map_err(|_| corrupt())?,
            to: u16::try_from(to).map_err(|_| corrupt())?,
            cid,
        });
        previous_to = to;
        previous_cid = cid;
    }
    Ok(())
}

/// The directory relative resource names start from (`CMapParser`'s
/// package).
const CMAP_DIRECTORY: &str = "org/apache/fontbox/cmap/";

/// Where `getResourceAsStream(name)` on `CMapParser` looks in the image:
/// the name resolved as the `Class.getResourceAsStream` Javadoc states
/// (a leading `/` dropped, else the package's directory prepended), then Felix's `getResourceLocal` (another leading
/// `/` dropped, but a bare `/` is the bundle root, which has no stream).
/// `None` for the root.
fn resolve(name: &str) -> Option<String> {
    let path = match name.strip_prefix('/') {
        Some(absolute) => absolute.to_owned(),
        None => format!("{CMAP_DIRECTORY}{name}"),
    };
    if path == "/" {
        return None;
    }
    Some(
        path.strip_prefix('/')
            .map_or_else(|| path.clone(), str::to_owned),
    )
}

/// `CMapParser.getExternalCMap(name)` then `parse`: the parse of the
/// `FontBox` jar entry the name resolves to (`ZipFile.getEntry`, which also
/// finds a directory named without its slash; a directory reads as an
/// empty stream), or the `IOException` for one it does not hold. Probed in
/// the image's `OSGi` container (`cmapprobe.jsp`): a resource outside
/// `FontBox`'s own packages is found by Felix's delegation — the JDK's
/// classes through boot delegation, an imported package's bundle, the
/// launcher's class path — which the deployment decides.
pub(super) fn external_cmap(name: &str) -> PdfResult<&'static CMap> {
    let not_found = || {
        PdfError::Io(format!(
            "Error: Could not find referenced cmap stream {name}"
        ))
    };
    let path = resolve(name).ok_or_else(not_found)?;
    let resources = resources();
    let directory = format!("{path}/");
    let index = resources
        .iter()
        .position(|resource| resource.name == path)
        .or_else(|| {
            (!path.ends_with('/'))
                .then(|| {
                    resources
                        .iter()
                        .position(|resource| resource.name == directory)
                })
                .flatten()
        });
    match index {
        Some(index) => parsed(index),
        None if path.starts_with("org/apache/fontbox/") => Err(not_found()),
        None => Err(PdfError::Undecidable(
            crate::tika::Undecidable::Deployment,
            format!("CMap resource {name:?} outside FontBox: the deployment's classes decide"),
        )),
    }
}

/// `CMapManager.getPredefinedCMap(name)`. The manager caches a parse under
/// the name the `CMap` declares: a resource that declares none makes the
/// cache throw `NullPointerException`. Another name than the one asked
/// for (a `FontBox` `CMap` asked for by its absolute path) caches it for
/// that name, which the JVM's earlier parses would then see; the port
/// accepts it when that name's own parse is the same `CMap`, and refuses
/// the order-dependent rest (no `FontBox` entry declares such a name).
pub(super) fn predefined(name: &str) -> PdfResult<&'static CMap> {
    let cmap = external_cmap(name)?;
    match cmap.name() {
        Some(declared) if declared == name => Ok(cmap),
        Some(declared) => match external_cmap(declared) {
            Ok(own) if own == cmap => Ok(cmap),
            _ => Err(PdfError::Undecidable(
                crate::tika::Undecidable::JvmHistory,
                format!("predefined CMap {name} declares the name {declared}"),
            )),
        },
        None => Err(PdfError::Runtime(
            "java.lang.NullPointerException".to_owned(),
        )),
    }
}

/// The resource names, in the jar's sorted order (for the tests).
#[cfg(test)]
pub(super) fn resource_names() -> Vec<&'static str> {
    resources()
        .iter()
        .map(|resource| resource.name.as_str())
        .collect()
}
