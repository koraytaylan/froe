//! The `InputStreamReader` path against the image, with the JDK decoders
//! the XML corpus needs: `UTF_8`, `UnicodeDecoder` (the UTF-16 family) and
//! `UTF_32Coder` ported here as test decoders, `DoubleByte.Decoder` and
//! `EUC_JP.Decoder` over the tables `tests/fixtures/tika/xml/tables/
//! Decoders.java` dumped from the image's JDK (`decoders.zip`), and the
//! single-byte charsets from the same dump and `charsets.txt`.
//!
//! With them every vector of the `xml` corpus that reads through a JDK
//! decoder (multi-byte charsets, EBCDIC through the `BufferedReader`,
//! chunked and one-character reads) must match the image's text.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{CoderResult, JavaDecoder};
use crate::tika::{ExtractionError, JavaCharsets, Metadata, Options};

thread_local! {
    /// Whether this test thread reads with the test decoders.
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// The test decoder for `charset`, when the thread enabled them.
pub(crate) fn decoder(charset: &str) -> Option<Box<dyn JavaDecoder>> {
    if !ENABLED.with(Cell::get) {
        return None;
    }
    let tables = tables();
    let unicode = |expected, default| -> Box<dyn JavaDecoder> {
        Box::new(Utf16 {
            expected,
            current: expected,
            default,
        })
    };
    let utf32 = |expected| -> Box<dyn JavaDecoder> {
        Box::new(Utf32 {
            expected,
            current: NONE,
        })
    };
    Some(match charset {
        "UTF-8" => Box::new(Utf8),
        "UTF-16" => unicode(NONE, BIG),
        "UTF-16BE" => unicode(BIG, BIG),
        "UTF-16LE" => unicode(LITTLE, BIG),
        "x-UTF-16LE-BOM" => unicode(NONE, LITTLE),
        "UTF-32" => utf32(NONE),
        "UTF-32BE" | "X-UTF-32BE-BOM" => utf32(BIG),
        "UTF-32LE" | "X-UTF-32LE-BOM" => utf32(LITTLE),
        "EUC-JP" => Box::new(EucJp {
            jis0201: tables.single["EUC-JP.0201"].clone(),
            jis0208: tables.double["EUC-JP.0208"].clone(),
            jis0212: tables.double["EUC-JP.0212"].clone(),
        }),
        "ISO-2022-JP" => Box::new(Iso2022Jp {
            jis0208: tables.double["EUC-JP.0208"].clone(),
            current: ASCII,
            previous: ASCII,
        }),
        _ => Box::new(tables.double.get(charset)?.clone()),
    })
}

const NONE: u8 = 0;
const BIG: u8 = 1;
const LITTLE: u8 = 2;
/// `CharsetMapping.UNMAPPABLE_DECODING`.
const UNMAPPABLE: u16 = 0xFFFD;

/// The dumped tables.
struct Tables {
    single: BTreeMap<String, Vec<u16>>,
    double: BTreeMap<String, DoubleByte>,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika")
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let archive = std::fs::read(fixtures().join("xml/tables/decoders.zip")).unwrap();
        let mut single = BTreeMap::new();
        let mut double = BTreeMap::new();
        for (name, bytes) in crate::tika::zip::read_archive(&archive).unwrap() {
            let units = |bytes: &[u8]| -> Vec<u16> {
                bytes
                    .chunks(2)
                    .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                    .collect()
            };
            if let Some(stem) = name.strip_suffix(".sbcs") {
                single.insert(stem.to_owned(), units(&bytes));
            } else if let Some(stem) = name.strip_suffix(".dbcs") {
                let (min, max) = (bytes[0], bytes[1]);
                let width = usize::from(max - min) + 1;
                let single_bytes = units(&bytes[2..514]);
                let present = &bytes[514..770];
                let mut rest = &bytes[770..];
                let rows = present
                    .iter()
                    .map(|&flag| {
                        (flag == 1).then(|| {
                            let row = units(&rest[..width * 2]);
                            rest = &rest[width * 2..];
                            row
                        })
                    })
                    .collect();
                double.insert(
                    stem.to_owned(),
                    DoubleByte {
                        single: single_bytes,
                        rows,
                        min,
                        max,
                    },
                );
            }
        }
        Tables { single, double }
    })
}

