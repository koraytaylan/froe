//! `PDFBox`'s `RC4Cipher`: the key schedule rejects keys outside 1–32
//! bytes with an `IllegalArgumentException`; the stream is plain RC4.

use crate::tika::pdf::cos::PdfResult;

use super::java_runtime;

/// `RC4Cipher.setKey(key)` then `write(data, output)`: `data` encrypted (or
/// decrypted, the same) with `key`.
pub(super) fn rc4(key: &[u8], data: &[u8]) -> PdfResult<Vec<u8>> {
    if key.is_empty() || key.len() > 32 {
        return Err(java_runtime("IllegalArgumentException"));
    }
    let mut state: [u8; 256] = std::array::from_fn(|index| index as u8);
    let mut salt_index = 0usize;
    for index in 0..256 {
        salt_index =
            (usize::from(key[index % key.len()]) + usize::from(state[index]) + salt_index) % 256;
        state.swap(index, salt_index);
    }
    let mut first = 0usize;
    let mut second = 0usize;
    Ok(data
        .iter()
        .map(|byte| {
            first = (first + 1) % 256;
            second = (usize::from(state[first]) + second) % 256;
            state.swap(first, second);
            let index = (usize::from(state[first]) + usize::from(state[second])) % 256;
            byte ^ state[index]
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::rc4;
    use crate::sha256::lower_hex;

    /// RFC 6229's first keystream bytes, for a 5-byte and a 16-byte key.
    #[test]
    fn matches_rfc_6229() {
        let stream = rc4(&[1, 2, 3, 4, 5], &[0; 16]).unwrap();
        assert_eq!(lower_hex(&stream), "b2396305f03dc027ccc3524a0a1118a8");
        let key: Vec<u8> = (1..=16).collect();
        let stream = rc4(&key, &[0; 16]).unwrap();
        assert_eq!(lower_hex(&stream), "9ac7cc9a609d1ef7b2932899cde41b97");
        assert!(rc4(&[], b"x").is_err());
        assert!(rc4(&[0; 33], b"x").is_err());
    }
}
