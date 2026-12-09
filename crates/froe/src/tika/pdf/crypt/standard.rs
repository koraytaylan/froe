//! `StandardSecurityHandler.prepareForDecryption` with the password `""`:
//! the owner-password test, the user-password test, the file key
//! (algorithms 2, 2.A, 2.B, 3–7 of ISO 32000) and the `/Perms` check.

use crate::md5::md5;
use crate::sha256::Sha256;
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};

use super::aes::{Aes, decrypt_cbc_unpadded, decrypt_ecb_unpadded, encrypt_cbc_unpadded};
use super::encryption::{
    document_id_bytes, file_key, filter_name, get_int, get_string, is_encrypt_metadata,
    password_key, standard_crypt_filter_method,
};
use super::rc4::rc4;
use super::sha512::{sha384, sha512};
use super::{INVALID_PASSWORD, java_runtime};

/// `ENCRYPT_PADDING`, the 32 bytes a password is padded with.
const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

/// `AccessPermission.getOwnerAccessPermission().getPermissionBytes()`:
/// `~3` with every permission bit set.
const OWNER_PERMISSIONS: i32 = !3;

/// What `prepareForDecryption` leaves in the handler.
pub(super) struct Prepared {
    /// `encryptionKey`.
    pub(super) key: Vec<u8>,
    /// `getCurrentAccessPermission().getPermissionBytes()`.
    pub(super) permissions: i32,
    /// `isAES()`.
    pub(super) aes: bool,
    /// `isDecryptMetadata()`.
    pub(super) decrypt_metadata: bool,
    /// `streamFilterName` (set for `/V` 4 and above).
    pub(super) stream_filter: Option<String>,
    /// `stringFilterName` (set for `/V` 4 and above).
    pub(super) string_filter: Option<String>,
}

/// The encryption dictionary's values `prepareForDecryption` works with.
struct Parameters {
    /// `/P`.
    permissions: i32,
    /// `/R`.
    revision: i32,
    /// The key length in bytes.
    length: i32,
    /// The first `/ID` string's bytes.
    id: Vec<u8>,
    /// `/EncryptMetadata`.
    encrypt_metadata: bool,
    /// `/U`, copied to its revision's length.
    user: Option<Vec<u8>>,
    /// `/O`, copied to its revision's length.
    owner: Option<Vec<u8>>,
    /// `/UE` (revisions 5 and 6).
    user_encryption: Option<Vec<u8>>,
    /// `/OE` (revisions 5 and 6).
    owner_encryption: Option<Vec<u8>>,
}

/// `prepareForDecryption(encryption, documentIDArray, "")`.
pub(super) fn prepare(
    encrypt: &Dictionary,
    objects: &Objects,
    document_id: Option<&[Object]>,
) -> PdfResult<Prepared> {
    let version = get_int(encrypt, objects, "V", 0)?;
    let (stream_filter, string_filter) = if version >= 4 {
        (
            Some(filter_name(encrypt, objects, "StmF")?),
            Some(filter_name(encrypt, objects, "StrF")?),
        )
    } else {
        (None, None)
    };
    let decrypt_metadata = is_encrypt_metadata(encrypt, objects)?;
    let permissions = get_int(encrypt, objects, "P", 0)?;
    let revision = get_int(encrypt, objects, "R", 0)?;
    let mut length = if version == 1 {
        5
    } else {
        get_int(encrypt, objects, "Length", 40)? / 8
    };
    let mut aes = false;
    if version == 4 || version == 5 {
        let method = standard_crypt_filter_method(encrypt, objects)?;
        for (name, bytes) in [("AESV2", 16), ("AESV3", 32)] {
            if method.as_deref() == Some(name) {
                length = bytes;
                aes = true;
                if encrypt.contains("Length") {
                    // PDFBOX-5345: a shorter /Length wins.
                    length = length.min(get_int(encrypt, objects, "Length", 40)? / 8);
                }
            }
        }
    }
    let id = document_id_bytes(document_id, objects)?;
    let user = password_key(encrypt, objects, "U", revision)?;
    let owner = password_key(encrypt, objects, "O", revision)?;
    let (user_encryption, owner_encryption) = if revision == 5 || revision == 6 {
        (
            file_key(encrypt, objects, "UE")?,
            file_key(encrypt, objects, "OE")?,
        )
    } else {
        (None, None)
    };
    let parameters = Parameters {
        permissions,
        revision,
        length,
        id,
        encrypt_metadata: decrypt_metadata,
        user,
        owner,
        user_encryption,
        owner_encryption,
    };
    let (key, permissions) = file_encryption_key(&parameters)?;
    if revision == 5 || revision == 6 {
        validate_permissions(encrypt, objects, &key)?;
    }
    Ok(Prepared {
        key,
        permissions,
        aes,
        decrypt_metadata,
        stream_filter,
        string_filter,
    })
}

