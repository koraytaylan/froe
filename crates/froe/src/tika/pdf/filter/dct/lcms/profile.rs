//! `cmsio0.c`: a profile opened from memory (`cmsOpenProfileFromMem`),
//! its tag directory, `cmsReadTag` with its cache of cooked tags, and the
//! outcome of serialising it (`cmsSaveProfileToMem`).

use std::rc::Rc;

use super::curve::ToneCurve;
use super::number::from_s15_fixed16;
use super::pipeline::Pipeline;
use super::tags::descriptor;
use super::{signal, signature_text, types};

/// `cmsMagicNumber` (`acsp`).
const MAGIC: u32 = 0x6163_7370;
/// `MAX_TABLE_TAG`.
const MAXIMUM_TAGS: u32 = 100;
/// `cmsSigLinkClass`.
pub(super) const LINK_CLASS: u32 = 0x6C69_6E6B;
/// `cmsSigAbstractClass`.
pub(super) const ABSTRACT_CLASS: u32 = 0x6162_7374;
/// `cmsSigNamedColorClass`.
pub(super) const NAMED_CLASS: u32 = 0x6E6D_636C;
/// `cmsSigOutputClass`.
pub(super) const OUTPUT_CLASS: u32 = 0x7072_7472;

/// The memory `cmsIOHANDLER` of a profile, over the whole buffer Java
/// handed in.
pub(super) struct Io<'a> {
    /// The block.
    data: &'a [u8],
    /// `Pointer`.
    pointer: u32,
}

impl<'a> Io<'a> {
    /// `cmsOpenIOhandlerFromMem(.., "r")`.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, pointer: 0 }
    }

    /// `ReportedSize`.
    pub(super) fn size(&self) -> u32 {
        self.data.len() as u32
    }

    /// `MemoryTell`.
    pub(super) fn tell(&self) -> u32 {
        self.pointer
    }

    /// `MemorySeek`.
    pub(super) fn seek(&mut self, offset: u32) -> bool {
        if offset > self.size() {
            signal(6, "Too few data; probably corrupted profile");
            return false;
        }
        self.pointer = offset;
        true
    }

    /// The bytes left after the pointer.
    pub(super) fn remaining(&self) -> u32 {
        self.size() - self.pointer
    }

    /// `MemoryRead(.., size, count)`: the block, or the error C reports.
    pub(super) fn read(&mut self, size: u32, count: u32) -> Option<&'a [u8]> {
        let length = size.wrapping_mul(count);
        if u64::from(self.pointer) + u64::from(length) > u64::from(self.size()) {
            signal(
                5,
                &format!(
                    "Read from memory error. Got {} bytes, block should be of {} bytes",
                    self.remaining() as i32,
                    length as i32
                ),
            );
            return None;
        }
        let start = self.pointer as usize;
        self.pointer += length;
        Some(&self.data[start..start + length as usize])
    }

    /// Element-by-element reads of `size` bytes that run out: the ones
    /// that fit, then the failing one.
    pub(super) fn exhaust(&mut self, size: u32) {
        self.pointer += self.remaining() / size * size;
        self.read(size, 1);
    }

    /// `_cmsReadUInt8Number`.
    pub(super) fn u8(&mut self) -> Option<u8> {
        self.read(1, 1).map(|bytes| bytes[0])
    }

    /// `_cmsReadUInt16Number`.
    pub(super) fn u16(&mut self) -> Option<u16> {
        self.read(2, 1)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// `_cmsReadUInt32Number`.
    pub(super) fn u32(&mut self) -> Option<u32> {
        self.read(4, 1)
            .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// `_cmsRead15Fixed16Number`.
    pub(super) fn s15(&mut self) -> Option<f64> {
        self.u32().map(|value| from_s15_fixed16(value as i32))
    }

    /// `_cmsReadFloat32Number`: none beyond ±1e20, for `NaN`, infinities
    /// and subnormals.
    pub(super) fn float32(&mut self) -> Option<f32> {
        let value = f32::from_bits(self.u32()?);
        let wide = f64::from(value);
        if !(-1e20..=1e20).contains(&wide) {
            return None;
        }
        (value == 0.0 || value.is_normal()).then_some(value)
    }

    /// `_cmsReadXYZNumber`.
    pub(super) fn xyz(&mut self) -> Option<[f64; 3]> {
        let bytes = self.read(12, 1)?;
        let number = |index: usize| {
            from_s15_fixed16(i32::from_be_bytes([
                bytes[index],
                bytes[index + 1],
                bytes[index + 2],
                bytes[index + 3],
            ]))
        };
        Some([number(0), number(4), number(8)])
    }

    /// `_cmsReadTypeBase`: 0 when it cannot be read.
    pub(super) fn type_base(&mut self) -> u32 {
        self.read(8, 1).map_or(0, |bytes| {
            u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        })
    }

    /// `_cmsReadAlignment`.
    pub(super) fn alignment(&mut self) -> bool {
        let at = self.tell();
        let next = at.wrapping_add(3) & !3;
        let skip = next.wrapping_sub(at);
        if skip == 0 {
            return true;
        }
        if skip > 4 {
            return false;
        }
        self.read(skip, 1).is_some()
    }

    /// `_cmsReadUInt16Array`, element by element (a short block fails at
    /// the first element that does not fit). The caller has checked the
    /// allocation.
    pub(super) fn u16_array(&mut self, count: u32) -> Option<Vec<u16>> {
        if count > self.remaining() / 2 {
            self.exhaust(2);
            return None;
        }
        let bytes = self.read(2, count)?;
        Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect(),
        )
    }
}

