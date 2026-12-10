//! AES (FIPS 197) and the `javax.crypto` modes `PDFBox`'s security handler
//! asks the JDK for: `AES/CBC/PKCS5Padding` decryption (with the
//! observable hold-back of the last block — a padded decryption never
//! hands out its final block before `doFinal` — which decides how much a
//! failing `CipherInputStream` has already handed out),
//! `AES/CBC/NoPadding` and `AES/ECB/NoPadding`.

/// The S-box (FIPS 197 §5.1.1).
const SUBSTITUTION: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

/// The inverse S-box.
const INVERSE_SUBSTITUTION: [u8; 256] = invert(&SUBSTITUTION);

/// The round tables of the cipher: `MixColumns` of one substituted byte
/// (multipliers 2, 1, 1, 3) for each of the four row positions.
const ENCRYPT_TABLES: [[u32; 256]; 4] = rotations(&round_table(&SUBSTITUTION, [2, 1, 1, 3]));

/// The round tables of the inverse cipher (multipliers 14, 9, 13, 11).
const DECRYPT_TABLES: [[u32; 256]; 4] =
    rotations(&round_table(&INVERSE_SUBSTITUTION, [14, 9, 13, 11]));

/// The inverse of a permutation of the bytes.
const fn invert(table: &[u8; 256]) -> [u8; 256] {
    let mut inverse = [0u8; 256];
    let mut index = 0;
    while index < 256 {
        inverse[table[index] as usize] = index as u8;
        index += 1;
    }
    inverse
}

/// Multiplication in GF(2⁸) modulo x⁸ + x⁴ + x³ + x + 1.
const fn multiply(mut left: u8, mut right: u8) -> u8 {
    let mut product = 0u8;
    while right != 0 {
        if right & 1 != 0 {
            product ^= left;
        }
        let carry = left & 0x80 != 0;
        left <<= 1;
        if carry {
            left ^= 0x1b;
        }
        right >>= 1;
    }
    product
}

/// One column of a round: each substituted byte times the multipliers,
/// big-endian.
const fn round_table(substitution: &[u8; 256], multipliers: [u8; 4]) -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let value = substitution[index];
        table[index] = ((multiply(value, multipliers[0]) as u32) << 24)
            | ((multiply(value, multipliers[1]) as u32) << 16)
            | ((multiply(value, multipliers[2]) as u32) << 8)
            | (multiply(value, multipliers[3]) as u32);
        index += 1;
    }
    table
}

/// The table and its rotations by 8, 16 and 24 bits to the right.
const fn rotations(table: &[u32; 256]) -> [[u32; 256]; 4] {
    let mut tables = [[0u32; 256]; 4];
    let mut index = 0;
    while index < 256 {
        tables[0][index] = table[index];
        tables[1][index] = table[index].rotate_right(8);
        tables[2][index] = table[index].rotate_right(16);
        tables[3][index] = table[index].rotate_right(24);
        index += 1;
    }
    tables
}

/// One output column of a full round: the four bytes (top, second,
/// third, bottom) looked up in the round tables, plus the round key.
fn round_column(tables: &[[u32; 256]; 4], words: [u32; 4], key: u32) -> u32 {
    tables[0][(words[0] >> 24) as usize]
        ^ tables[1][((words[1] >> 16) & 0xff) as usize]
        ^ tables[2][((words[2] >> 8) & 0xff) as usize]
        ^ tables[3][(words[3] & 0xff) as usize]
        ^ key
}

/// One output column of the last round: the four bytes through the
/// substitution, plus the round key.
fn last_column(substitution: &[u8; 256], words: [u32; 4], key: u32) -> u32 {
    ((u32::from(substitution[(words[0] >> 24) as usize]) << 24)
        | (u32::from(substitution[((words[1] >> 16) & 0xff) as usize]) << 16)
        | (u32::from(substitution[((words[2] >> 8) & 0xff) as usize]) << 8)
        | u32::from(substitution[(words[3] & 0xff) as usize]))
        ^ key
}

/// The S-box applied to each byte of a word.
fn substitute_word(word: u32) -> u32 {
    last_column(&SUBSTITUTION, [word; 4], 0)
}

