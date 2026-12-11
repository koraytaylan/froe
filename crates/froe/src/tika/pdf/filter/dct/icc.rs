//! `ICC_Profile.getInstance(byte[])` as the JPEG reader uses it on an
//! embedded profile: the header and tag-table checks (ICC.1 §7.2–§7.3)
//! with the JDK's exception texts, then the profile loaded into
//! `LittleCMS`; and the component count `ICC_ColorSpace` derives from the
//! colour space signature.
//!
//! Written clean-room from `docs/clean-room/spec-java-imageio-jpeg.md`
//! §2.5, the `java.awt.color.ICC_Profile` and `ColorSpace` Javadoc,
//! ICC.1:2022 and black-box probes (`tests/fixtures/clean-room/
//! wp15-imageio-jpeg/`); no JDK or prior-port source consulted.

use super::lcms::{self, Profile};

/// The header size.
const HEADER: usize = 128;
/// The most tags a profile may declare.
const MAXIMUM_TAGS: i32 = 100;
/// `acsp`.
const MAGIC: u32 = 0x6163_7370;
/// The profile classes `ICC_Profile` knows.
const CLASSES: [&[u8; 4]; 7] = [
    b"scnr", b"mntr", b"prtr", b"link", b"spac", b"abst", b"nmcl",
];
/// `link`.
const LINK: &[u8; 4] = b"link";
/// The colour spaces `ICC_Profile` knows, with their component counts.
const SPACES: [(&[u8; 4], usize); 25] = [
    (b"XYZ ", 3),
    (b"Lab ", 3),
    (b"Luv ", 3),
    (b"YCbr", 3),
    (b"Yxy ", 3),
    (b"RGB ", 3),
    (b"GRAY", 1),
    (b"HSV ", 3),
    (b"HLS ", 3),
    (b"CMYK", 4),
    (b"CMY ", 3),
    (b"2CLR", 2),
    (b"3CLR", 3),
    (b"4CLR", 4),
    (b"5CLR", 5),
    (b"6CLR", 6),
    (b"7CLR", 7),
    (b"8CLR", 8),
    (b"9CLR", 9),
    (b"ACLR", 10),
    (b"BCLR", 11),
    (b"CCLR", 12),
    (b"DCLR", 13),
    (b"ECLR", 14),
    (b"FCLR", 15),
];

/// The `IllegalArgumentException` message for a malformed profile.
const INVALID: &str = "Invalid ICC Profile Data";

/// A big-endian `int` of the data.
fn int_at(data: &[u8], offset: usize) -> i32 {
    i32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// The four bytes at `offset`.
fn signature_at(data: &[u8], offset: usize) -> [u8; 4] {
    [
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ]
}

/// The size and tag-table checks: whether the data is a well-formed
/// profile.
fn well_formed(data: &[u8]) -> bool {
    if data.len() < HEADER + 4 {
        return false;
    }
    let count = int_at(data, HEADER);
    if !(0..=MAXIMUM_TAGS).contains(&count) {
        return false;
    }
    let size = i64::from(int_at(data, 0));
    let table_end = (HEADER + 4) as i64 + 12 * i64::from(count);
    if size < table_end || size > data.len() as i64 {
        return false;
    }
    if int_at(data, 36) as u32 != MAGIC {
        return false;
    }
    (0..count as usize).all(|index| {
        let entry = HEADER + 4 + 12 * index;
        let offset = i64::from(int_at(data, entry + 4));
        let length = i64::from(int_at(data, entry + 8));
        offset >= (HEADER + 4) as i64
            && offset <= size
            && length >= 0
            && offset + length <= i64::from(i32::MAX)
            && offset + length <= size
    })
}

/// The component count of a colour space signature known to
/// `ICC_Profile`.
fn components_of(space: [u8; 4]) -> Option<usize> {
    SPACES
        .iter()
        .find(|(known, _)| **known == space)
        .map(|&(_, count)| count)
}

/// `ICC_Profile.getInstance(data)`: the loaded profile, or the
/// `IllegalArgumentException` message.
pub(super) fn get_instance(data: &[u8]) -> Result<Profile, &'static str> {
    if !well_formed(data) {
        return Err(INVALID);
    }
    let class = signature_at(data, 12);
    if !CLASSES.contains(&&class) {
        return Err("Unknown profile class");
    }
    let space = signature_at(data, 16);
    if components_of(space).is_none() {
        return Err("Unknown color space");
    }
    let pcs = signature_at(data, 20);
    let pcs_known = if &class == LINK {
        components_of(pcs).is_some()
    } else {
        &pcs == b"XYZ " || &pcs == b"Lab "
    };
    if !pcs_known {
        return Err("Unexpected PCS type");
    }
    if u16::from_be_bytes([data[66], data[67]]) > 3 {
        return Err("Unknown Rendering Intent");
    }
    lcms::open(data).ok_or("Invalid profile data")
}

/// The number of components `ICC_ColorSpace` gives a profile: from its
/// colour space signature, 3 for one it does not know.
pub(super) fn component_count(profile: &Profile) -> usize {
    components_of(lcms::color_space_of(profile).to_be_bytes()).unwrap_or(3)
}
