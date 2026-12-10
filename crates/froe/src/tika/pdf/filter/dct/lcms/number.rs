//! The arithmetic `LittleCMS` 2.17 shares between its modules, as the JDK
//! builds it: `-DCMS_DONT_USE_FAST_FLOOR -DCMS_NO_HALF_SUPPORT` (jdk21u
//! `make/modules/java.desktop/lib/Awt2dLibraries.gmk`, `LIBLCMS`'s
//! `EXTRA_CFLAGS`), so `_cmsQuickFloor` is `floor`, exact in every libm:
//! saturation to 16 bits, the 15.16 fixed-point domain, C's casts.

/// `MAX_INPUT_DIMENSIONS`.
pub(super) const MAX_INPUT_DIMENSIONS: usize = 15;
/// `MAX_STAGE_CHANNELS`.
pub(super) const MAX_STAGE_CHANNELS: usize = 128;
/// `cmsMAXCHANNELS`.
pub(super) const MAX_CHANNELS: usize = 16;
/// `MAX_ENCODEABLE_XYZ`.
pub(super) const MAX_ENCODEABLE_XYZ: f64 = 1.0 + 32767.0 / 32768.0;
/// `MATRIX_DET_TOLERANCE`.
pub(super) const MATRIX_DET_TOLERANCE: f64 = 0.0001;
/// `cmsD50X`, `cmsD50Y`, `cmsD50Z`.
pub(super) const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// C's `(int)` of a `double`: truncation, and `INT_MIN` (x86's
/// `cvttsd2si`) for what does not fit.
pub(super) fn c_int(value: f64) -> i32 {
    if value.is_nan() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        i32::MIN
    } else {
        value as i32
    }
}

/// `_cmsQuickFloor`: `(int) floor(val)`.
pub(super) fn quick_floor(value: f64) -> i32 {
    c_int(value.floor())
}

/// `_cmsQuickFloorWord`.
pub(super) fn quick_floor_word(value: f64) -> u16 {
    (u32::from(quick_floor(value - 32767.0) as u16) + 32767) as u16
}

/// `_cmsQuickSaturateWord`.
pub(super) fn quick_saturate_word(value: f64) -> u16 {
    let value = value + 0.5;
    if value <= 0.0 {
        return 0;
    }
    if value >= 65535.0 {
        return 0xffff;
    }
    quick_floor_word(value)
}

/// `_cmsToFixedDomain`.
pub(super) fn to_fixed_domain(value: i32) -> i32 {
    value.wrapping_add(value.wrapping_add(0x7fff) / 0xffff)
}

/// `ROUND_FIXED_TO_INT`.
pub(super) fn round_fixed_to_int(value: i32) -> i32 {
    value.wrapping_add(0x8000) >> 16
}

/// `_cms15Fixed16toDouble`.
pub(super) fn from_s15_fixed16(value: i32) -> f64 {
    f64::from(value) / 65536.0
}

/// `_cms8Fixed8toDouble`.
pub(super) fn from_u8_fixed8(value: u16) -> f64 {
    f64::from(value) / 256.0
}

/// `_cmsQuantizeVal`.
pub(super) fn quantize(index: f64, samples: u32) -> u16 {
    quick_saturate_word(index * 65535.0 / f64::from(samples.wrapping_sub(1)))
}

/// `FROM_8_TO_16`.
pub(super) fn from_8_to_16(value: u8) -> u16 {
    (u16::from(value) << 8) | u16::from(value)
}

/// `FROM_16_TO_8`.
pub(super) fn from_16_to_8(value: u16) -> u8 {
    ((u32::from(value) * 65281 + 8_388_608) >> 24) as u8
}