/// A cooked tag: what its type's reader built.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a profile cooks a handful of tags, each kept once behind an `Rc`"
)]
pub(super) enum Value {
    /// `cmsCIEXYZ`.
    Xyz([f64; 3]),
    /// `cmsToneCurve`.
    Curve(ToneCurve),
    /// `cmsPipeline`.
    Pipeline(Pipeline),
    /// An `sf32` array (`chad`), which nothing here looks into.
    Array,
    /// A colorant table (`cmsNAMEDCOLORLIST`), which nothing here looks
    /// into.
    Colorants,
}

/// A tag directory entry.
struct Tag {
    /// `TagNames`.
    name: u32,
    /// `TagOffsets`.
    offset: u32,
    /// `TagSizes`.
    size: u32,
    /// `TagLinked`.
    linked: u32,
    /// `TagTypeHandlers` and `TagPtrs` once read.
    cooked: Option<(u32, Rc<Value>)>,
}

/// `_cmsICCPROFILE` opened from memory.
pub(crate) struct Profile {
    /// The memory block.
    data: Vec<u8>,
    /// `DeviceClass`.
    pub(super) class: u32,
    /// `ColorSpace`.
    pub(super) color_space: u32,
    /// `PCS`.
    pub(super) pcs: u32,
    /// `Version`, validated.
    pub(super) version: u32,
    /// The tag directory.
    tags: Vec<Tag>,
}

/// A big-endian `u32` of the header.
fn header_u32(header: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        header[offset],
        header[offset + 1],
        header[offset + 2],
        header[offset + 3],
    ])
}

/// `_validatedVersion` on the big-endian word.
fn validated_version(raw: u32) -> u32 {
    let [major, minor, _, _] = raw.to_be_bytes();
    let major = major.min(0x09);
    let minor = (minor & 0xf0).min(0x90) | (minor & 0x0f).min(0x09);
    u32::from_be_bytes([major, minor, 0, 0])
}

/// `validDeviceClass`.
fn valid_class(class: u32) -> bool {
    matches!(
        class,
        0 | 0x7363_6E72
            | 0x6D6E_7472
            | OUTPUT_CLASS
            | LINK_CLASS
            | ABSTRACT_CLASS
            | 0x7370_6163
            | NAMED_CLASS
    )
}

/// `CompatibleTypes` of two signatures' descriptors.
fn compatible(first: u32, second: u32) -> bool {
    match (descriptor(first), descriptor(second)) {
        (Some(first), Some(second)) => first.count == second.count && first.types == second.types,
        _ => false,
    }
}

impl Profile {
    /// `cmsOpenProfileFromMem` and `_cmsReadHeader`.
    pub(super) fn open(data: &[u8]) -> Option<Self> {
        let mut io = Io::new(data);
        let header = io.read(128, 1)?;
        if header_u32(header, 36) != MAGIC {
            signal(11, "not an ICC profile, invalid signature");
            return None;
        }
        let class = header_u32(header, 12);
        let version = validated_version(header_u32(header, 8));
        if version > 0x0500_0000 {
            signal(8, &format!("Unsupported profile version '0x{version:x}'"));
            return None;
        }
        if !valid_class(class) {
            signal(8, &format!("Unsupported device class '0x{class:x}'"));
            return None;
        }
        let header_size = header_u32(header, 0).min(io.size());
        let count = io.u32()?;
        if count > MAXIMUM_TAGS {
            signal(2, &format!("Too many tags ({})", count as i32));
            return None;
        }
        let mut tags: Vec<Tag> = Vec::new();
        for _ in 0..count {
            let (name, offset, size) = (io.u32()?, io.u32()?, io.u32()?);
            let end = offset.wrapping_add(size);
            if size == 0 || offset == 0 || end > header_size || end < offset {
                continue;
            }
            let mut linked = 0;
            for earlier in &tags {
                if earlier.offset == offset
                    && earlier.size == size
                    && compatible(earlier.name, name)
                {
                    linked = earlier.name;
                }
            }
            tags.push(Tag {
                name,
                offset,
                size,
                linked,
                cooked: None,
            });
        }
        for (index, tag) in tags.iter().enumerate() {
            if tags
                .iter()
                .enumerate()
                .any(|(other, entry)| other != index && entry.name == tag.name)
            {
                signal(2, "Duplicate tag found");
                return None;
            }
        }
        Some(Self {
            data: data.to_vec(),
            class,
            color_space: header_u32(header, 16),
            pcs: header_u32(header, 20),
            version,
            tags,
        })
    }

