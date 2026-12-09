//! `TextExtractor`'s `FCHARSET_MAP` and `ANSICPG_MAP`, resolved as the
//! image's JDK 21 resolves them.
//!
//! `TextExtractor.getCharset` looks every name up with
//! `CharsetUtils.forName` and falls back to `US-ASCII` when that throws;
//! the canonical names below are what that lookup answers in the image
//! (`tests/fixtures/tika/charsets.txt` records it). The names with no JDK
//! charset — `windows-57003` … `windows-57011`, `windows-709` …
//! `windows-720` — are `US-ASCII`.

/// `US-ASCII`, the fallback.
pub(super) const ASCII: &str = "US-ASCII";
/// `WINDOWS-1252`, the default and `\ansi`.
pub(super) const WINDOWS_1252: &str = "windows-1252";
/// `cp850`, `\pca`.
pub(super) const IBM850: &str = "IBM850";
/// `cp437`, `\pc`.
pub(super) const IBM437: &str = "IBM437";
/// `MacRoman`, `\mac`.
pub(super) const MAC_ROMAN: &str = "x-MacRoman";

/// The charset of `\fcharsetN` (`FCHARSET_MAP`).
pub(super) fn font_charset(number: i32) -> Option<&'static str> {
    Some(match number {
        0 => WINDOWS_1252,
        77 => MAC_ROMAN,
        78 => "Shift_JIS",
        79 | 129 => "x-windows-949",
        80 => "GB2312",
        81 => "Big5",
        82 | 130 => "x-Johab",
        83 => "x-MacHebrew",
        84 => "x-MacArabic",
        85 => "x-MacGreek",
        86 => "x-MacTurkish",
        87 => "x-MacThai",
        88 | 238 => "windows-1250",
        89 | 204 => "windows-1251",
        128 => "windows-31j",
        134 => "x-mswin-936",
        136 => "x-windows-950",
        161 => "windows-1253",
        162 => "windows-1254",
        163 => "windows-1258",
        177 => "windows-1255",
        178 => "windows-1256",
        186 => "windows-1257",
        222 => "x-windows-874",
        254 => IBM437,
        255 => IBM850,
        _ => return None,
    })
}

/// The charset of `\ansicpgN` (`ANSICPG_MAP`; for 710 the last `put`
/// wins).
pub(super) fn ansi_code_page(number: i32) -> Option<&'static str> {
    Some(match number {
        437 => IBM437,
        708 => "ISO-8859-6",
        709 | 710 | 57003..=57011 => ASCII,
        819 => "ISO-8859-1",
        850 => IBM850,
        852 => "IBM852",
        860 => "IBM860",
        862 => "IBM862",
        863 => "IBM863",
        864 => "IBM864",
        865 => "IBM865",
        866 => "IBM866",
        874 => "x-windows-874",
        932 => "windows-31j",
        936 => "x-mswin-936",
        949 => "x-IBM949",
        950 => "x-IBM950",
        1250 => "windows-1250",
        1251 => "windows-1251",
        1252 => WINDOWS_1252,
        1253 => "windows-1253",
        1254 => "windows-1254",
        1255 => "windows-1255",
        1256 => "windows-1256",
        1257 => "windows-1257",
        1258 => "windows-1258",
        1361 => "x-Johab",
        10000 => MAC_ROMAN,
        10001 => "Shift_JIS",
        10004 => "x-MacArabic",
        10005 => "x-MacHebrew",
        10006 => "x-MacGreek",
        10007 => "x-MacCyrillic",
        10029 => "x-MacCentralEurope",
        10081 => "x-MacTurkish",
        57002 => "x-ISCII91",
        _ => return None,
    })
}