/// The password tests and `computeEncryptedKey` (with PDFBOX-5955's
/// padding of a short revision-4 key): the key and the permissions.
fn file_encryption_key(parameters: &Parameters) -> PdfResult<(Vec<u8>, i32)> {
    let revision = parameters.revision;
    let (password, permissions, is_owner) = if is_owner_password(parameters)? {
        let password = if revision == 5 || revision == 6 {
            Vec::new()
        } else {
            user_password(
                &[],
                parameters.owner.as_deref(),
                revision,
                parameters.length,
            )?
        };
        (password, OWNER_PERMISSIONS, true)
    } else if is_user_password(&[], parameters)? {
        (Vec::new(), parameters.permissions, false)
    } else {
        return Err(PdfError::Io(INVALID_PASSWORD.to_owned()));
    };
    let mut key = if revision == 5 || revision == 6 {
        encrypted_key_revision_56(&password, is_owner, parameters)?
    } else {
        encrypted_key_revision_234(&password, parameters.owner.as_deref(), parameters)?
    };
    if revision == 4 && key.len() < 16 {
        key.resize(16, 0);
    }
    Ok((key, permissions))
}

/// `isOwnerPassword("")`.
fn is_owner_password(parameters: &Parameters) -> PdfResult<bool> {
    let revision = parameters.revision;
    if revision == 5 || revision == 6 {
        let owner = parameters
            .owner
            .as_deref()
            .ok_or_else(|| java_runtime("NullPointerException"))?;
        if owner.len() < 40 {
            return Err(PdfError::Io("Owner password is too short".to_owned()));
        }
        let hash = if revision == 5 {
            sha256(&[
                &[],
                &owner[32..40],
                &adjust_user_key(parameters.user.as_deref())?,
            ])
        } else {
            hash_2a(&[], &owner[32..40], parameters.user.as_deref())?
        };
        return Ok(hash == owner[..32]);
    }
    let user = user_password(
        &[],
        parameters.owner.as_deref(),
        revision,
        parameters.length,
    )?;
    is_user_password(&user, parameters)
}

/// `getUserPassword(ownerPassword, owner, revision, length)`: the user
/// password the owner password unlocks from `/O`.
fn user_password(
    owner_password: &[u8],
    owner: Option<&[u8]>,
    revision: i32,
    length: i32,
) -> PdfResult<Vec<u8>> {
    let key = rc4_key(owner_password, revision, length)?;
    match revision {
        2 => {
            if key.is_empty() {
                return Err(java_runtime("IllegalArgumentException"));
            }
            rc4(
                &key,
                owner.ok_or_else(|| java_runtime("NullPointerException"))?,
            )
        }
        3 | 4 => {
            let mut result = owner
                .ok_or_else(|| java_runtime("NullPointerException"))?
                .to_vec();
            for round in (0..20u8).rev() {
                let iteration_key: Vec<u8> = key.iter().map(|byte| byte ^ round).collect();
                result = rc4(&iteration_key, &result)?;
            }
            Ok(result)
        }
        _ => Ok(Vec::new()),
    }
}

/// `computeRC4key`: steps (a)–(d) of algorithm 3.
fn rc4_key(owner_password: &[u8], revision: i32, length: i32) -> PdfResult<Vec<u8>> {
    let mut digest = md5(&truncate_or_pad(owner_password));
    if revision == 3 || revision == 4 {
        for _ in 0..50 {
            digest = md5(digest_prefix(&digest, length)?);
        }
    }
    take_prefix(&digest, length)
}

/// `md.update(digest, 0, length)`: the JDK rejects a length beyond the
/// buffer (`IllegalArgumentException`) and a negative one
/// (`ArrayIndexOutOfBoundsException`).
fn digest_prefix(digest: &[u8; 16], length: i32) -> PdfResult<&[u8]> {
    if length > 16 {
        return Err(java_runtime("IllegalArgumentException"));
    }
    let length =
        usize::try_from(length).map_err(|_| java_runtime("ArrayIndexOutOfBoundsException"))?;
    Ok(&digest[..length])
}

