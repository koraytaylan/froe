use std::collections::BTreeMap;

use super::super::bytes::{ByteInput, packed_length};
use super::{
    BINARY, BINARY_FIXED_UNCOMPRESSED, BINARY_PREFIX_COMPRESSED, BINARY_VARIABLE_UNCOMPRESSED,
    DELTA_COMPRESSED, MAX_BLOCK_SIZE, MAX_PACKED_VALUES, NUMERIC, NumericEntry, SORTED, SORTED_SET,
    SORTED_SET_WITH_ADDRESSES, SegmentFiles, TABLE_COMPRESSED, block_packed, numeric_values,
};
use crate::index::lucene::codec::data_output::CodecOutput;
use crate::index::lucene::codec::packed::{
    write_block_packed, write_packed, write_packed_single_block,
};

/// `TABLE_COMPRESSED` (with `PACKED` and `PACKED_SINGLE_BLOCK`
/// ordinals), `DELTA_COMPRESSED` and `GCD_COMPRESSED` norms, which a
/// Lucene-written index can hold: `Lucene42NormsConsumer` writes each
/// one's packed-integer version in `.nvm` after the format byte, never
/// in `.nvd` (§8.2), and a merge reads them back through here.
#[test]
fn compressed_norms_take_their_packed_version_from_the_metadata() {
    let documents = 5000usize;
    let table = [-3i64, 5, 100, 7, 120];
    let ordinals: Vec<u64> = (0..documents)
        .map(|doc| (doc * 3 % table.len()) as u64)
        .collect();
    let deltas: Vec<i64> = (0..documents)
        .map(|doc| (doc as i64 * 7 % 221) - 100)
        .collect();
    let quotients: Vec<i64> = (0..documents).map(|doc| (doc % 15) as i64).collect();
    let (minimum, multiplier) = (4i64, 8i64);

    let mut data = CodecOutput::new(Vec::new());
    data.write_header("Lucene41NormsData", 1).expect("header");
    let mut meta = CodecOutput::new(Vec::new());
    meta.write_header("Lucene41NormsMetadata", 1)
        .expect("header");
    let entry = |meta: &mut CodecOutput<Vec<u8>>, number: i32, at: u64, format: u8| {
        meta.write_vint(number).expect("number");
        meta.write_byte(0).expect("NUMBER");
        meta.write_long(at as i64).expect("offset");
        meta.write_byte(format).expect("format");
        meta.write_vint(1).expect("packed version");
    };
    let table_head = |data: &mut CodecOutput<Vec<u8>>, format: i32, bits: i32| {
        data.write_vint(table.len() as i32).expect("size");
        for value in table {
            data.write_long(value).expect("a table value");
        }
        data.write_vint(format).expect("format id");
        data.write_vint(bits).expect("bits");
    };
    // Field 0: TABLE_COMPRESSED (1), PACKED ordinals of 3 bits.
    entry(&mut meta, 0, data.position(), 1);
    table_head(&mut data, 0, 3);
    write_packed(&mut data, &ordinals, 3).expect("ordinals");
    // Field 1: TABLE_COMPRESSED, PACKED_SINGLE_BLOCK ordinals of 4 bits.
    entry(&mut meta, 1, data.position(), 1);
    table_head(&mut data, 1, 4);
    write_packed_single_block(&mut data, &ordinals, 4).expect("ordinals");
    // Field 2: DELTA_COMPRESSED (0).
    entry(&mut meta, 2, data.position(), 0);
    data.write_vint(4096).expect("block size");
    for block in deltas.chunks(4096) {
        write_block_packed(&mut data, block).expect("a block");
    }
    // Field 3: GCD_COMPRESSED (3).
    entry(&mut meta, 3, data.position(), 3);
    data.write_long(minimum).expect("minimum");
    data.write_long(multiplier).expect("multiplier");
    data.write_vint(4096).expect("block size");
    for block in quotients.chunks(4096) {
        write_block_packed(&mut data, block).expect("a block");
    }
    meta.write_vint(-1).expect("end");

    let segment = SegmentFiles {
        name: "_0".to_owned(),
        codec_name: "Lucene46".to_owned(),
        document_count: documents as i32,
        files: BTreeMap::from([
            ("_0.nvm".to_owned(), meta.into_inner()),
            ("_0.nvd".to_owned(), data.into_inner()),
        ]),
        live: None,
    };
    let norms = segment.norms().expect("the norms read");
    let bytes =
        |values: Vec<i64>| -> Vec<u8> { values.into_iter().map(|value| value as u8).collect() };
    let tabled: Vec<i64> = ordinals.iter().map(|at| table[*at as usize]).collect();
    let gcd: Vec<i64> = quotients
        .iter()
        .map(|quotient| minimum + multiplier * quotient)
        .collect();
    let expected = BTreeMap::from([
        (0, bytes(tabled.clone())),
        (1, bytes(tabled)),
        (2, bytes(deltas)),
        (3, bytes(gcd)),
    ]);
    assert_eq!(norms, expected);
}

