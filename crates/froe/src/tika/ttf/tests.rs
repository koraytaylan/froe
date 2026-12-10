//! Fonts whose `cmap` and `GSUB` offsets make fontbox read the same data
//! many times, against the outcomes the image's Tika 1.28.5 gives them
//! (`TrueTypeParser` over fontbox 2.0.35, run on the bytes these builders
//! write when `FROE_TTF_HEAVY_DIR` names a directory).

use super::parse_ttf;
use crate::java_charset::JdkCharsets;
use crate::tika::metadata::Metadata;
use crate::tika::{ExtractionError, Options, Undecidable};

/// Appends big-endian unsigned shorts.
fn shorts(out: &mut Vec<u8>, values: &[u16]) {
    for value in values {
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// Appends big-endian unsigned ints.
fn ints(out: &mut Vec<u8>, values: &[u32]) {
    for value in values {
        out.extend_from_slice(&value.to_be_bytes());
    }
}

/// A font of `glyphs` glyphs with the mandatory tables, `cmap` and
/// `extra`.
fn font(glyphs: u16, cmap: Vec<u8>, extra: Option<Vec<u8>>) -> Vec<u8> {
    let mut head = Vec::new();
    ints(&mut head, &[0x0001_0000, 0x0001_0000, 0, 0x5F0F_3CF5]);
    shorts(&mut head, &[0, 2048]);
    head.extend_from_slice(&3_000_000_000_i64.to_be_bytes());
    head.extend_from_slice(&3_100_000_000_i64.to_be_bytes());
    shorts(&mut head, &[0, 0xFF9C, 1000, 900, 0, 8, 2, 0, 0]);
    let mut hhea = Vec::new();
    ints(&mut hhea, &[0x0001_0000]);
    shorts(
        &mut hhea,
        &[
            800, 0xFF38, 0, 1000, 0, 0, 900, 1, 0, 0, 0, 0, 0, 0, 0, glyphs,
        ],
    );
    let mut maxp = Vec::new();
    ints(&mut maxp, &[0x0001_0000]);
    shorts(&mut maxp, &[glyphs]);
    maxp.extend_from_slice(&[0; 26]);
    let mut hmtx = Vec::new();
    for _ in 0..glyphs {
        shorts(&mut hmtx, &[500, 10]);
    }
    let mut loca = Vec::new();
    shorts(&mut loca, &(0..=glyphs).collect::<Vec<_>>());
    let mut post = Vec::new();
    ints(&mut post, &[0x0003_0000, 0]);
    shorts(&mut post, &[0xFF9C, 50]);
    ints(&mut post, &[0; 5]);
    let text: Vec<u8> = "Probe".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut name = Vec::new();
    shorts(&mut name, &[0, 1, 18, 3, 1, 0x409, 4, text.len() as u16, 0]);
    name.extend_from_slice(&text);
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"head", head),
        (b"hhea", hhea),
        (b"maxp", maxp),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"glyf", Vec::new()),
        (b"post", post),
        (b"name", name),
        (b"cmap", cmap),
    ];
    if let Some(gsub) = extra {
        tables.push((b"GSUB", gsub));
    }
    let mut out = Vec::new();
    ints(&mut out, &[0x0001_0000]);
    shorts(&mut out, &[tables.len() as u16, 16, 0, 0]);
    let mut offset = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, data) in &tables {
        out.extend_from_slice(*tag);
        ints(
            &mut out,
            &[0, (offset + body.len()) as u32, data.len() as u32],
        );
        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    offset += body.len();
    out.extend_from_slice(&body);
    debug_assert_eq!(out.len(), offset);
    out
}

/// A `cmap` with one format 4 subtable mapping nothing.
fn plain_cmap() -> Vec<u8> {
    let mut cmap = Vec::new();
    shorts(&mut cmap, &[0, 1, 3, 1]);
    ints(&mut cmap, &[12]);
    shorts(&mut cmap, &[4, 24, 0, 2, 2, 0, 0, 0xFFFF, 0, 0xFFFF, 1, 0]);
    cmap
}