/// `sun.nio.cs.UTF_8.Decoder` (`decodeArrayLoop`).
struct Utf8;

fn not_continuation(b: i32) -> bool {
    (b & 0xc0) != 0x80
}

fn malformed3(b1: i32, b2: i32, b3: i32) -> bool {
    (b1 == -32 && (b2 & 0xe0) == 0x80) || not_continuation(b2) || not_continuation(b3)
}

fn malformed3_2(b1: i32, b2: i32) -> bool {
    (b1 == -32 && (b2 & 0xe0) == 0x80) || not_continuation(b2)
}

fn malformed4_2(b1: i32, b2: i32) -> bool {
    (b1 == 0xf0 && !(0x90..=0xbf).contains(&b2))
        || (b1 == 0xf4 && (b2 & 0xf0) != 0x80)
        || not_continuation(b2)
}

/// `malformedN(src, nb)` from `sp`.
fn malformed_n(src: &[u8], sp: usize, nb: usize) -> CoderResult {
    let length = match nb {
        3 => {
            let (b1, b2) = (signed(src[sp]), signed(src[sp + 1]));
            if (b1 == -32 && (b2 & 0xe0) == 0x80) || not_continuation(b2) {
                1
            } else {
                2
            }
        }
        4 => {
            let (b1, b2) = (i32::from(src[sp]), i32::from(src[sp + 1]));
            if b1 > 0xf4
                || (b1 == 0xf0 && !(0x90..=0xbf).contains(&b2))
                || (b1 == 0xf4 && (b2 & 0xf0) != 0x80)
                || not_continuation(b2)
            {
                1
            } else if not_continuation(signed(src[sp + 2])) {
                2
            } else {
                3
            }
        }
        _ => 1,
    };
    CoderResult::Malformed(length)
}

fn signed(byte: u8) -> i32 {
    i32::from(byte as i8)
}

/// `xflow(src, sp, sl, dst, dp, nb)`.
fn xflow(remaining: usize, nb: usize) -> CoderResult {
    if nb == 0 || remaining < nb {
        CoderResult::Underflow
    } else {
        CoderResult::Overflow
    }
}

impl JavaDecoder for Utf8 {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        let (sl, dl) = (src.len(), dst.len());
        while *sp < sl {
            let b1 = signed(src[*sp]);
            let remaining = sl - *sp;
            if b1 >= 0 {
                if *dp >= dl {
                    return xflow(remaining, 1);
                }
                dst[*dp] = b1 as u16;
                *dp += 1;
                *sp += 1;
            } else if (b1 >> 5) == -2 && (b1 & 0x1e) != 0 {
                if remaining < 2 || *dp >= dl {
                    return xflow(remaining, 2);
                }
                let b2 = signed(src[*sp + 1]);
                if not_continuation(b2) {
                    return CoderResult::Malformed(1);
                }
                dst[*dp] = (((b1 & 0x1f) << 6) | (b2 & 0x3f)) as u16;
                *dp += 1;
                *sp += 2;
            } else if (b1 >> 4) == -2 {
                if remaining < 3 || *dp >= dl {
                    if remaining > 1 && malformed3_2(b1, signed(src[*sp + 1])) {
                        return CoderResult::Malformed(1);
                    }
                    return xflow(remaining, 3);
                }
                let (b2, b3) = (signed(src[*sp + 1]), signed(src[*sp + 2]));
                if malformed3(b1, b2, b3) {
                    return malformed_n(src, *sp, 3);
                }
                let c = (((b1 & 0x0f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f)) as u16;
                if (0xD800..=0xDFFF).contains(&c) {
                    return CoderResult::Malformed(3);
                }
                dst[*dp] = c;
                *dp += 1;
                *sp += 3;
            } else if (b1 >> 3) == -2 {
                if remaining < 4 || dl - *dp < 2 {
                    let b1 = b1 & 0xff;
                    if b1 > 0xf4 || (remaining > 1 && malformed4_2(b1, i32::from(src[*sp + 1]))) {
                        return CoderResult::Malformed(1);
                    }
                    if remaining > 2 && not_continuation(signed(src[*sp + 2])) {
                        return CoderResult::Malformed(2);
                    }
                    return xflow(remaining, 4);
                }
                let (b2, b3, b4) = (
                    signed(src[*sp + 1]),
                    signed(src[*sp + 2]),
                    signed(src[*sp + 3]),
                );
                let uc =
                    ((b1 & 0x07) << 18) | ((b2 & 0x3f) << 12) | ((b3 & 0x3f) << 6) | (b4 & 0x3f);
                if not_continuation(b2)
                    || not_continuation(b3)
                    || not_continuation(b4)
                    || !(0x10000..=0x0010_FFFF).contains(&uc)
                {
                    return malformed_n(src, *sp, 4);
                }
                let uc = uc - 0x10000;
                dst[*dp] = 0xD800 | (uc >> 10) as u16;
                dst[*dp + 1] = 0xDC00 | (uc & 0x3ff) as u16;
                *dp += 2;
                *sp += 4;
            } else {
                return CoderResult::Malformed(1);
            }
        }
        xflow(0, 0)
    }
}

