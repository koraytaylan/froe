//! The content ID of an authorizable (`write-user-management.md` §2.4):
//! `AuthorizableBaseProvider.getContentID(id)` is
//! `UUID.nameUUIDFromBytes(id.toLowerCase().getBytes(UTF_8))` — an RFC 4122
//! version 3 UUID without a namespace: the MD5 of the bytes with the
//! version and variant bits set, rendered `8-4-4-4-12` in lower case.
//!
//! Every authorizable's `jcr:uuid` is this value, and a member is stored
//! by it, so IDs are unique case-insensitively.
//!
//! `String.toLowerCase()` is Java's full Unicode lower-casing in the JVM's
//! default locale, taken as non-Turkish (§2.4); Rust's `str::to_lowercase`
//! applies the same Unicode `SpecialCasing` rules that apply without a
//! locale — `İ` becomes `i̇`, a final sigma `ς` — which are the ones Java
//! applies for such a locale.

use crate::md5::md5;
use crate::sha256::lower_hex;

/// The `jcr:uuid` of the authorizable `id`.
#[must_use]
pub(crate) fn content_identifier(id: &str) -> String {
    let mut bytes = md5(id.to_lowercase().as_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = lower_hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::content_identifier;

    /// The interoperability start store's values (§2.4, STORE).
    #[test]
    fn matches_the_identifiers_oak_stored() {
        assert_eq!(
            content_identifier("slingshot1"),
            "290a7bea-d266-3e74-8089-43386cbeebf6"
        );
        assert_eq!(
            content_identifier("interop-group"),
            "185f6bef-cb05-38da-9e40-471411aa758b"
        );
    }

    #[test]
    fn identifiers_are_case_insensitive() {
        assert_eq!(content_identifier("Bob"), content_identifier("bob"));
        assert_eq!(
            content_identifier("admin"),
            "21232f29-7a57-35a7-8389-4a0e4a801fc3"
        );
    }

    #[test]
    fn a_dotted_capital_i_lowers_to_i_and_a_combining_dot() {
        assert_eq!(
            content_identifier("\u{130}d"),
            "0d7098b2-f53d-3bce-b0e0-fd9131bad8a2"
        );
    }
}