/// A `GSUB` whose `scripts` script records all name one script table of
/// `systems` language systems with ascending tags (the last one out of
/// order when `unsorted`), every one naming the same `LangSys` table.
fn repeated_scripts(scripts: u16, systems: u16, unsorted: bool) -> Vec<u8> {
    let list_size = 2 + 6 * u32::from(scripts);
    let table_size = 4 + 6 * u32::from(systems);
    let mut list = Vec::new();
    shorts(&mut list, &[scripts]);
    for _ in 0..scripts {
        list.extend_from_slice(b"latn");
        shorts(&mut list, &[list_size as u16]);
    }
    shorts(&mut list, &[0, systems]);
    for system in 0..u32::from(systems) {
        let tag = if unsorted && system + 1 == u32::from(systems) {
            0
        } else {
            0x4100_0000 + system
        };
        ints(&mut list, &[tag]);
        shorts(&mut list, &[table_size as u16]);
    }
    shorts(&mut list, &[0, 0xFFFF, 1, 0]);
    let mut features = Vec::new();
    shorts(&mut features, &[0]);
    let mut lookups = Vec::new();
    shorts(&mut lookups, &[0]);
    // The lists' offsets are unsigned shorts: the big script list last.
    let mut gsub = Vec::new();
    shorts(&mut gsub, &[1, 0, 14, 10, 12]);
    gsub.extend_from_slice(&features);
    gsub.extend_from_slice(&lookups);
    gsub.extend_from_slice(&list);
    gsub
}

/// A `cmap` whose `records` records all name the one subtable `table`.
fn repeated(records: u16, table: &[u8]) -> Vec<u8> {
    let mut cmap = Vec::new();
    shorts(&mut cmap, &[0, records]);
    let at = 4 + 8 * u32::from(records);
    for _ in 0..records {
        shorts(&mut cmap, &[3, 1]);
        ints(&mut cmap, &[at]);
    }
    cmap.extend_from_slice(table);
    cmap
}

/// A format 2 subtable of 8192 subheaders of `entries` codes each, all
/// reading glyph 0 from one glyph array.
fn format2(entries: u16) -> Vec<u8> {
    let mut table = Vec::new();
    shorts(&mut table, &[2, 0, 0]);
    shorts(&mut table, &[8191 * 8; 256]);
    for index in 0..8192_u16 {
        shorts(&mut table, &[0, entries, 0, (8191 - index) * 8 + 2]);
    }
    table.resize(table.len() + 2 * usize::from(entries), 0);
    table
}

/// A format 4 subtable mapping the codes 0 to 65534 to glyphs by delta.
fn format4_full() -> Vec<u8> {
    let mut table = Vec::new();
    shorts(
        &mut table,
        &[
            4, 32, 0, 4, 4, 1, 0, 65534, 0xFFFF, 0, 0, 0xFFFF, 0, 1, 0, 0,
        ],
    );
    table
}

/// A format 13 subtable mapping every code to glyph 0.
fn format13_full() -> Vec<u8> {
    let mut table = Vec::new();
    shorts(&mut table, &[13, 0]);
    ints(&mut table, &[28, 0, 1, 0, 0x10_FFFF, 0]);
    table
}

/// A `cmap` over a run of `groups` format 12 groups, the last with a
/// surrogate first code. Every even group's glyph field reads as a format
/// 12 header and every odd group's as a count of `count`, so the
/// subtable at byte 8 of group `2k` reads groups `2k + 2` on: a record
/// for each `k` in `starts`.
fn overlapping_format12(groups: u32, count: u32, starts: &[u32]) -> Vec<u8> {
    let mut cmap = Vec::new();
    shorts(&mut cmap, &[0, starts.len() as u16]);
    let base = 4 + 8 * starts.len() as u32;
    for start in starts {
        shorts(&mut cmap, &[3, 10]);
        ints(&mut cmap, &[base + 12 * 2 * start + 8]);
    }
    for index in 0..groups {
        let first = if index + 1 == groups {
            0xD800
        } else {
            0x000C_0000
        };
        let glyph = if index % 2 == 0 { 0x000C_0000 } else { count };
        ints(&mut cmap, &[first, 0x000C_0000, glyph]);
    }
    cmap
}