/// An expanded AES key: the cipher's and the inverse cipher's round keys.
pub(super) struct Aes {
    /// The round keys of the cipher, four words a round.
    encrypt_keys: Vec<u32>,
    /// The round keys of the equivalent inverse cipher.
    decrypt_keys: Vec<u32>,
    /// The number of rounds (10, 12 or 14).
    rounds: usize,
}

impl Aes {
    /// `SecretKeySpec(key, "AES")` and `Cipher.init`: the key expansion,
    /// or the `InvalidKeyException` message for a key that is not 16, 24
    /// or 32 bytes long.
    pub(super) fn new(key: &[u8]) -> Result<Self, String> {
        if !matches!(key.len(), 16 | 24 | 32) {
            return Err(format!(
                "java.security.InvalidKeyException: Invalid AES key length: {} bytes",
                key.len()
            ));
        }
        let key_words = key.len() / 4;
        let rounds = key_words + 6;
        let total = 4 * (rounds + 1);
        let mut encrypt_keys: Vec<u32> = key
            .chunks_exact(4)
            .map(|chunk| u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
            .collect();
        let mut round_constant: u8 = 1;
        for index in key_words..total {
            let mut word = encrypt_keys[index - 1];
            if index % key_words == 0 {
                word = substitute_word(word.rotate_left(8)) ^ (u32::from(round_constant) << 24);
                round_constant = multiply(round_constant, 2);
            } else if key_words > 6 && index % key_words == 4 {
                word = substitute_word(word);
            }
            encrypt_keys.push(encrypt_keys[index - key_words] ^ word);
        }
        let mut decrypt_keys = Vec::with_capacity(total);
        for round in (0..=rounds).rev() {
            for column in 0..4 {
                let word = encrypt_keys[4 * round + column];
                decrypt_keys.push(if round == 0 || round == rounds {
                    word
                } else {
                    inverse_mix_column(word)
                });
            }
        }
        Ok(Self {
            encrypt_keys,
            decrypt_keys,
            rounds,
        })
    }

    /// The cipher on one block of four big-endian words.
    fn encrypt_words(&self, input: [u32; 4]) -> [u32; 4] {
        let keys = &self.encrypt_keys;
        let [mut first, mut second, mut third, mut fourth] = [
            input[0] ^ keys[0],
            input[1] ^ keys[1],
            input[2] ^ keys[2],
            input[3] ^ keys[3],
        ];
        let mut offset = 4;
        for _ in 1..self.rounds {
            let next = [
                round_column(
                    &ENCRYPT_TABLES,
                    [first, second, third, fourth],
                    keys[offset],
                ),
                round_column(
                    &ENCRYPT_TABLES,
                    [second, third, fourth, first],
                    keys[offset + 1],
                ),
                round_column(
                    &ENCRYPT_TABLES,
                    [third, fourth, first, second],
                    keys[offset + 2],
                ),
                round_column(
                    &ENCRYPT_TABLES,
                    [fourth, first, second, third],
                    keys[offset + 3],
                ),
            ];
            [first, second, third, fourth] = next;
            offset += 4;
        }
        [
            last_column(&SUBSTITUTION, [first, second, third, fourth], keys[offset]),
            last_column(
                &SUBSTITUTION,
                [second, third, fourth, first],
                keys[offset + 1],
            ),
            last_column(
                &SUBSTITUTION,
                [third, fourth, first, second],
                keys[offset + 2],
            ),
            last_column(
                &SUBSTITUTION,
                [fourth, first, second, third],
                keys[offset + 3],
            ),
        ]
    }

    /// The equivalent inverse cipher on one block of four big-endian
    /// words.
    fn decrypt_words(&self, input: [u32; 4]) -> [u32; 4] {
        let keys = &self.decrypt_keys;
        let [mut first, mut second, mut third, mut fourth] = [
            input[0] ^ keys[0],
            input[1] ^ keys[1],
            input[2] ^ keys[2],
            input[3] ^ keys[3],
        ];
        let mut offset = 4;
        for _ in 1..self.rounds {
            let next = [
                round_column(
                    &DECRYPT_TABLES,
                    [first, fourth, third, second],
                    keys[offset],
                ),
                round_column(
                    &DECRYPT_TABLES,
                    [second, first, fourth, third],
                    keys[offset + 1],
                ),
                round_column(
                    &DECRYPT_TABLES,
                    [third, second, first, fourth],
                    keys[offset + 2],
                ),
                round_column(
                    &DECRYPT_TABLES,
                    [fourth, third, second, first],
                    keys[offset + 3],
                ),
            ];
            [first, second, third, fourth] = next;
            offset += 4;
        }
        [
            last_column(
                &INVERSE_SUBSTITUTION,
                [first, fourth, third, second],
                keys[offset],
            ),
            last_column(
                &INVERSE_SUBSTITUTION,
                [second, first, fourth, third],
                keys[offset + 1],
            ),
            last_column(
                &INVERSE_SUBSTITUTION,
                [third, second, first, fourth],
                keys[offset + 2],
            ),
            last_column(
                &INVERSE_SUBSTITUTION,
                [fourth, third, second, first],
                keys[offset + 3],
            ),
        ]
    }

    /// The cipher on one block.
    #[cfg(test)]
    pub(super) fn encrypt_block(&self, block: &mut [u8; 16]) {
        let words = self.encrypt_words(load(block));
        store(block, words);
    }

    /// The equivalent inverse cipher on one block.
    pub(super) fn decrypt_block(&self, block: &mut [u8; 16]) {
        let words = self.decrypt_words(load(block));
        store(block, words);
    }
}

/// Sixteen bytes as four big-endian words.
fn load(bytes: &[u8]) -> [u32; 4] {
    [
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    ]
}

/// Four big-endian words into sixteen bytes.
fn store(bytes: &mut [u8], words: [u32; 4]) {
    bytes[0..4].copy_from_slice(&words[0].to_be_bytes());
    bytes[4..8].copy_from_slice(&words[1].to_be_bytes());
    bytes[8..12].copy_from_slice(&words[2].to_be_bytes());
    bytes[12..16].copy_from_slice(&words[3].to_be_bytes());
}

/// `InvMixColumns` of one round-key word (the S-box cancels the table's
/// inverse S-box).
fn inverse_mix_column(word: u32) -> u32 {
    round_column(&DECRYPT_TABLES, [substitute_word(word); 4], 0)
}

/// The JDK's `IllegalBlockSizeException` text for a padded decryption.
const PADDED_BLOCK_SIZE: &str = "javax.crypto.IllegalBlockSizeException: Input length must be multiple of 16 when decrypting with padded cipher";

/// The JDK's `BadPaddingException` text.
const BAD_PADDING: &str = "javax.crypto.BadPaddingException: Given final block not properly padded. Such issues can arise if a bad key is used during decryption.";

/// The JDK's `IllegalBlockSizeException` text for an unpadded cipher.
const UNPADDED_BLOCK_SIZE: &str =
    "javax.crypto.IllegalBlockSizeException: Input length not multiple of 16 bytes";

/// Why `doFinal` threw a `GeneralSecurityException` in a padded CBC
/// decryption.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PaddedFailure {
    /// What the cipher's `update` calls returned before `doFinal` threw:
    /// all but the held-back last block (at least one byte held back).
    pub(super) processed: Vec<u8>,
    /// The exception, as `IOException(cause)` reports it
    /// (`cause.toString()`).
    pub(super) message: &'static str,
}