/// `sun.nio.cs.UnicodeDecoder`.
struct Utf16 {
    expected: u8,
    current: u8,
    default: u8,
}

impl Utf16 {
    fn unit(&self, b1: u8, b2: u8) -> u16 {
        if self.current == BIG {
            u16::from_be_bytes([b1, b2])
        } else {
            u16::from_le_bytes([b1, b2])
        }
    }
}

impl JavaDecoder for Utf16 {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        let mut mark = *sp;
        let mut position = *sp;
        let result = loop {
            if src.len() - position <= 1 {
                break CoderResult::Underflow;
            }
            let (b1, b2) = (src[position], src[position + 1]);
            position += 2;
            if self.current == NONE {
                match u16::from_be_bytes([b1, b2]) {
                    0xFEFF => {
                        self.current = BIG;
                        mark += 2;
                        continue;
                    }
                    0xFFFE => {
                        self.current = LITTLE;
                        mark += 2;
                        continue;
                    }
                    _ => self.current = self.default,
                }
            }
            let c = self.unit(b1, b2);
            if (0xD800..=0xDFFF).contains(&c) {
                if c <= 0xDBFF {
                    if src.len() - position < 2 {
                        break CoderResult::Underflow;
                    }
                    let c2 = self.unit(src[position], src[position + 1]);
                    position += 2;
                    if !(0xDC00..=0xDFFF).contains(&c2) {
                        break CoderResult::Malformed(4);
                    }
                    if dst.len() - *dp < 2 {
                        break CoderResult::Overflow;
                    }
                    mark += 4;
                    dst[*dp] = c;
                    dst[*dp + 1] = c2;
                    *dp += 2;
                    continue;
                }
                break CoderResult::Malformed(2);
            }
            if *dp >= dst.len() {
                break CoderResult::Overflow;
            }
            mark += 2;
            dst[*dp] = c;
            *dp += 1;
        };
        *sp = mark;
        result
    }

    fn reset(&mut self) {
        self.current = self.expected;
    }
}

/// `sun.nio.cs.UTF_32Coder.Decoder`.
struct Utf32 {
    expected: u8,
    current: u8,
}

