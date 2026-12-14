//! Reading a string value: small and medium forms inline, long ones
//! assembled from the block list their record points at.

use super::{
    BLOCK_SIZE, Error, MEDIUM_VALUE_LIMIT, RecordIdentifier, Result, SMALL_VALUE_LIMIT,
    SegmentProvider, uncounted_list_entry,
};

/// Maximum number of stored UTF-8 bytes [`read_string`] will materialize
/// in memory (64 MiB).
pub const MAX_STRING_MATERIALIZED_BYTES: u64 = 64 * 1024 * 1024;

/// Returns the stored UTF-8 byte length of a string record without reading
/// or materializing its content.
pub(crate) fn read_string_stored_length(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
) -> Result<u64> {
    let view = provider.segment(identifier.segment)?;
    let head = view.read_u8(identifier.record_number, 0)?;
    if head & 0x80 == 0 {
        return Ok(u64::from(head));
    }
    if head & 0x40 == 0 {
        return Ok(
            u64::from(view.read_u16(identifier.record_number, 0)? & 0x3fff) + SMALL_VALUE_LIMIT,
        );
    }
    if head & 0xe0 != 0xc0 {
        return Err(Error::InvalidFormat {
            details: format!(
                "record {identifier} starts with binary marker {head:#04x} and is not a string"
            ),
        });
    }
    let stored = view.read_u64(identifier.record_number, 0)?;
    let length = (stored & 0x3fff_ffff_ffff_ffff) + MEDIUM_VALUE_LIMIT;
    if length >= i32::MAX as u64 {
        return Err(Error::InvalidFormat {
            details: format!("string of {length} bytes in record {identifier} is too long"),
        });
    }
    Ok(length)
}

/// Reads one string only after reserving its declared bytes from a cumulative
/// caller-owned materialization budget.
pub(crate) fn read_string_with_stored_byte_budget(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    maximum_stored_bytes: u64,
    consumed_stored_bytes: &mut u64,
) -> Result<String> {
    let length = read_string_stored_length(provider, identifier)?;
    let attempted_stored_bytes = consumed_stored_bytes.saturating_add(length);
    if attempted_stored_bytes > maximum_stored_bytes {
        return Err(Error::StringMaterializationBudgetExceeded {
            maximum_stored_bytes,
            attempted_stored_bytes,
            value_identifier: identifier,
        });
    }
    *consumed_stored_bytes = attempted_stored_bytes;
    read_string(provider, identifier)
}

/// Reads a string value record and decodes it as UTF-8.
///
/// Invalid UTF-8 sequences become replacement characters, matching the
/// lenient decoding of the Java implementation.
pub fn read_string(provider: &dyn SegmentProvider, identifier: RecordIdentifier) -> Result<String> {
    let view = provider.segment(identifier.segment)?;
    let head = view.read_u8(identifier.record_number, 0)?;
    if head & 0x80 == 0 {
        // Small: the length byte, then the bytes.
        let length = usize::from(head);
        let bytes = view.read_bytes(identifier.record_number, 1, length)?;
        return Ok(String::from_utf8_lossy(bytes).into_owned());
    }
    if head & 0x40 == 0 {
        // Medium: a two-byte length, then the bytes.
        let stored = view.read_u16(identifier.record_number, 0)?;
        let length = usize::from(stored & 0x3FFF) + SMALL_VALUE_LIMIT as usize;
        let bytes = view.read_bytes(identifier.record_number, 2, length)?;
        return Ok(String::from_utf8_lossy(bytes).into_owned());
    }
    if head & 0x20 != 0 {
        return Err(Error::InvalidFormat {
            details: format!(
                "record {identifier} starts with binary marker {head:#04x} and is not a string"
            ),
        });
    }
    // Long: an eight-byte length, then the record identifier of the block
    // list. The Java string reader masks 62 bits here (the blob reader
    // masks 61); both agree for every length a writer can produce.
    let stored = view.read_u64(identifier.record_number, 0)?;
    let length = (stored & 0x3FFF_FFFF_FFFF_FFFF) + MEDIUM_VALUE_LIMIT;
    if length >= i32::MAX as u64 {
        return Err(Error::InvalidFormat {
            details: format!("string of {length} bytes in record {identifier} is too long"),
        });
    }
    if length > MAX_STRING_MATERIALIZED_BYTES {
        return Err(Error::InvalidFormat {
            details: format!(
                "string of {length} bytes in record {identifier} exceeds maximum materialized \
                 size of {MAX_STRING_MATERIALIZED_BYTES} bytes"
            ),
        });
    }
    let list_identifier = view.read_record_identifier(identifier.record_number, 8, 0)?;
    let block_count = length.div_ceil(BLOCK_SIZE);
    let mut text = String::with_capacity((length as usize).min(1 << 20));
    let mut carry = [0u8; 4];
    let mut carry_len = 0usize;
    let mut remaining = length;
    for block_index in 0..block_count {
        let block_identifier =
            uncounted_list_entry(provider, list_identifier, block_count, block_index)?;
        let block_length = remaining.min(BLOCK_SIZE) as usize;
        let block_view = provider.segment(block_identifier.segment)?;
        let block = block_view.read_bytes(block_identifier.record_number, 0, block_length)?;
        remaining -= block_length as u64;
        push_lossy_utf8_chunk(&mut text, &mut carry, &mut carry_len, block, remaining == 0);
    }
    Ok(text)
}