fn dv_segment(
    document_count: i32,
    write_meta: impl FnOnce(&mut CodecOutput<Vec<u8>>),
    write_data: impl FnOnce(&mut CodecOutput<Vec<u8>>),
) -> SegmentFiles {
    let mut meta = CodecOutput::new(Vec::new());
    meta.write_header("Lucene45ValuesMetadata", 0)
        .expect("header");
    write_meta(&mut meta);
    meta.write_vint(-1).expect("end");

    let mut data = CodecOutput::new(Vec::new());
    data.write_header("Lucene45DocValuesData", 0)
        .expect("header");
    write_data(&mut data);

    SegmentFiles {
        name: "_0".to_owned(),
        codec_name: "Lucene46".to_owned(),
        document_count,
        files: BTreeMap::from([
            ("_0.dvm".to_owned(), meta.into_inner()),
            ("_0.dvd".to_owned(), data.into_inner()),
        ]),
        live: None,
    }
}

fn dv_data_header_end() -> i64 {
    let mut header = CodecOutput::new(Vec::new());
    header
        .write_header("Lucene45DocValuesData", 0)
        .expect("header");
    header.position() as i64
}

#[test]
fn packed_length_returns_none_on_overflow() {
    assert_eq!(packed_length(0, 64), Some(0));
    assert_eq!(packed_length(3, 3), Some(2));
    assert_eq!(packed_length(usize::MAX, 2), None);
}

#[test]
fn rejects_empty_table_compressed_when_count_nonzero() {
    let segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("kind");
            meta.write_vint(TABLE_COMPRESSED).expect("format");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(0).expect("offset");
            meta.write_vlong(1).expect("count");
            meta.write_vint(16384).expect("block size");
            meta.write_vint(0).expect("empty table");
        },
        |_| {},
    );
    assert!(segment.doc_values().is_err());
}

#[test]
fn rejects_overflowing_table_compressed_count() {
    let entry = NumericEntry {
        format: TABLE_COMPRESSED,
        missing_offset: -1,
        packed_version: 1,
        offset: 0,
        count: i64::MAX as usize,
        block_size: 16384,
        minimum: 0,
        divisor: 1,
        table: vec![1, 2, 3],
    };
    let mut input = ByteInput::new("_0.dvd", &[]);
    assert!(numeric_values(&mut input, &entry).is_err());
}

#[test]
fn rejects_block_packed_and_monotonic_bits_above_64() {
    let header_end = dv_data_header_end();
    let block_packed_segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("kind");
            meta.write_vint(DELTA_COMPRESSED).expect("format");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(header_end).expect("offset");
            meta.write_vlong(1).expect("count");
            meta.write_vint(64).expect("block size");
        },
        |data| {
            // token = (65 << 1) | 1 => bits = 65, min = 0
            data.write_byte((65 << 1) | 1).expect("token");
        },
    );
    assert!(block_packed_segment.doc_values().is_err());

    let monotonic_segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED_SET).expect("kind");
            meta.write_vint(SORTED_SET_WITH_ADDRESSES).expect("layout");
            // dictionary: BINARY_FIXED_UNCOMPRESSED with 0 terms
            meta.write_vint(0).expect("field");
            meta.write_byte(BINARY).expect("binary");
            meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
            meta.write_long(-1).expect("missing");
            meta.write_vint(0).expect("min len");
            meta.write_vint(0).expect("max len");
            meta.write_vlong(0).expect("dict count");
            meta.write_long(0).expect("offset");
            // ordinals: 0 values
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("numeric");
            meta.write_vint(DELTA_COMPRESSED).expect("delta");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(0).expect("offset");
            meta.write_vlong(0).expect("ord count");
            meta.write_vint(64).expect("block size");
            // addresses: monotonic at data header end
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("numeric");
            meta.write_vint(DELTA_COMPRESSED).expect("delta");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(header_end).expect("offset");
            meta.write_vlong(1).expect("count");
            meta.write_vint(64).expect("block size");
        },
        |data| {
            data.write_vlong(0).expect("min");
            data.write_int(0).expect("avg");
            data.write_vint(65).expect("bits > 64");
        },
    );
    assert!(monotonic_segment.doc_values().is_err());
}