    /// `cmsGetProfileVersion`: the BCD version as a decimal.
    fn version_number(&self) -> f64 {
        let digits = self.version >> 16;
        let decimal = (digits >> 8) * 100 + ((digits >> 4) & 0xf) * 10 + (digits & 0xf);
        f64::from(decimal) / 100.0
    }

    /// `_cmsSearchTag`.
    fn search(&self, signature: u32, follow_links: bool) -> Option<usize> {
        let mut signature = signature;
        loop {
            let index = self.tags.iter().position(|tag| tag.name == signature)?;
            let linked = self.tags[index].linked;
            if !follow_links || linked == 0 {
                return Some(index);
            }
            signature = linked;
        }
    }

    /// `cmsIsTag`.
    pub(super) fn has_tag(&self, signature: u32) -> bool {
        self.search(signature, false).is_some()
    }

    /// `cmsReadTag`: the cooked value, read on first use; a failure
    /// leaves the tag uncooked.
    pub(super) fn read_tag(&mut self, signature: u32) -> Option<Rc<Value>> {
        let index = self.search(signature, true)?;
        if let Some((base, value)) = &self.tags[index].cooked {
            if descriptor(signature).is_some_and(|descriptor| descriptor.types.contains(base)) {
                return Some(Rc::clone(value));
            }
            self.tags[index].cooked = None;
            return None;
        }
        let Tag { offset, size, .. } = self.tags[index];
        if size < 8 {
            return None;
        }
        let mut io = Io::new(&self.data);
        if !io.seek(offset) {
            return None;
        }
        let Some(descriptor) = descriptor(signature) else {
            signal(
                8,
                &format!("Unknown tag type '{}' found.", signature_text(signature)),
            );
            return None;
        };
        let base = io.type_base();
        if base == 0 || !descriptor.types.contains(&base) {
            return None;
        }
        let Some((value, items)) = types::read(&mut io, base, size - 8) else {
            signal(
                12,
                &format!("Corrupted tag '{}'", signature_text(signature)),
            );
            return None;
        };
        if items < descriptor.count {
            signal(
                12,
                &format!(
                    "'{}' Inconsistent number of items: expected {}, got {}",
                    signature_text(signature),
                    descriptor.count,
                    items
                ),
            );
            return None;
        }
        let value = Rc::new(value);
        self.tags[index].cooked = Some((base, Rc::clone(&value)));
        Some(value)
    }

    /// `_cmsGetTagTrueType` of a tag just read.
    pub(super) fn true_type(&self, signature: u32) -> u32 {
        self.search(signature, true)
            .and_then(|index| self.tags[index].cooked.as_ref())
            .map_or(0, |(base, _)| *base)
    }

    /// `cmsSaveProfileToMem`'s `SaveTags`: whether serialising succeeds
    /// (raw copies of the tags not read; the cooked ones written back
    /// through the type `DecideType` picks), signalling what fails.
    pub(super) fn save(&self) -> bool {
        let version = self.version_number();
        for tag in &self.tags {
            let Some((_, value)) = &tag.cooked else {
                continue;
            };
            if tag.linked != 0 {
                continue;
            }
            let Some(descriptor) = descriptor(tag.name) else {
                continue;
            };
            let kind = types::decide(tag.name, version, value).unwrap_or(descriptor.types[0]);
            if !types::writable(kind, value) {
                signal(
                    7,
                    &format!("Couldn't write type '{}'", signature_text(kind)),
                );
                return false;
            }
        }
        true
    }

    /// `cmsGetEncodedICCversion`.
    pub(super) fn encoded_version(&self) -> u32 {
        self.version
    }
}