fn push_lossy_utf8_chunk(
    output: &mut String,
    carry: &mut [u8; 4],
    carry_len: &mut usize,
    mut block: &[u8],
    is_last: bool,
) {
    if *carry_len > 0 {
        let take = block.len().min(4 - *carry_len);
        carry[*carry_len..*carry_len + take].copy_from_slice(&block[..take]);
        let window_len = *carry_len + take;
        let chunk = carry[..window_len]
            .utf8_chunks()
            .next()
            .expect("carry is non-empty");
        if chunk.valid().is_empty() {
            if !is_last
                && block.len() == take
                && window_len < 4
                && chunk.invalid().len() == window_len
            {
                *carry_len = window_len;
                return;
            }
            output.push('\u{FFFD}');
            let consumed = chunk.invalid().len();
            block = &block[consumed - *carry_len..];
        } else {
            output.push_str(chunk.valid());
            let consumed = chunk.valid().len();
            block = &block[consumed - *carry_len..];
        }
        *carry_len = 0;
    }

    let mut chunks = block.utf8_chunks().peekable();
    while let Some(chunk) = chunks.next() {
        output.push_str(chunk.valid());
        let invalid = chunk.invalid();
        if !invalid.is_empty() {
            if !is_last && chunks.peek().is_none() {
                carry[..invalid.len()].copy_from_slice(invalid);
                *carry_len = invalid.len();
            } else {
                output.push('\u{FFFD}');
            }
        }
    }
}