impl JavaDecoder for Utf32 {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        if src.len() - *sp < 4 {
            return CoderResult::Underflow;
        }
        let mut mark = *sp;
        let mut position = *sp;
        let word = |at: usize| [src[at], src[at + 1], src[at + 2], src[at + 3]];
        if self.current == NONE {
            let cp = u32::from_be_bytes(word(position));
            position += 4;
            if cp == 0xFEFF && self.expected != LITTLE {
                self.current = BIG;
                mark += 4;
            } else if cp == 0xFFFE_0000 && self.expected != BIG {
                self.current = LITTLE;
                mark += 4;
            } else {
                self.current = if self.expected == NONE {
                    BIG
                } else {
                    self.expected
                };
                position = mark;
            }
        }
        let result = loop {
            if src.len() - position < 4 {
                break CoderResult::Underflow;
            }
            let cp = if self.current == BIG {
                u32::from_be_bytes(word(position))
            } else {
                u32::from_le_bytes(word(position))
            };
            position += 4;
            if cp < 0x10000 {
                if *dp >= dst.len() {
                    break CoderResult::Overflow;
                }
                mark += 4;
                dst[*dp] = cp as u16;
                *dp += 1;
            } else if cp <= 0x0010_FFFF {
                if dst.len() - *dp < 2 {
                    break CoderResult::Overflow;
                }
                mark += 4;
                let cp = cp - 0x10000;
                dst[*dp] = 0xD800 | (cp >> 10) as u16;
                dst[*dp + 1] = 0xDC00 | (cp & 0x3ff) as u16;
                *dp += 2;
            } else {
                break CoderResult::Malformed(4);
            }
        };
        *sp = mark;
        result
    }

    fn reset(&mut self) {
        self.current = NONE;
    }
}

/// `sun.nio.cs.DoubleByte.Decoder` over its dumped fields.
#[derive(Clone)]
struct DoubleByte {
    /// `b2cSB`.
    single: Vec<u16>,
    /// `b2c`: `None` for the shared `B2C_UNMAPPABLE` row.
    rows: Vec<Option<Vec<u16>>>,
    min: u8,
    max: u8,
}

impl DoubleByte {
    /// `decodeDouble(b1, b2)`, over `int`s.
    fn double(&self, b1: i32, b2: i32) -> u16 {
        if !(0..=255).contains(&b1) || b2 < i32::from(self.min) || b2 > i32::from(self.max) {
            return UNMAPPABLE;
        }
        self.rows[b1 as usize]
            .as_ref()
            .map_or(UNMAPPABLE, |row| row[(b2 - i32::from(self.min)) as usize])
    }

    /// `crMalformedOrUnmappable(b1, b2)`.
    fn malformed_or_unmappable(&self, b1: u8, b2: u8) -> CoderResult {
        if self.rows[usize::from(b1)].is_none()
            || self.rows[usize::from(b2)].is_some()
            || self.single[usize::from(b2)] != UNMAPPABLE
        {
            CoderResult::Malformed(1)
        } else {
            CoderResult::Unmappable(2)
        }
    }
}

impl JavaDecoder for DoubleByte {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        while *sp < src.len() && *dp < dst.len() {
            let b1 = src[*sp];
            let mut c = self.single[usize::from(b1)];
            let mut size = 1;
            if c == UNMAPPABLE {
                if src.len() - *sp < 2 {
                    // `crMalformedOrUnderFlow`.
                    return CoderResult::Underflow;
                }
                let b2 = src[*sp + 1];
                c = self.double(i32::from(b1), i32::from(b2));
                if c == UNMAPPABLE {
                    return self.malformed_or_unmappable(b1, b2);
                }
                size = 2;
            }
            dst[*dp] = c;
            *dp += 1;
            *sp += size;
        }
        if *sp >= src.len() {
            CoderResult::Underflow
        } else {
            CoderResult::Overflow
        }
    }
}

/// `sun.nio.cs.EUC_JP.Decoder` (`decodeArrayLoop`).
struct EucJp {
    jis0201: Vec<u16>,
    jis0208: DoubleByte,
    jis0212: DoubleByte,
}

impl JavaDecoder for EucJp {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        while *sp < src.len() {
            let b1 = i32::from(src[*sp]);
            let mut size = 1;
            let c = if b1 & 0x80 == 0 {
                b1 as u16
            } else if b1 == 0x8f {
                if *sp + 3 > src.len() {
                    return CoderResult::Underflow;
                }
                let (b1, b2) = (i32::from(src[*sp + 1]), i32::from(src[*sp + 2]));
                size += 2;
                self.jis0212.double(b1 - 0x80, b2 - 0x80)
            } else {
                if *sp + 2 > src.len() {
                    return CoderResult::Underflow;
                }
                let b2 = i32::from(src[*sp + 1]);
                size += 1;
                if b1 == 0x8e {
                    if b2 < 0x80 {
                        UNMAPPABLE
                    } else {
                        self.jis0201[b2 as usize]
                    }
                } else {
                    self.jis0208.double(b1 - 0x80, b2 - 0x80)
                }
            };
            if c == UNMAPPABLE {
                return CoderResult::Unmappable(size);
            }
            if *dp + 1 > dst.len() {
                return CoderResult::Overflow;
            }
            dst[*dp] = c;
            *dp += 1;
            *sp += size;
        }
        CoderResult::Underflow
    }
}