/// `_cmsLCMScolorSpace`'s and `cmsChannelsOf`'s view of an ICC colour
/// space signature.
pub(super) mod space {
    /// `cmsSigXYZData`.
    pub(in super::super) const XYZ: u32 = 0x5859_5A20;
    /// `cmsSigLabData`.
    pub(in super::super) const LAB: u32 = 0x4C61_6220;
    /// `cmsSigGrayData`.
    pub(in super::super) const GRAY: u32 = 0x4752_4159;
    /// `cmsSigRgbData`.
    pub(in super::super) const RGB: u32 = 0x5247_4220;
    /// `cmsSigCmykData`.
    pub(in super::super) const CMYK: u32 = 0x434D_594B;
    /// `cmsSig1colorData`.
    pub(in super::super) const ONE_COLOR: u32 = 0x3143_4C52;
    /// `cmsSig4colorData`.
    pub(in super::super) const FOUR_COLOR: u32 = 0x3443_4C52;

    /// Every space `cmsChannelsOfColorSpace` and `_cmsLCMScolorSpace` know:
    /// the signature, its channel count, its `PT_*` pixel type.
    const SPACES: [(u32, i32, u32); 42] = [
        (0x4752_4159, 1, 3),   // GRAY
        (0x5247_4220, 3, 4),   // RGB
        (0x434D_5920, 3, 5),   // CMY
        (0x434D_594B, 4, 6),   // CMYK
        (0x5943_6272, 3, 7),   // YCbr
        (0x4C75_7620, 3, 8),   // Luv
        (0x5859_5A20, 3, 9),   // XYZ
        (0x4C61_6220, 3, 10),  // Lab
        (0x4C75_764B, 4, 11),  // LuvK
        (0x4853_5620, 3, 12),  // HSV
        (0x484C_5320, 3, 13),  // HLS
        (0x5978_7920, 3, 14),  // Yxy
        (0x4D43_4831, 1, 15),  // MCH1
        (0x3143_4C52, 1, 15),  // 1CLR
        (0x4D43_4832, 2, 16),  // MCH2
        (0x3243_4C52, 2, 16),  // 2CLR
        (0x4D43_4833, 3, 17),  // MCH3
        (0x3343_4C52, 3, 17),  // 3CLR
        (0x4D43_4834, 4, 18),  // MCH4
        (0x3443_4C52, 4, 18),  // 4CLR
        (0x4D43_4835, 5, 19),  // MCH5
        (0x3543_4C52, 5, 19),  // 5CLR
        (0x4D43_4836, 6, 20),  // MCH6
        (0x3643_4C52, 6, 20),  // 6CLR
        (0x4D43_4837, 7, 21),  // MCH7
        (0x3743_4C52, 7, 21),  // 7CLR
        (0x4D43_4838, 8, 22),  // MCH8
        (0x3843_4C52, 8, 22),  // 8CLR
        (0x4D43_4839, 9, 23),  // MCH9
        (0x3943_4C52, 9, 23),  // 9CLR
        (0x4D43_4841, 10, 24), // MCHA
        (0x4143_4C52, 10, 24), // ACLR
        (0x4D43_4842, 11, 25), // MCHB
        (0x4243_4C52, 11, 25), // BCLR
        (0x4D43_4843, 12, 26), // MCHC
        (0x4343_4C52, 12, 26), // CCLR
        (0x4D43_4844, 13, 27), // MCHD
        (0x4443_4C52, 13, 27), // DCLR
        (0x4D43_4845, 14, 28), // MCHE
        (0x4543_4C52, 14, 28), // ECLR
        (0x4D43_4846, 15, 29), // MCHF
        (0x4643_4C52, 15, 29), // FCLR
    ];

    /// `cmsChannelsOfColorSpace`: -1 for a space it does not know.
    pub(in super::super) fn channels_of_color_space(signature: u32) -> i32 {
        SPACES
            .iter()
            .find(|(known, ..)| *known == signature)
            .map_or(-1, |&(_, count, _)| count)
    }

    /// `cmsChannelsOf`: 3 for a space it does not know.
    pub(in super::super) fn channels_of(signature: u32) -> u32 {
        let count = channels_of_color_space(signature);
        if count < 0 { 3 } else { count as u32 }
    }

    /// `_cmsLCMScolorSpace`: the `PT_*` pixel type, 0 for none.
    pub(in super::super) fn pixel_type(signature: u32) -> u32 {
        SPACES
            .iter()
            .find(|(known, ..)| *known == signature)
            .map_or(0, |&(.., pixel)| pixel)
    }
}
