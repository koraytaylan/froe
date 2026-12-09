//! Adler-32 (RFC 1950), the checksum of the zlib wrapper.

/// The largest prime below 2^16.
const BASE: u32 = 65521;
/// The most bytes summed before a reduction keeps `b` below 2^32 (zlib's
/// `NMAX`).
const MAX_RUN: usize = 5552;

/// Continue the Adler-32 `adler` over `bytes`; start from 1.
pub(super) fn adler32(adler: u32, bytes: &[u8]) -> u32 {
    let mut low = adler & 0xffff;
    let mut high = adler >> 16;
    for run in bytes.chunks(MAX_RUN) {
        for &byte in run {
            low += u32::from(byte);
            high += low;
        }
        low %= BASE;
        high %= BASE;
    }
    high << 16 | low
}

#[cfg(test)]
mod tests {
    use super::adler32;

    #[test]
    fn matches_the_rfc_1950_example() {
        assert_eq!(adler32(1, b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn is_one_for_empty_input() {
        assert_eq!(adler32(1, &[]), 1);
    }

    #[test]
    fn continues_across_split_input() {
        let bytes: Vec<u8> = (0..20_000u32).map(|n| (n * 7 + 3) as u8).collect();
        let whole = adler32(1, &bytes);
        let split = adler32(adler32(1, &bytes[..7_777]), &bytes[7_777..]);
        assert_eq!(whole, split);
    }
}