const ASCII: u8 = 0;
const JISX0201_1976: u8 = 1;
const JISX0208_1978: u8 = 2;
const JISX0208_1983: u8 = 3;
const JISX0201_1976_KANA: u8 = 5;
const SHIFTOUT: u8 = 6;

/// `sun.nio.cs.ext.ISO2022_JP.Decoder` (`decodeArrayLoop`, no JIS X 0212;
/// its `JIS_X_0208` decoder is the one `EUC_JP` dumps).
struct Iso2022Jp {
    jis0208: DoubleByte,
    current: u8,
    previous: u8,
}

impl JavaDecoder for Iso2022Jp {
    fn decode_loop(
        &mut self,
        src: &[u8],
        sp: &mut usize,
        dst: &mut [u16],
        dp: &mut usize,
    ) -> CoderResult {
        let sl = src.len();
        while *sp < sl {
            let b1 = src[*sp];
            let mut size = 1;
            if b1 & 0x80 != 0 {
                return CoderResult::Malformed(size);
            }
            if matches!(b1, 0x1b | 0x0e | 0x0f) {
                if b1 == 0x1b {
                    if *sp + size + 2 > sl {
                        return CoderResult::Underflow;
                    }
                    let b2 = src[*sp + size];
                    size += 1;
                    let b3 = src[*sp + size];
                    size += 1;
                    self.current = match (b2, b3) {
                        (b'(', b'B') => ASCII,
                        (b'(', b'J') => JISX0201_1976,
                        (b'(', b'I') => JISX0201_1976_KANA,
                        (b'$', b'@') => JISX0208_1978,
                        (b'$', b'B') => JISX0208_1983,
                        (b'(' | b'$', _) => return CoderResult::Malformed(size),
                        _ => return CoderResult::Malformed(size - 1),
                    };
                } else if b1 == 0x0e {
                    self.previous = self.current;
                    self.current = SHIFTOUT;
                } else {
                    self.current = self.previous;
                }
                *sp += size;
                continue;
            }
            if *dp + 1 > dst.len() {
                return CoderResult::Overflow;
            }
            let c = match self.current {
                ASCII => u16::from(b1),
                JISX0201_1976 => match b1 {
                    0x5c => 0x00a5,
                    0x7e => 0x203e,
                    _ => u16::from(b1),
                },
                JISX0208_1978 | JISX0208_1983 => {
                    if *sp + size + 1 > sl {
                        return CoderResult::Underflow;
                    }
                    let b2 = src[*sp + size];
                    size += 1;
                    let c = self.jis0208.double(i32::from(b1), i32::from(b2));
                    if c == UNMAPPABLE {
                        return CoderResult::Unmappable(size);
                    }
                    c
                }
                _ => {
                    if b1 > 0x5f {
                        return CoderResult::Malformed(size);
                    }
                    u16::from(b1) + 0xff40
                }
            };
            dst[*dp] = c;
            *dp += 1;
            *sp += size;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.current = ASCII;
        self.previous = ASCII;
    }
}

/// The single-byte charsets: `charsets.txt` and the dump.
struct TestCharsets {
    tables: BTreeMap<String, Vec<u16>>,
}

impl JavaCharsets for TestCharsets {
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        let table = self.tables.get(name)?;
        Some(bytes.iter().map(|&byte| table[usize::from(byte)]).collect())
    }
}

