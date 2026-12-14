use super::parse;
use crate::tika::Undecidable;
use crate::tika::pdf::cos::PdfError;
use crate::tika::pdf::font_data::cmap::predefined_cmap;

#[test]
fn repeated_bfrange_lines_hit_cumulative_mapping_limit() {
    let mut cmap = b"1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n".to_vec();
    // Each line maps 65,536 codes (1 << 16), well below the per-line limit
    // of MAX_RANGE_MAPPINGS (1 << 21), so 33 lines exceed 1 << 21 cumulatively.
    cmap.extend_from_slice(b"33 beginbfrange\n");
    for _ in 0..33 {
        cmap.extend_from_slice(b"<0000> <FFFF> <0001>\n");
    }
    cmap.extend_from_slice(b"endbfrange\nendcmap\n");

    let err = parse(&cmap).unwrap_err();
    assert!(
        matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn many_codespace_ranges_indexed_in_o1_and_budgeted() {
    use std::fmt::Write as _;

    // 1. Thousands of codespace ranges (including duplicates and lengths 1..=4)
    //    must deduplicate cleanly and read codes in O(N).
    let mut cmap = String::from("10000 begincodespacerange\n");
    // 5,000 identical 1-byte ranges for 0x00..=0x0F.
    for _ in 0..5_000 {
        cmap.push_str("<00> <0F>\n");
    }
    // Distinct 2-, 3-, and 4-byte ranges indexed by first byte.
    for index in 0..5_000_u16 {
        let first = ((index % 200) + 0x20) as u8;
        match index % 3 {
            0 => writeln!(cmap, "<{first:02X}10> <{first:02X}1F>").unwrap(),
            1 => writeln!(cmap, "<{first:02X}2000> <{first:02X}20FF>").unwrap(),
            _ => writeln!(cmap, "<{first:02X}300000> <{first:02X}3000FF>").unwrap(),
        }
    }
    cmap.push_str("endcodespacerange\nendcmap\n");

    let parsed = parse(cmap.as_bytes()).unwrap();
    // 1 deduplicated 1-byte range + 600 distinct 2/3/4-byte ranges (200 * 3).
    assert_eq!(parsed.codespace_ranges.len(), 601);

    // Build a stream of 10,000 1-, 2-, 3-, and 4-byte codes.
    let mut stream = Vec::with_capacity(25_000);
    for _ in 0..2_500 {
        stream.extend_from_slice(&[
            0x05, // 1-byte match
            0x20, 0x15, // 2-byte match
            0x21, 0x20, 0x42, // 3-byte match
            0x22, 0x30, 0x00, 0x7F, // 4-byte match
        ]);
    }
    let mut pos = 0;
    for _ in 0..2_500 {
        assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x05);
        assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x2015);
        assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x21_2042);
        assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x2230_007F);
    }
    assert_eq!(pos, stream.len());

    // 2. Excess codespace_ranges after exhausting MAX_RANGE_MAPPINGS hit Undecidable::Heap.
    let mut over = b"32 beginbfrange\n".to_vec();
    for _ in 0..32 {
        over.extend_from_slice(b"<0000> <FFFF> <0001>\n");
    }
    over.extend_from_slice(b"endbfrange\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    let err = parse(&over).unwrap_err();
    assert!(
        matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn codespace_ranges_exceeding_max_return_undecidable_heap() {
    use std::fmt::Write as _;

    let mut cmap = String::from("4097 begincodespacerange\n");
    for index in 0..4_097_u16 {
        writeln!(cmap, "<{index:04X}> <{index:04X}>").unwrap();
    }
    cmap.push_str("endcodespacerange\nendcmap\n");

    let err = parse(cmap.as_bytes()).unwrap_err();
    assert!(
        matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn four_thousand_wide_codespace_ranges_parse_and_match_accurately() {
    use std::fmt::Write as _;

    // 4,000 distinct wide ranges with full 0x00..=0xFF first-byte span,
    // plus a 1-byte range so `read_code` distinguishes 4-byte matches from fallback.
    let mut cmap = String::from("4001 begincodespacerange\n<00> <00>\n");
    for index in 0..4_000_u16 {
        let tail = index * 2;
        writeln!(cmap, "<0000{tail:04X}> <FF0F{tail:04X}>").unwrap();
    }
    cmap.push_str("endcodespacerange\nendcmap\n");

    let parsed = parse(cmap.as_bytes()).unwrap();
    assert_eq!(parsed.codespace_ranges.len(), 4_001);

    let mut pos = 0;
    // Matches 1-byte <00> <00> first.
    assert_eq!(
        parsed
            .read_code(&[0x00, 0x05, 0x00, 0x04], &mut pos)
            .unwrap(),
        0x00
    );
    assert_eq!(pos, 1);

    // Matches 4-byte wide range at tail = 0x0004.
    pos = 0;
    assert_eq!(
        parsed
            .read_code(&[0xAB, 0x05, 0x00, 0x04], &mut pos)
            .unwrap(),
        0xAB05_0004_u32.cast_signed()
    );
    assert_eq!(pos, 4);

    // Odd tail does not match any 4-byte range; falls back to minCodeLength (1).
    pos = 0;
    assert_eq!(
        parsed
            .read_code(&[0xAB, 0x05, 0x00, 0x05], &mut pos)
            .unwrap(),
        0xAB
    );
    assert_eq!(pos, 1);
}

#[test]
fn repeated_usecmap_is_budgeted_and_deduplicates_cid_ranges() {
    // 1. Repeated /Identity-H usecmap deduplicates codespace_ranges and code_to_cid_ranges.
    let identity_repeated = "/Identity-H usecmap\n".repeat(5_000);
    let parsed_identity = parse(identity_repeated.as_bytes()).unwrap();
    assert_eq!(parsed_identity.codespace_ranges.len(), 1);
    assert_eq!(parsed_identity.code_to_cid_ranges.len(), 1);
    assert_eq!(parsed_identity.to_cid(0x1234), 0x1234);

    // 2. Repeated /UniJIS-UTF16-H usecmap stays deduplicated before hitting the budget.
    let base_unijis = predefined_cmap("UniJIS-UTF16-H").unwrap();
    let unijis_twice = "/UniJIS-UTF16-H usecmap\n".repeat(10);
    let parsed_unijis = parse(unijis_twice.as_bytes()).unwrap();
    assert_eq!(
        parsed_unijis.code_to_cid_ranges.len(),
        base_unijis.code_to_cid_ranges.len()
    );
    assert_eq!(
        parsed_unijis.codespace_ranges.len(),
        base_unijis.codespace_ranges.len()
    );
    assert_eq!(parsed_unijis.to_cid(0x3042), base_unijis.to_cid(0x3042));

    // 3. Repeating /UniJIS-UTF16-H usecmap thousands of times hits Undecidable::Heap promptly.
    let unijis_flood = "/UniJIS-UTF16-H usecmap\n".repeat(10_000);
    let err = parse(unijis_flood.as_bytes()).unwrap_err();
    assert!(
        matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
        "unexpected error: {err:?}"
    );

    // 4. /Identity-H usecmap also accounts against MAX_RANGE_MAPPINGS once budget is exhausted.
    let mut over = b"32 beginbfrange\n".to_vec();
    for _ in 0..32 {
        over.extend_from_slice(b"<0000> <FFFF> <0001>\n");
    }
    over.extend_from_slice(b"endbfrange\n/Identity-H usecmap\nendcmap\n");
    let err = parse(&over).unwrap_err();
    assert!(
        matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
        "unexpected error: {err:?}"
    );
}
