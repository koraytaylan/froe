//! `SupportedTags` of `cmstypes.c`: the types each tag signature may hold
//! and the item count it needs; `_cmsGetTagDescriptor`.

/// `cmsTagDescriptor`: the signature, `ElemCount` and `SupportedTypes`.
pub(super) struct Descriptor {
    /// The tag signature.
    pub(super) signature: u32,
    /// `ElemCount`.
    pub(super) count: u32,
    /// `SupportedTypes`, the first being the default to write.
    pub(super) types: &'static [u32],
}

/// The descriptors, in `SupportedTags` order.
const DESCRIPTORS: [Descriptor; 66] = [
    // `A2B0`
    Descriptor {
        signature: 0x4132_4230,
        count: 1,
        types: &[0x6D66_7432, 0x6D41_4220, 0x6D66_7431],
    },
    // `A2B1`
    Descriptor {
        signature: 0x4132_4231,
        count: 1,
        types: &[0x6D66_7432, 0x6D41_4220, 0x6D66_7431],
    },
    // `A2B2`
    Descriptor {
        signature: 0x4132_4232,
        count: 1,
        types: &[0x6D66_7432, 0x6D41_4220, 0x6D66_7431],
    },
    // `B2A0`
    Descriptor {
        signature: 0x4232_4130,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `B2A1`
    Descriptor {
        signature: 0x4232_4131,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `B2A2`
    Descriptor {
        signature: 0x4232_4132,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `rXYZ`
    Descriptor {
        signature: 0x7258_595A,
        count: 1,
        types: &[0x5859_5A20, 0x17A5_05B8],
    },
    // `gXYZ`
    Descriptor {
        signature: 0x6758_595A,
        count: 1,
        types: &[0x5859_5A20, 0x17A5_05B8],
    },
    // `bXYZ`
    Descriptor {
        signature: 0x6258_595A,
        count: 1,
        types: &[0x5859_5A20, 0x17A5_05B8],
    },
    // `rTRC`
    Descriptor {
        signature: 0x7254_5243,
        count: 1,
        types: &[0x6375_7276, 0x7061_7261, 0x9478_EE00],
    },
    // `gTRC`
    Descriptor {
        signature: 0x6754_5243,
        count: 1,
        types: &[0x6375_7276, 0x7061_7261, 0x9478_EE00],
    },
    // `bTRC`
    Descriptor {
        signature: 0x6254_5243,
        count: 1,
        types: &[0x6375_7276, 0x7061_7261, 0x9478_EE00],
    },
    // `calt`
    Descriptor {
        signature: 0x6361_6C74,
        count: 1,
        types: &[0x6474_696D],
    },
    // `targ`
    Descriptor {
        signature: 0x7461_7267,
        count: 1,
        types: &[0x7465_7874],
    },
    // `chad`
    Descriptor {
        signature: 0x6368_6164,
        count: 9,
        types: &[0x7366_3332],
    },
    // `chrm`
    Descriptor {
        signature: 0x6368_726D,
        count: 1,
        types: &[0x6368_726D],
    },
    // `clro`
    Descriptor {
        signature: 0x636C_726F,
        count: 1,
        types: &[0x636C_726F],
    },
    // `clrt`
    Descriptor {
        signature: 0x636C_7274,
        count: 1,
        types: &[0x636C_7274],
    },
    // `clot`
    Descriptor {
        signature: 0x636C_6F74,
        count: 1,
        types: &[0x636C_7274],
    },
    // `cprt`
    Descriptor {
        signature: 0x6370_7274,
        count: 1,
        types: &[0x7465_7874, 0x6D6C_7563, 0x6465_7363],
    },
    // `dtim`
    Descriptor {
        signature: 0x6474_696D,
        count: 1,
        types: &[0x6474_696D],
    },
    // `dmnd`
    Descriptor {
        signature: 0x646D_6E64,
        count: 1,
        types: &[0x6465_7363, 0x6D6C_7563, 0x7465_7874],
    },
    // `dmdd`
    Descriptor {
        signature: 0x646D_6464,
        count: 1,
        types: &[0x6465_7363, 0x6D6C_7563, 0x7465_7874],
    },
    // `gamt`
    Descriptor {
        signature: 0x6761_6D74,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `kTRC`
    Descriptor {
        signature: 0x6B54_5243,
        count: 1,
        types: &[0x6375_7276, 0x7061_7261],
    },
    // `lumi`
    Descriptor {
        signature: 0x6C75_6D69,
        count: 1,
        types: &[0x5859_5A20],
    },
    // `bkpt`
    Descriptor {
        signature: 0x626B_7074,
        count: 1,
        types: &[0x5859_5A20, 0x17A5_05B8],
    },
    // `wtpt`
    Descriptor {
        signature: 0x7774_7074,
        count: 1,
        types: &[0x5859_5A20, 0x17A5_05B8],
    },
    // `ncl2`
    Descriptor {
        signature: 0x6E63_6C32,
        count: 1,
        types: &[0x6E63_6C32],
    },
    // `pre0`
    Descriptor {
        signature: 0x7072_6530,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `pre1`
    Descriptor {
        signature: 0x7072_6531,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `pre2`
    Descriptor {
        signature: 0x7072_6532,
        count: 1,
        types: &[0x6D66_7432, 0x6D42_4120, 0x6D66_7431],
    },
    // `desc`
    Descriptor {
        signature: 0x6465_7363,
        count: 1,
        types: &[0x6465_7363, 0x6D6C_7563, 0x7465_7874],
    },
    // `pseq`
    Descriptor {
        signature: 0x7073_6571,
        count: 1,
        types: &[0x7073_6571],
    },
    // `tech`
    Descriptor {
        signature: 0x7465_6368,
        count: 1,
        types: &[0x7369_6720],
    },
    // `ciis`
    Descriptor {
        signature: 0x6369_6973,
        count: 1,
        types: &[0x7369_6720],
    },
    // `rig0`
    Descriptor {
        signature: 0x7269_6730,
        count: 1,
        types: &[0x7369_6720],
    },
    // `rig2`
    Descriptor {
        signature: 0x7269_6732,
        count: 1,
        types: &[0x7369_6720],
    },
    // `meas`
    Descriptor {
        signature: 0x6D65_6173,
        count: 1,
        types: &[0x6D65_6173],
    },
    // `psd0`
    Descriptor {
        signature: 0x7073_6430,
        count: 1,
        types: &[0x6461_7461],
    },
    // `psd1`
    Descriptor {
        signature: 0x7073_6431,
        count: 1,
        types: &[0x6461_7461],
    },
    // `psd2`
    Descriptor {
        signature: 0x7073_6432,
        count: 1,
        types: &[0x6461_7461],
    },
    // `psd3`
    Descriptor {
        signature: 0x7073_6433,
        count: 1,
        types: &[0x6461_7461],
    },
    // `ps2s`
    Descriptor {
        signature: 0x7073_3273,
        count: 1,
        types: &[0x6461_7461],
    },
    // `ps2i`
    Descriptor {
        signature: 0x7073_3269,
        count: 1,
        types: &[0x6461_7461],
    },
    // `vued`
    Descriptor {
        signature: 0x7675_6564,
        count: 1,
        types: &[0x6465_7363, 0x6D6C_7563, 0x7465_7874],
    },
    // `bfd`
    Descriptor {
        signature: 0x6266_6420,
        count: 1,
        types: &[0x6266_6420],
    },
    // `crdi`
    Descriptor {
        signature: 0x6372_6469,
        count: 1,
        types: &[0x6372_6469],
    },
    // `D2B0`
    Descriptor {
        signature: 0x4432_4230,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `D2B1`
    Descriptor {
        signature: 0x4432_4231,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `D2B2`
    Descriptor {
        signature: 0x4432_4232,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `D2B3`
    Descriptor {
        signature: 0x4432_4233,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `B2D0`
    Descriptor {
        signature: 0x4232_4430,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `B2D1`
    Descriptor {
        signature: 0x4232_4431,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `B2D2`
    Descriptor {
        signature: 0x4232_4432,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `B2D3`
    Descriptor {
        signature: 0x4232_4433,
        count: 1,
        types: &[0x6D70_6574],
    },
    // `scrd`
    Descriptor {
        signature: 0x7363_7264,
        count: 1,
        types: &[0x6465_7363],
    },
    // `view`
    Descriptor {
        signature: 0x7669_6577,
        count: 1,
        types: &[0x7669_6577],
    },
    // `scrn`
    Descriptor {
        signature: 0x7363_726E,
        count: 1,
        types: &[0x7363_726E],
    },
    // `vcgt`
    Descriptor {
        signature: 0x7663_6774,
        count: 1,
        types: &[0x7663_6774],
    },
    // `meta`
    Descriptor {
        signature: 0x6D65_7461,
        count: 1,
        types: &[0x6469_6374],
    },
    // `psid`
    Descriptor {
        signature: 0x7073_6964,
        count: 1,
        types: &[0x7073_6964],
    },
    // `dscm`
    Descriptor {
        signature: 0x6473_636D,
        count: 1,
        types: &[0x6D6C_7563],
    },
    // `cicp`
    Descriptor {
        signature: 0x6369_6370,
        count: 1,
        types: &[0x6369_6370],
    },
    // `arts`
    Descriptor {
        signature: 0x6172_7473,
        count: 9,
        types: &[0x7366_3332],
    },
    // `MHC2`
    Descriptor {
        signature: 0x4D48_4332,
        count: 1,
        types: &[0x4D48_4332],
    },
];

/// `_cmsGetTagDescriptor`.
pub(super) fn descriptor(signature: u32) -> Option<&'static Descriptor> {
    DESCRIPTORS
        .iter()
        .find(|descriptor| descriptor.signature == signature)
}