/// `new byte[length]` and `System.arraycopy(digest, 0, result, 0, length)`.
fn take_prefix(digest: &[u8; 16], length: i32) -> PdfResult<Vec<u8>> {
    let length = usize::try_from(length).map_err(|_| java_runtime("NegativeArraySizeException"))?;
    if length > digest.len() {
        return Err(java_runtime("ArrayIndexOutOfBoundsException"));
    }
    Ok(digest[..length].to_vec())
}

/// `truncateOrPad`: the password's first 32 bytes, then the padding.
fn truncate_or_pad(password: &[u8]) -> [u8; 32] {
    let mut padded = PADDING;
    let count = password.len().min(32);
    padded[..count].copy_from_slice(&password[..count]);
    padded[count..].copy_from_slice(&PADDING[..32 - count]);
    padded
}

/// `isUserPassword(password, …)` for the dictionary's revision.
fn is_user_password(password: &[u8], parameters: &Parameters) -> PdfResult<bool> {
    match parameters.revision {
        2..=4 => {
            let computed = user_password_value(password, parameters)?;
            if parameters.revision == 2 {
                return Ok(parameters.user.as_deref() == Some(&computed[..]));
            }
            let user = parameters
                .user
                .as_deref()
                .ok_or_else(|| java_runtime("NullPointerException"))?;
            Ok(copy16(user) == copy16(&computed))
        }
        5 | 6 => {
            let password = truncate_127(password);
            let user = parameters
                .user
                .as_deref()
                .ok_or_else(|| java_runtime("NullPointerException"))?;
            if user.len() < 40 {
                return Err(java_runtime("ArrayIndexOutOfBoundsException"));
            }
            let hash = if parameters.revision == 5 {
                sha256(&[password, &user[32..40]])
            } else {
                hash_2a(password, &user[32..40], None)?
            };
            Ok(hash == user[..32])
        }
        other => Err(PdfError::Io(format!("Unknown Encryption Revision {other}"))),
    }
}

/// `Arrays.copyOf(bytes, 16)`.
fn copy16(bytes: &[u8]) -> [u8; 16] {
    let mut copy = [0u8; 16];
    let count = bytes.len().min(16);
    copy[..count].copy_from_slice(&bytes[..count]);
    copy
}

/// `computeUserPassword`: the `/U` value `password` yields (algorithms 4
/// and 5).
fn user_password_value(password: &[u8], parameters: &Parameters) -> PdfResult<Vec<u8>> {
    let key = encrypted_key_revision_234(password, parameters.owner.as_deref(), parameters)?;
    if parameters.revision == 2 {
        return rc4(&key, &PADDING);
    }
    let mut result = md5(&[&PADDING[..], &parameters.id].concat()).to_vec();
    for round in 0..20u8 {
        let iteration_key: Vec<u8> = key.iter().map(|byte| byte ^ round).collect();
        result = rc4(&iteration_key, &result)?;
    }
    let mut value = result[..16].to_vec();
    value.extend_from_slice(&PADDING[..16]);
    Ok(value)
}

/// `computeEncryptedKeyRev234` (algorithm 2).
fn encrypted_key_revision_234(
    password: &[u8],
    owner: Option<&[u8]>,
    parameters: &Parameters,
) -> PdfResult<Vec<u8>> {
    let owner = owner.ok_or_else(|| java_runtime("NullPointerException"))?;
    let mut input = truncate_or_pad(password).to_vec();
    input.extend_from_slice(owner);
    input.extend_from_slice(&parameters.permissions.to_le_bytes());
    input.extend_from_slice(&parameters.id);
    if parameters.revision == 4 && !parameters.encrypt_metadata {
        input.extend_from_slice(&[0xff; 4]);
    }
    let mut digest = md5(&input);
    if parameters.revision == 3 || parameters.revision == 4 {
        for _ in 0..50 {
            digest = md5(digest_prefix(&digest, parameters.length)?);
        }
    }
    take_prefix(&digest, parameters.length)
}