/// What the image answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    /// The parse succeeds.
    Parsed,
    /// fontbox throws: `TextExtractionError`.
    Fails,
    /// `OutOfMemoryError`: how much heap it takes is the JVM's to decide.
    Heap,
}

/// A `cmap` whose `records` records all name one format 12 subtable of a
/// single group.
fn repeated_format12(records: u16) -> Vec<u8> {
    let mut cmap = Vec::new();
    shorts(&mut cmap, &[0, records]);
    let at = 4 + 8 * u32::from(records);
    for _ in 0..records {
        shorts(&mut cmap, &[3, 10]);
        ints(&mut cmap, &[at]);
    }
    shorts(&mut cmap, &[12, 0]);
    ints(&mut cmap, &[28, 0, 1, 0x41, 0x41, 1]);
    cmap
}

/// The heavy fonts, with what the image answers for each.
fn heavy() -> Vec<(&'static str, Vec<u8>, Expect)> {
    let chain: Vec<u32> = (0..2000).collect();
    let mut past: Vec<u32> = chain.clone();
    past.push(5000);
    vec![
        (
            "gsub-scripts",
            font(8, plain_cmap(), Some(repeated_scripts(10_000, 5000, false))),
            Expect::Heap,
        ),
        (
            "gsub-scripts-unsorted",
            font(8, plain_cmap(), Some(repeated_scripts(10_000, 5000, true))),
            Expect::Fails,
        ),
        (
            "gsub-scripts-few",
            font(8, plain_cmap(), Some(repeated_scripts(100, 5000, false))),
            Expect::Parsed,
        ),
        (
            "cmap-format2",
            font(8, repeated(10_000, &format2(0)), None),
            Expect::Parsed,
        ),
        (
            "cmap-format12",
            font(8, overlapping_format12(60_000, 50_000, &chain), None),
            Expect::Parsed,
        ),
        (
            "cmap-format12-past",
            font(8, overlapping_format12(60_000, 50_000, &past), None),
            Expect::Fails,
        ),
        (
            "cmap-format2-entries",
            font(8, repeated(40, &format2(256)), None),
            Expect::Heap,
        ),
        (
            "cmap-format4-entries",
            font(8, repeated(1500, &format4_full()), None),
            Expect::Heap,
        ),
        (
            "cmap-format13-entry",
            font(8, repeated(1, &format13_full()), None),
            Expect::Parsed,
        ),
        (
            "cmap-format13-entries",
            font(8, repeated(80, &format13_full()), None),
            Expect::Heap,
        ),
        (
            "cmap-glyph-arrays",
            font(65_535, repeated_format12(10_000), None),
            Expect::Heap,
        ),
    ]
}

#[test]
fn repeated_tables_parse_as_in_the_image() {
    let fonts = heavy();
    if let Ok(directory) = std::env::var("FROE_TTF_HEAVY_DIR") {
        for (name, bytes, _) in &fonts {
            std::fs::write(
                std::path::Path::new(&directory).join(format!("{name}.ttf")),
                bytes,
            )
            .unwrap();
        }
    }
    for (name, bytes, expect) in fonts {
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let outcome = parse_ttf(&bytes, "application/x-font-ttf", &mut metadata, options);
        let got = match outcome {
            Ok(_) => {
                assert_eq!(metadata.get("FontName"), Some("Probe"), "{name}");
                Expect::Parsed
            }
            Err(ExtractionError::Failed { .. }) => Expect::Fails,
            Err(ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }) => Expect::Heap,
            Err(other) => panic!("{name}: {other:?}"),
        };
        assert_eq!(got, expect, "{name}");
    }
}
