//! `ICC_Profile.getInstance(byte[])` up to the point where `LittleCMS` takes
//! over: `ProfileDataVerifier.verify` and `verifyHeader`.
//!
//! A profile that passes both goes to `LittleCMS` (`loadProfile`), the
//! port of which lives in [`super::lcms`]. A profile that fails them never
//! reaches `LittleCMS`.

use super::lcms::Profile;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `HEADER_SIZE`.
const HEADER_SIZE: usize = 128;
/// `TOC_OFFSET`.
const TABLE_OFFSET: usize = HEADER_SIZE + 4;
/// `TOC_RECORD_SIZE`.
const TABLE_RECORD: usize = 12;
/// `MAX_TAG_COUNT`.
const MAXIMUM_TAGS: i32 = 100;
/// `PROFILE_FILE_SIGNATURE` (`acsp`).
const SIGNATURE: i32 = 0x6163_7370;

/// `icSigInputClass` .. `icSigNamedColorClass`.
const CLASSES: [i32; 7] = [
    0x7363_6E72,
    0x6D6E_7472,
    0x7072_7472,
    0x6C69_6E6B,
    0x7370_6163,
    0x6162_7374,
    0x6e6d_636c,
];
/// `icSigLinkClass`.
const LINK_CLASS: i32 = 0x6C69_6E6B;
/// `icSigXYZData`.
const XYZ: i32 = 0x5859_5A20;
/// `icSigLabData`.
const LAB: i32 = 0x4C61_6220;

/// The colour spaces `iccCStoJCS` knows.
const SPACES: [i32; 25] = [
    XYZ,
    LAB,
    0x4C75_7620,
    0x5943_6272,
    0x5978_7920,
    0x5247_4220,
    0x4752_4159,
    0x4853_5620,
    0x484C_5320,
    0x434D_594B,
    0x434D_5920,
    0x3243_4C52,
    0x3343_4C52,
    0x3443_4C52,
    0x3543_4C52,
    0x3643_4C52,
    0x3743_4C52,
    0x3843_4C52,
    0x3943_4C52,
    0x4143_4C52,
    0x4243_4C52,
    0x4343_4C52,
    0x4443_4C52,
    0x4543_4C52,
    0x4643_4C52,
];

/// A big-endian `int` at `offset` (`readInt32`, `intFromBigEndian`).
fn integer(data: &[u8], offset: usize) -> i32 {
    i32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// `IllegalArgumentException(message)`.
fn illegal(message: &str) -> PdfError {
    PdfError::Runtime(format!("java.lang.IllegalArgumentException: {message}"))
}

/// `ProfileDataVerifier.verify(data)`.
fn verify(data: &[u8]) -> PdfResult<()> {
    let invalid = || illegal("Invalid ICC Profile Data");
    if data.len() < TABLE_OFFSET {
        return Err(invalid());
    }
    let size = integer(data, 0);
    let tag_count = integer(data, HEADER_SIZE);
    if !(0..=MAXIMUM_TAGS).contains(&tag_count) {
        return Err(invalid());
    }
    if i64::from(size) < (TABLE_OFFSET + tag_count as usize * TABLE_RECORD) as i64
        || size as usize > data.len()
    {
        return Err(invalid());
    }
    if integer(data, 36) != SIGNATURE {
        return Err(invalid());
    }
    for index in 0..tag_count as usize {
        let record = TABLE_OFFSET + index * TABLE_RECORD;
        let offset = integer(data, record + 4);
        let length = integer(data, record + 8);
        if offset < TABLE_OFFSET as i32 || offset > size {
            return Err(invalid());
        }
        if length < 0 || length > i32::MAX - offset || length + offset > size {
            return Err(invalid());
        }
    }
    Ok(())
}

/// `verifyHeader(header)`: the class, the colour space, the PCS, the
/// rendering intent.
fn verify_header(data: &[u8]) -> PdfResult<()> {
    let class = integer(data, 12);
    if !CLASSES.contains(&class) {
        return Err(illegal("Unknown profile class"));
    }
    if !SPACES.contains(&integer(data, 16)) {
        return Err(illegal("Unknown color space"));
    }
    let connection = integer(data, 20);
    if class == LINK_CLASS {
        if !SPACES.contains(&connection) {
            return Err(illegal("Unknown color space"));
        }
    } else if connection != XYZ && connection != LAB {
        return Err(illegal("Unexpected PCS type"));
    }
    let intent = u16::from_be_bytes([data[66], data[67]]);
    if intent > 3 {
        return Err(illegal("Unknown Rendering Intent"));
    }
    Ok(())
}

/// `ICC_Profile.getInstance(data)`: the Java checks' exception, or the
/// profile `LittleCMS` opened (`IllegalArgumentException("Invalid profile
/// data")` when it cannot).
pub(super) fn get_instance(data: &[u8]) -> PdfResult<Profile> {
    verify(data)?;
    verify_header(data)?;
    Profile::load(data).ok_or_else(|| illegal("Invalid profile data"))
}

/// `ICC_Profile.getNumComponents()` of a profile [`get_instance`] took.
pub(super) fn components(data: &[u8]) -> usize {
    match integer(data, 16) {
        0x4752_4159 => 1,
        0x3243_4C52 => 2,
        0x434D_594B | 0x3443_4C52 => 4,
        // `5CLR` to `9CLR`, `ACLR` to `FCLR`.
        space if space & 0x00FF_FFFF == 0x0043_4C52 => match space >> 24 {
            digit @ 0x35..=0x39 => digit as usize - 0x30,
            letter @ 0x41..=0x46 => letter as usize - 0x41 + 10,
            _ => 3,
        },
        _ => 3,
    }
}