/// `AES/CBC/PKCS5Padding` decryption of `data` under `iv`.
pub(super) fn decrypt_cbc_padded(
    cipher: &Aes,
    iv: &[u8; 16],
    data: &[u8],
) -> Result<Vec<u8>, PaddedFailure> {
    // A padded decryption's `update` hands out complete blocks but keeps at
    // least one block's worth (plus any partial block) back for `doFinal`.
    let held_back = if data.len() > 16 {
        let available = data.len() - 16;
        available - available % 16
    } else {
        0
    };
    if !data.len().is_multiple_of(16) {
        return Err(PaddedFailure {
            processed: decrypt_cbc(cipher, iv, &data[..held_back]),
            message: PADDED_BLOCK_SIZE,
        });
    }
    let mut plain = decrypt_cbc(cipher, iv, data);
    if plain.is_empty() {
        return Ok(plain);
    }
    let last = plain[plain.len() - 1];
    let padding = usize::from(last);
    let valid = (1..=16).contains(&padding)
        && padding <= plain.len()
        && plain[plain.len() - padding..]
            .iter()
            .all(|byte| *byte == last);
    if !valid {
        plain.truncate(held_back);
        return Err(PaddedFailure {
            processed: plain,
            message: BAD_PADDING,
        });
    }
    plain.truncate(plain.len() - padding);
    Ok(plain)
}

