//! A long `FileDataStore` ID can contain a whole in-memory record. Verify
//! its hex and decimal length without materializing the encoded string.
use super::{
    Error, ExternalCheck, RecordIdentifier, Result, SegmentProvider, read_binary_stream,
    read_string_stored_length,
};
use std::io::Read;

pub(super) fn verify_identifier(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    verify: &ExternalCheck<'_>,
) -> Result<()> {
    if read_string_stored_length(provider, record)? <= 4096 {
        return verify(&crate::content::value::read_string(provider, record)?);
    }
    verify_inline_id(read_binary_stream(provider, record)?)
}

fn invalid() -> Error {
    Error::InvalidFormat {
        details: "invalid long in-memory FileDataStore binary identifier or length".to_owned(),
    }
}

fn verify_inline_id(mut source: impl Read) -> Result<()> {
    let mut prefix = [0; 2];
    source.read_exact(&mut prefix)?;
    if &prefix != b"0x" {
        return Err(invalid());
    }
    let mut digits = 0u64;
    let mut length = None;
    let mut separator = false;
    let mut buffer = [0; 8192];
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if separator && byte.is_ascii_digit() {
                length = Some(
                    length
                        .unwrap_or(0u64)
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(u64::from(byte - b'0')))
                        .ok_or_else(invalid)?,
                );
            } else if !separator && byte == b'#' {
                separator = true;
            } else if !separator && byte.is_ascii_hexdigit() {
                digits += 1;
            } else {
                return Err(invalid());
            }
        }
    }
    if !digits.is_multiple_of(2) || (separator && length != Some(digits / 2)) {
        return Err(invalid());
    }
    Ok(())
}

#[test]
fn long_ids_stream_across_block_boundaries_and_reject_bad_suffixes() {
    let body = format!("0x{}", "ab".repeat(8191));
    for suffix in [
        "",
        "#8191",
        "#8192",
        "#",
        "a",
        "g0",
        "#18446744073709551616",
    ] {
        let input = format!("{body}{suffix}");
        assert_eq!(
            verify_inline_id(input.as_bytes()).is_ok(),
            matches!(suffix, "" | "#8191")
        );
    }
}