#[test]
fn rejects_zero_length_binary_dictionary_with_huge_count() {
    let segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED).expect("kind");
            meta.write_vint(0).expect("field");
            meta.write_byte(BINARY).expect("binary");
            meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
            meta.write_long(-1).expect("missing");
            meta.write_vint(0).expect("min len");
            meta.write_vint(0).expect("max len");
            meta.write_vlong(i64::MAX).expect("huge count");
            meta.write_long(0).expect("offset");
        },
        |_| {},
    );
    assert!(segment.doc_values().is_err());
}

#[test]
fn rejects_bits_zero_repetition_exceeding_bounds() {
    let header_end = dv_data_header_end();
    let segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("kind");
            meta.write_vint(DELTA_COMPRESSED).expect("format");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(header_end).expect("offset");
            meta.write_vlong(i64::MAX).expect("huge count");
            meta.write_vint(16384).expect("block size");
        },
        |data| {
            // bits = 0, min = 0
            data.write_byte(1).expect("token");
        },
    );
    assert!(segment.doc_values().is_err());
}

#[test]
fn rejects_prefix_compressed_dictionary_count_and_amplification() {
    let header_end = dv_data_header_end();

    // 1. Count exceeding input.length() / 2 + 1 from tiny .dvd buffer.
    let count_segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED).expect("kind");
            meta.write_vint(0).expect("field");
            meta.write_byte(BINARY).expect("binary");
            meta.write_vint(BINARY_PREFIX_COMPRESSED).expect("prefix");
            meta.write_long(-1).expect("missing");
            meta.write_vint(0).expect("min len");
            meta.write_vint(10).expect("max len");
            meta.write_vlong(10_000_000).expect("huge count");
            meta.write_long(header_end).expect("offset");
            meta.write_vint(16).expect("address interval");
            meta.write_long(header_end).expect("addresses offset");
            meta.write_vint(1).expect("packed version");
            meta.write_vint(64).expect("block size");
        },
        |_| {},
    );
    assert!(count_segment.doc_values().is_err());

    // 2. Prefix-sharing amplification: one 64 KiB seed + 2,100 zero-suffix
    //    entries sharing the full 64 KiB prefix (~74 KiB .dvd -> > 128 MiB).
    let seed_len = 65_536usize;
    let count = 2_100usize;
    let amplification_segment = dv_segment(
        1,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED).expect("kind");
            meta.write_vint(0).expect("field");
            meta.write_byte(BINARY).expect("binary");
            meta.write_vint(BINARY_PREFIX_COMPRESSED).expect("prefix");
            meta.write_long(-1).expect("missing");
            meta.write_vint(seed_len as i32).expect("min len");
            meta.write_vint(seed_len as i32).expect("max len");
            meta.write_vlong(count as i64).expect("count");
            meta.write_long(header_end).expect("offset");
            meta.write_vint(16).expect("address interval");
            meta.write_long(header_end).expect("addresses offset");
            meta.write_vint(1).expect("packed version");
            meta.write_vint(64).expect("block size");
        },
        |data| {
            data.write_vint(0).expect("shared 0");
            data.write_vint(seed_len as i32).expect("seed length");
            data.write_bytes(&vec![b'a'; seed_len]).expect("seed bytes");
            for _ in 1..count {
                data.write_vint(seed_len as i32).expect("shared seed");
                data.write_vint(0).expect("suffix length 0");
            }
        },
    );
    let err = amplification_segment
        .doc_values()
        .expect_err("prefix-sharing amplification past 128 MiB must fail");
    assert!(
        format!("{err}").contains("exceeds byte limit"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_non_monotonic_binary_variable_ends() {
    let header_end = dv_data_header_end();
    let dict_bytes = b"abcdef";
    let addresses_offset = header_end + dict_bytes.len() as i64;

    let build_segment = |minimum: i64, average: f32, count: i64| {
        dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(SORTED).expect("kind");
                meta.write_vint(0).expect("field");
                meta.write_byte(BINARY).expect("binary");
                meta.write_vint(BINARY_VARIABLE_UNCOMPRESSED)
                    .expect("variable");
                meta.write_long(-1).expect("missing");
                meta.write_vint(2).expect("min len");
                meta.write_vint(5).expect("max len");
                meta.write_vlong(count).expect("count");
                meta.write_long(header_end).expect("offset");
                meta.write_long(addresses_offset).expect("addresses offset");
                meta.write_vint(1).expect("packed version");
                meta.write_vint(64).expect("block size");
            },
            |data| {
                data.write_bytes(dict_bytes).expect("dict bytes");
                data.write_vlong(minimum).expect("min");
                data.write_int(average.to_bits() as i32).expect("avg");
                data.write_vint(0).expect("bits = 0");
            },
        )
    };

    // Non-monotonic ends: [5, 2] via minimum = 5, average = -3.0, bits = 0.
    let err = build_segment(5, -3.0, 2)
        .doc_values()
        .expect_err("non-monotonic ends must fail");
    assert!(
        format!("{err}").contains("non-monotonic binary dictionary end"),
        "unexpected error: {err}"
    );

    // Negative end: [0, -1] via minimum = 0, average = -1.0, bits = 0.
    let err_neg = build_segment(0, -1.0, 2)
        .doc_values()
        .expect_err("negative end must fail");
    assert!(
        format!("{err_neg}").contains("negative binary dictionary end"),
        "unexpected error: {err_neg}"
    );

    // Out-of-bounds end past input.length(): [1000].
    let err_oob = build_segment(1000, 0.0, 1)
        .doc_values()
        .expect_err("out-of-bounds end must fail");
    assert!(
        format!("{err_oob}").contains("past data length"),
        "unexpected error: {err_oob}"
    );
}

