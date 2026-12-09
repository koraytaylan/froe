//! Password hashing (`write-user-management.md` §2.6):
//! `PasswordUtil.buildPasswordHash` under the image's configuration —
//! SHA-256, 1000 iterations, an 8-byte salt from a secure random source.
//!
//! ```text
//! salt   = 8 random bytes as 16 lower-case hex digits
//! bytes  = UTF-8 of salt + password; 1000 times: bytes = SHA-256(bytes)
//! value  = "{SHA-256}" + salt + "-1000-" + lower-case hex of bytes
//! ```
//!
//! A `passwordHash` the batch carries is stored verbatim; its shape was
//! checked when the batch was parsed.

use crate::sha256::{Sha256, lower_hex};
use crate::writer::content_edit::model::{ContentPath, Password};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::{GeneratedKind, SessionValues};

/// `passwordHashIterations`.
const ITERATIONS: usize = 1000;

/// `passwordSaltSize`, in bytes.
const SALT_BYTES: usize = 8;

/// The `rep:password` value for `password` on the user at `path`: a fresh
/// salt, recorded among the generated values, for a plaintext password;
/// the given hash otherwise.
pub(super) fn stored_password(
    password: &Password,
    values: &mut SessionValues,
    path: &ContentPath,
) -> EditResult<String> {
    match password {
        Password::Hash(hash) => Ok(hash.clone()),
        Password::Plain(plain) => {
            let mut salt = [0u8; SALT_BYTES];
            crate::writer::identifier_generator::random_bytes(&mut salt)?;
            let salt = lower_hex(&salt);
            values.generated(path, super::PASSWORD, GeneratedKind::Salt, &salt);
            Ok(build_password_hash(plain, &salt))
        }
    }
}

/// `PasswordUtil.generateHash(password, "SHA-256", salt, 1000)`.
#[must_use]
pub(crate) fn build_password_hash(password: &str, salt: &str) -> String {
    let mut bytes = format!("{salt}{password}").into_bytes();
    for _ in 0..ITERATIONS {
        let mut digest = Sha256::new();
        digest.update(&bytes);
        bytes = digest.finish().to_vec();
    }
    format!("{{SHA-256}}{salt}-{ITERATIONS}-{}", lower_hex(&bytes))
}

#[cfg(test)]
mod tests {
    use super::build_password_hash;
    use crate::writer::content_edit::model::is_configured_password_hash;

    /// The stored hash of `slingshot1` in the interoperability start store
    /// (§2.6, STORE: `{SHA-256}f9b9efb34cf72c90-1000-8d69f629…455c`),
    /// recomputed.
    #[test]
    fn reproduces_the_hash_oak_stored() {
        let hash = build_password_hash("slingshot1", "f9b9efb34cf72c90");
        assert_eq!(
            hash,
            "{SHA-256}f9b9efb34cf72c90-1000-\
             8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c"
        );
        assert!(hash.starts_with("{SHA-256}f9b9efb34cf72c90-1000-8d69f629"));
        assert!(hash.ends_with("455c"));
        assert_eq!(hash.len(), 95);
        assert!(is_configured_password_hash(&hash));
    }
}