/// CBC decryption of whole blocks.
fn decrypt_cbc(cipher: &Aes, iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut previous = *iv;
    let mut plain = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for (byte, chain) in block.iter_mut().zip(previous) {
            *byte ^= chain;
        }
        plain.extend_from_slice(&block);
        previous.copy_from_slice(chunk);
    }
    plain
}

/// `AES/CBC/NoPadding` decryption; the message of the
/// `IllegalBlockSizeException` when `data` is not whole blocks.
pub(super) fn decrypt_cbc_unpadded(
    cipher: &Aes,
    iv: &[u8; 16],
    data: &[u8],
) -> Result<Vec<u8>, &'static str> {
    if !data.len().is_multiple_of(16) {
        return Err(UNPADDED_BLOCK_SIZE);
    }
    Ok(decrypt_cbc(cipher, iv, data))
}

/// `AES/CBC/NoPadding` encryption of whole blocks (the caller's input is
/// always a multiple of 64 bytes).
pub(super) fn encrypt_cbc_unpadded(cipher: &Aes, iv: &[u8], data: &[u8]) -> Vec<u8> {
    let mut previous = load(iv);
    let mut encrypted = vec![0u8; data.len() - data.len() % 16];
    for (chunk, output) in data.chunks_exact(16).zip(encrypted.chunks_exact_mut(16)) {
        let plain = load(chunk);
        previous = cipher.encrypt_words([
            plain[0] ^ previous[0],
            plain[1] ^ previous[1],
            plain[2] ^ previous[2],
            plain[3] ^ previous[3],
        ]);
        store(output, previous);
    }
    encrypted
}

/// `AES/ECB/NoPadding` decryption; the message of the
/// `IllegalBlockSizeException` when `data` is not whole blocks.
pub(super) fn decrypt_ecb_unpadded(cipher: &Aes, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    if !data.len().is_multiple_of(16) {
        return Err(UNPADDED_BLOCK_SIZE);
    }
    let mut plain = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        plain.extend_from_slice(&block);
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::{Aes, decrypt_cbc_padded};
    use crate::sha256::lower_hex;

    /// The hexadecimal string as bytes.
    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect()
    }

    /// FIPS 197 appendix C: the three key sizes, both directions.
    #[test]
    fn matches_the_standard_examples() {
        let plain = bytes("00112233445566778899aabbccddeeff");
        let cases = [
            (
                "000102030405060708090a0b0c0d0e0f",
                "69c4e0d86a7b0430d8cdb78070b4c55a",
            ),
            (
                "000102030405060708090a0b0c0d0e0f1011121314151617",
                "dda97ca4864cdfe06eaf70a0ec0d7191",
            ),
            (
                "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
                "8ea2b7ca516745bfeafc49904b496089",
            ),
        ];
        for (key, expected) in cases {
            let cipher = Aes::new(&bytes(key)).unwrap();
            let mut block = [0u8; 16];
            block.copy_from_slice(&plain);
            cipher.encrypt_block(&mut block);
            assert_eq!(lower_hex(&block), expected);
            cipher.decrypt_block(&mut block);
            assert_eq!(block.to_vec(), plain);
        }
    }

    #[test]
    fn refuses_odd_key_lengths() {
        assert_eq!(
            Aes::new(&[0; 10]).err().unwrap(),
            "java.security.InvalidKeyException: Invalid AES key length: 10 bytes"
        );
    }

    #[test]
    fn holds_back_the_last_block_on_failure() {
        let cipher = Aes::new(&[7; 16]).unwrap();
        let failure = decrypt_cbc_padded(&cipher, &[0; 16], &[1; 33]).unwrap_err();
        assert_eq!(failure.processed.len(), 16);
        let failure = decrypt_cbc_padded(&cipher, &[0; 16], &[1; 48]).unwrap_err();
        assert_eq!(failure.processed.len(), 32);
        assert_eq!(decrypt_cbc_padded(&cipher, &[0; 16], &[]), Ok(Vec::new()));
    }
}