#[test]
fn rejects_sorted_set_with_addresses_bits_zero_block_packed_amplification() {
    let header_end = dv_data_header_end();
    let documents = 100_000i32;
    let dict_count = 1_000usize;
    let amplified_count = MAX_PACKED_VALUES + 1;
    let block_count = amplified_count.div_ceil(MAX_BLOCK_SIZE);

    let segment = dv_segment(
        documents,
        |meta| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED_SET).expect("kind");
            meta.write_vint(SORTED_SET_WITH_ADDRESSES).expect("layout");
            // Dictionary: 1,000 1-byte entries -> max_count = documents * 1000 = 100M.
            meta.write_vint(0).expect("field");
            meta.write_byte(BINARY).expect("binary");
            meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("min len");
            meta.write_vint(1).expect("max len");
            meta.write_vlong(dict_count as i64).expect("dict count");
            meta.write_long(header_end).expect("offset");
            // Ordinals: DELTA_COMPRESSED with > MAX_PACKED_VALUES entries encoded as 1-byte bits=0 blocks.
            meta.write_vint(0).expect("field");
            meta.write_byte(NUMERIC).expect("numeric");
            meta.write_vint(DELTA_COMPRESSED).expect("delta");
            meta.write_long(-1).expect("missing");
            meta.write_vint(1).expect("packed version");
            meta.write_long(header_end + dict_count as i64)
                .expect("ordinals offset");
            meta.write_vlong(amplified_count as i64)
                .expect("amplified count");
            meta.write_vint(MAX_BLOCK_SIZE as i32).expect("block size");
        },
        |data| {
            data.write_bytes(&vec![b'x'; dict_count])
                .expect("dict entries");
            for _ in 0..block_count {
                // token = (0 << 1) | 1 => bits = 0, min = 0
                data.write_byte(1).expect("bits=0 block");
            }
        },
    );
    let err = segment
        .doc_values()
        .expect_err("bits=0 block_packed amplification in SORTED_SET_WITH_ADDRESSES must fail");
    assert!(
        format!("{err}").contains("exceeds bound"),
        "unexpected error: {err}"
    );

    // Direct block_packed guard check: even with enough 1-byte bits=0 blocks in input,
    // count > MAX_PACKED_VALUES must be rejected before extending values.
    let bytes = vec![1u8; block_count];
    let mut input = ByteInput::new("_0.dvd", &bytes);
    let direct_err = block_packed(&mut input, amplified_count, MAX_BLOCK_SIZE)
        .expect_err("direct block_packed amplification must fail");
    assert!(
        format!("{direct_err}").contains("exceeds limit"),
        "unexpected error: {direct_err}"
    );
}