fn test_charsets() -> TestCharsets {
    let text = std::fs::read_to_string(fixtures().join("charsets.txt")).unwrap();
    let mut tables: BTreeMap<String, Vec<u16>> = text
        .lines()
        .filter_map(|line| line.strip_prefix("table "))
        .map(|line| {
            let mut fields = line.split(' ');
            let name = fields.next().unwrap().to_owned();
            let units = fields
                .map(|unit| u16::from_str_radix(unit, 16).unwrap())
                .collect();
            (name, units)
        })
        .collect();
    tables.extend(
        tables_single()
            .iter()
            .map(|(name, table)| (name.clone(), table.clone())),
    );
    tables.entry("US-ASCII".into()).or_insert_with(|| {
        (0..256)
            .map(|b| if b < 128 { b } else { UNMAPPABLE })
            .collect()
    });
    TestCharsets { tables }
}

fn tables_single() -> &'static BTreeMap<String, Vec<u16>> {
    &tables().single
}

/// A `.expected` file: whether the parse threw, and the text.
fn expected(content: &[u8]) -> (bool, Vec<u16>) {
    let content = std::str::from_utf8(content).unwrap();
    let (status, hex) = content.split_once('\n').unwrap();
    let digits: String = hex.chars().filter(char::is_ascii_hexdigit).collect();
    let units = digits
        .as_bytes()
        .chunks(4)
        .map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap())
        .collect();
    (status.starts_with("ERROR"), units)
}

/// Every vector of the `xml` corpus that reads through a JDK decoder or
/// was refused for its charset matches the image at four write limits.
#[test]
fn xml_corpus_matches_with_the_jdk_decoders() {
    ENABLED.with(|enabled| enabled.set(true));
    let charsets = test_charsets();
    let archive = std::fs::read(fixtures().join("xml.zip")).unwrap();
    let mut files: BTreeMap<String, BTreeMap<String, Vec<u8>>> = BTreeMap::new();
    for (name, bytes) in crate::tika::zip::read_archive(&archive).unwrap() {
        if let Some((stem, extension)) = name.rsplit_once('.') {
            files
                .entry(stem.to_owned())
                .or_default()
                .insert(extension.to_owned(), bytes);
        }
    }
    let (mut agreed, mut refused, mut differing) = (0, Vec::new(), Vec::new());
    for (name, vector) in files.iter().filter(|(name, _)| name.starts_with('n')) {
        let (failed, units) = expected(&vector["expected"]);
        let media_type = String::from_utf8_lossy(&vector["type"]).trim().to_owned();
        for limit in [
            None,
            Some(0),
            Some(units.len() / 2),
            Some(units.len().saturating_sub(1)),
        ] {
            let mut metadata = Metadata::new();
            if let Some(encoding) = vector.get("encoding") {
                metadata.set_name("Content-Encoding", String::from_utf8_lossy(encoding).trim());
            }
            let options = Options {
                write_limit: limit,
                charsets: &charsets,
            };
            let result =
                crate::tika::dcxml::parse_xml(&vector["bin"], &media_type, &mut metadata, options);
            let oak = match limit {
                Some(limit) if units.len() > limit => Some(&units[..limit]),
                _ if failed => None,
                _ => Some(&units[..]),
            };
            match (result, oak) {
                (Err(ExtractionError::Unsupported { reason }), _) => {
                    refused.push(format!("{name}: {reason}"));
                    break;
                }
                (Err(ExtractionError::Failed { .. }), None) => agreed += 1,
                (Ok(text), Some(oak)) if text.encode_utf16().eq(oak.iter().copied()) => {
                    agreed += 1;
                }
                (found, oak) => {
                    differing.push(format!(
                        "{name} limit {limit:?}:\n froe {found:?}\n oak  {:?}",
                        oak.map(String::from_utf16_lossy)
                    ));
                    break;
                }
            }
        }
    }
    ENABLED.with(|enabled| enabled.set(false));
    eprintln!(
        "xml n*: agreed {agreed}, refused {}, differing {}",
        refused.len(),
        differing.len()
    );
    for line in &refused {
        eprintln!("refused {line}");
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    // What stays refused: a write limit inside a surrogate pair, and a
    // byte only a recycled buffer holds.
    for line in &refused {
        assert!(
            line.contains("splits a surrogate pair") || line.contains("recycled buffer"),
            "unexpected refusal {line}"
        );
    }
}