/// `computeEncryptedKeyRev56`: the file key unwrapped from `/OE` or `/UE`.
fn encrypted_key_revision_56(
    password: &[u8],
    is_owner: bool,
    parameters: &Parameters,
) -> PdfResult<Vec<u8>> {
    let missing = || java_runtime("NullPointerException");
    let (hash, wrapped) = if is_owner {
        let wrapped = parameters
            .owner_encryption
            .as_deref()
            .ok_or_else(|| PdfError::Io("/Encrypt/OE entry is missing".to_owned()))?;
        let owner = parameters.owner.as_deref().ok_or_else(missing)?;
        let salt = &owner[40..48];
        let hash = if parameters.revision == 5 {
            sha256(&[
                password,
                salt,
                &adjust_user_key(parameters.user.as_deref())?,
            ])
        } else {
            hash_2a(password, salt, parameters.user.as_deref())?
        };
        (hash, wrapped)
    } else {
        let wrapped = parameters
            .user_encryption
            .as_deref()
            .ok_or_else(|| PdfError::Io("/Encrypt/UE entry is missing".to_owned()))?;
        let user = parameters.user.as_deref().ok_or_else(missing)?;
        let salt = &user[40..48];
        let hash = if parameters.revision == 5 {
            sha256(&[password, salt])
        } else {
            hash_2a(password, salt, None)?
        };
        (hash, wrapped)
    };
    let cipher = Aes::new(&hash).map_err(PdfError::Io)?;
    decrypt_cbc_unpadded(&cipher, &[0; 16], wrapped)
        .map_err(|message| PdfError::Io(message.to_owned()))
}

/// `validatePerms` (algorithm 13): only its exceptions matter, the
/// mismatches are warnings.
fn validate_permissions(encrypt: &Dictionary, objects: &Objects, key: &[u8]) -> PdfResult<()> {
    let cipher = Aes::new(key).map_err(PdfError::Io)?;
    let Some(permissions) = get_string(encrypt, objects, "Perms")? else {
        // Cipher.doFinal(null).
        return Err(java_runtime("IllegalArgumentException"));
    };
    let decrypted = decrypt_ecb_unpadded(&cipher, &permissions)
        .map_err(|message| PdfError::Io(message.to_owned()))?;
    if decrypted.len() < 12 {
        return Err(java_runtime("ArrayIndexOutOfBoundsException"));
    }
    Ok(())
}

/// `adjustUserKey(u)`: empty for null, an `IOException` below 48 bytes,
/// the first 48 otherwise.
fn adjust_user_key(user: Option<&[u8]>) -> PdfResult<Vec<u8>> {
    match user {
        None => Ok(Vec::new()),
        Some(user) if user.len() < 48 => Err(PdfError::Io("Bad U length".to_owned())),
        Some(user) => Ok(user[..48].to_vec()),
    }
}

/// `truncate127`.
fn truncate_127(password: &[u8]) -> &[u8] {
    &password[..password.len().min(127)]
}

/// SHA-256 of the parts in order.
fn sha256(parts: &[&[u8]]) -> Vec<u8> {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part);
    }
    digest.finish().to_vec()
}

/// `computeHash2A` (algorithm 2.A's hash).
fn hash_2a(password: &[u8], salt: &[u8], user: Option<&[u8]>) -> PdfResult<Vec<u8>> {
    let user_key = adjust_user_key(user)?;
    let password = truncate_127(password);
    let input = [password, salt, &user_key].concat();
    Ok(hash_2b(&input, password, &user_key))
}

/// `computeHash2B` (ISO 32000-2 algorithm 2.B).
fn hash_2b(input: &[u8], password: &[u8], user_key: &[u8]) -> Vec<u8> {
    let user_key: &[u8] = if user_key.len() >= 48 {
        &user_key[..48]
    } else {
        &[]
    };
    let mut hash = sha256(&[input]);
    let mut round = 0i32;
    let mut last = 0i32;
    while round < 64 || last > round - 32 {
        let mut repeated = Vec::with_capacity(64 * (password.len() + hash.len() + user_key.len()));
        for _ in 0..64 {
            repeated.extend_from_slice(password);
            repeated.extend_from_slice(&hash);
            repeated.extend_from_slice(user_key);
        }
        let cipher = Aes::new(&hash[..16]).unwrap_or_else(|_| unreachable!("16-byte key"));
        let encrypted = encrypt_cbc_unpadded(&cipher, &hash[16..32], &repeated);
        let remainder = encrypted[..16]
            .iter()
            .map(|byte| u32::from(*byte))
            .sum::<u32>()
            % 3;
        hash = match remainder {
            0 => sha256(&[&encrypted]),
            1 => sha384(&encrypted),
            _ => sha512(&encrypted),
        };
        last = i32::from(encrypted[encrypted.len() - 1]);
        round += 1;
    }
    hash.truncate(32);
    hash
}