/// Validates a string value record's length and readable blocks without
/// materializing its content in memory.
pub(crate) fn verify_string_content(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
) -> Result<()> {
    let length = read_string_stored_length(provider, identifier)?;
    let view = provider.segment(identifier.segment)?;
    let head = view.read_u8(identifier.record_number, 0)?;
    if head & 0x80 == 0 {
        view.read_bytes(identifier.record_number, 1, length as usize)?;
        return Ok(());
    }
    if head & 0x40 == 0 {
        view.read_bytes(identifier.record_number, 2, length as usize)?;
        return Ok(());
    }

    let list_identifier = view.read_record_identifier(identifier.record_number, 8, 0)?;
    let block_count = length.div_ceil(BLOCK_SIZE);
    let mut remaining = length;
    for block_index in 0..block_count {
        let block_identifier =
            uncounted_list_entry(provider, list_identifier, block_count, block_index)?;
        let block_length = remaining.min(BLOCK_SIZE) as usize;
        provider.segment(block_identifier.segment)?.read_bytes(
            block_identifier.record_number,
            0,
            block_length,
        )?;
        remaining -= block_length as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::read_string;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::content::value::binary::read_binary_content;
    use crate::content::value::read_value_length;
    use crate::content::value::test_support::small_string_record;
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;

    #[test]
    fn reads_small_strings() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(&[], &[(0, 4, small_string_record("jcr:content"))]),
        );
        let identifier = RecordIdentifier::new(segment, 0);
        assert_eq!(
            read_value_length(&provider, identifier).expect("length"),
            11
        );
        assert_eq!(
            read_string(&provider, identifier).expect("string"),
            "jcr:content"
        );
    }

    #[test]
    fn reads_empty_and_boundary_small_strings() {
        let segment = data_segment_identifier(1);
        let longest_small = "x".repeat(127);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (0, 4, small_string_record("")),
                    (1, 4, small_string_record(&longest_small)),
                ],
            ),
        );
        assert_eq!(
            read_string(&provider, RecordIdentifier::new(segment, 0)).expect("empty"),
            ""
        );
        assert_eq!(
            read_string(&provider, RecordIdentifier::new(segment, 1)).expect("boundary"),
            longest_small
        );
    }

    #[test]
    fn reads_medium_strings() {
        let segment = data_segment_identifier(1);
        let text = "y".repeat(128);
        let mut record = ((0x8000u16) | (text.len() as u16 - 128))
            .to_be_bytes()
            .to_vec();
        record.extend_from_slice(text.as_bytes());
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &[(0, 4, record)]));
        let identifier = RecordIdentifier::new(segment, 0);
        assert_eq!(
            read_value_length(&provider, identifier).expect("length"),
            128
        );
        assert_eq!(read_string(&provider, identifier).expect("string"), text);
    }

    #[test]
    fn reads_long_strings_from_block_lists() {
        let segment = data_segment_identifier(1);
        let text = "z".repeat(20_000);
        // Five blocks: records 1-5, each 4096 bytes except the last.
        let mut records: Vec<(u32, u8, Vec<u8>)> = Vec::new();
        for (block_index, chunk) in text.as_bytes().chunks(4096).enumerate() {
            records.push((1 + block_index as u32, 5, chunk.to_vec()));
        }
        // Record 10: the bucket listing the five blocks.
        let mut bucket = Vec::new();
        for block_record in 1..=5u32 {
            bucket.extend_from_slice(&[0, 0]);
            bucket.extend_from_slice(&block_record.to_be_bytes());
        }
        records.push((10, 2, bucket));
        // Record 11: the long value head: length and list identifier.
        let mut value = ((text.len() as u64 - 16512) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        value.extend_from_slice(&[0, 0]);
        value.extend_from_slice(&10u32.to_be_bytes());
        records.push((11, 4, value));

        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        let identifier = RecordIdentifier::new(segment, 11);
        assert_eq!(
            read_value_length(&provider, identifier).expect("length"),
            20_000
        );
        assert_eq!(read_string(&provider, identifier).expect("string"), text);
        assert_eq!(
            read_binary_content(&provider, identifier).expect("content"),
            text.as_bytes()
        );
    }

    fn long_string_provider_from_bytes(bytes: &[u8]) -> (MemorySegmentProvider, RecordIdentifier) {
        let segment = data_segment_identifier(2);
        let mut records: Vec<(u32, u8, Vec<u8>)> = Vec::new();
        let mut bucket = Vec::new();
        for (block_index, chunk) in bytes.chunks(4096).enumerate() {
            let block_record = 1 + block_index as u32;
            records.push((block_record, 5, chunk.to_vec()));
            bucket.extend_from_slice(&[0, 0]);
            bucket.extend_from_slice(&block_record.to_be_bytes());
        }
        records.push((100, 2, bucket));
        let mut value = ((bytes.len() as u64 - super::MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        value.extend_from_slice(&[0, 0]);
        value.extend_from_slice(&100u32.to_be_bytes());
        records.push((101, 4, value));

        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        (provider, RecordIdentifier::new(segment, 101))
    }

    #[test]
    fn stream_decodes_utf8_split_across_block_boundaries() {
        let mut bytes = Vec::new();
        // Block 0 (4096 bytes): ends with first byte of 'é' (0xC3 0xA9).
        bytes.resize(4095, b'a');
        bytes.push(0xC3);
        // Block 1 (4096 bytes): starts with 0xA9, ends with 2 bytes of '€' (0xE2 0x82 0xAC).
        bytes.push(0xA9);
        bytes.resize(4096 + 4094, b'b');
        bytes.extend_from_slice(&[0xE2, 0x82]);
        // Block 2 (4096 bytes): starts with 0xAC, ends with 1 byte of '😀' (0xF0 0x9F 0x98 0x80).
        bytes.push(0xAC);
        bytes.resize(2 * 4096 + 4095, b'c');
        bytes.push(0xF0);
        // Block 3 (4096 bytes): starts with [0x9F, 0x98, 0x80], ends with 3 bytes of '😀'.
        bytes.extend_from_slice(&[0x9F, 0x98, 0x80]);
        bytes.resize(3 * 4096 + 4093, b'd');
        bytes.extend_from_slice(&[0xF0, 0x9F, 0x98]);
        // Block 4 (4096 bytes): starts with 0x80, ends with incomplete invalid [0xE2, 0x82].
        bytes.push(0x80);
        bytes.resize(4 * 4096 + 4094, b'e');
        bytes.extend_from_slice(&[0xE2, 0x82]);
        // Block 5: starts with ASCII 'z' so [0xE2, 0x82] turns into one replacement char.
        bytes.extend_from_slice(b"z-end");

        let expected = String::from_utf8_lossy(&bytes).into_owned();
        let (provider, identifier) = long_string_provider_from_bytes(&bytes);
        assert_eq!(
            read_string(&provider, identifier).expect("decoded"),
            expected
        );
    }

    #[test]
    fn rejects_oversized_long_string_materialization_while_streaming_verification_succeeds() {
        use super::{
            BLOCK_SIZE, MAX_STRING_MATERIALIZED_BYTES, read_string_stored_length,
            verify_string_content,
        };
        use crate::content::value::test_support::{long_binary_record, repeated_local_identifiers};
        use crate::error::Error;

        let segment = data_segment_identifier(3);
        let oversized_length = MAX_STRING_MATERIALIZED_BYTES + BLOCK_SIZE;
        let block_count = oversized_length.div_ceil(BLOCK_SIZE);
        let top_entries = block_count.div_ceil(255) as usize;
        // `long_binary_record` encodes a `0xC0..` (`0x3 << 62`) long-value header,
        // identical to a long string record head.
        let records = [
            (1, 5, vec![b'x'; BLOCK_SIZE as usize]),
            (10, 2, repeated_local_identifiers(1, 255)),
            (11, 2, repeated_local_identifiers(10, top_entries)),
            (12, 4, long_binary_record(oversized_length, 11)),
        ];
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        let identifier = RecordIdentifier::new(segment, 12);

        assert_eq!(
            read_string_stored_length(&provider, identifier).expect("stored length"),
            oversized_length
        );
        let error =
            read_string(&provider, identifier).expect_err("oversized read_string must fail");
        assert!(matches!(error, Error::InvalidFormat { .. }));
        verify_string_content(&provider, identifier).expect(
            "verify_string_content stream-validates strings larger than materialization cap",
        );
    }
}
