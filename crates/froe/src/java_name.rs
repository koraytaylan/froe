//! Node names Java holds and a Rust string cannot: UTF-16 with a lone
//! surrogate.
//!
//! Oak cuts a few names by UTF-16 code unit — `UserProvider.getFolderPath`
//! drops the unit after the authorizable root, `getVersionHistoryPath`
//! takes the identifier's first three pairs of units — and a cut inside a
//! supplementary character leaves a lone surrogate in a node name. No check
//! rejects it (`Namespaces.isValidLocalName` skips surrogates,
//! `MemoryNodeBuilder.checkValidName` only rejects an empty name or `/`),
//! so the session holds the node under that Java string. What becomes of
//! it is decided where the name meets a Java sink:
//!
//! * the segment writer stores the key with `String.getBytes(UTF_8)`, which
//!   encodes a lone surrogate as `?` (0x3F) — [`stored_form`];
//! * a map record stores the entry under `MapRecord.getHash` of the Java
//!   string, `String.hashCode` over its units, and orders a leaf by
//!   `String.compareTo` over the units —
//!   [`crate::hashing::map_entry_hash`] and
//!   [`crate::hashing::compare_utf16_strings`] read the units of such a
//!   name;
//! * everything that reads the written state back — every commit hook, and
//!   every later lookup — sees the decoded key, `?` in place of the
//!   surrogate, while a map lookup hashes the name it is given: neither the
//!   cut name nor its stored form finds an entry of a many-child map again.
//!
//! froe keeps such a name in its edit tree as a *Java-only name*: a string
//! starting with U+0001, which no parsed path and no name Oak commits can
//! contain (`validate_item_name` and `isValidLocalName` reject C0 control
//! characters), followed by a kind and the name's UTF-16 units in hex. Two
//! kinds exist: a *live* name, which the session still finds by its Java
//! string, and a *stale* one, written under a hash its decoded key no
//! longer matches (after a root flush), which nothing finds by name.

use std::borrow::Cow;
use std::fmt::Write as _;

/// The first character of a Java-only name.
const MARK: char = '\u{1}';
/// The kind of a live Java-only name.
const LIVE: char = 'J';
/// The kind of a stale Java-only name.
const STALE: char = 'S';

/// A Java-only name, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JavaName {
    /// The name's UTF-16 code units.
    pub(crate) units: Vec<u16>,
    /// Whether the name is stale: written under the hash of `units`, found
    /// by no name.
    pub(crate) stale: bool,
}

/// The tree name of the Java string `units`: the string itself when it is
/// valid UTF-16, a live Java-only name otherwise.
pub(crate) fn name_of_units(units: &[u16]) -> String {
    match String::from_utf16(units) {
        Ok(text) => text,
        Err(_) => encode(LIVE, None, units),
    }
}

/// The stale Java-only name of `units`, `sequence` telling apart two stale
/// entries of one Java string.
pub(crate) fn stale_name(units: &[u16], sequence: u32) -> String {
    encode(STALE, Some(sequence), units)
}

fn encode(kind: char, sequence: Option<u32>, units: &[u16]) -> String {
    let mut name = String::with_capacity(3 + units.len() * 4);
    name.push(MARK);
    name.push(kind);
    // Writing into a `String` cannot fail.
    if let Some(sequence) = sequence {
        let _ = write!(name, "{sequence:x}.");
    }
    for unit in units {
        let _ = write!(name, "{unit:04x}");
    }
    name
}

/// The Java-only name `name` decodes to; `None` for an ordinary name.
pub(crate) fn decode(name: &str) -> Option<JavaName> {
    let rest = name.strip_prefix(MARK)?;
    let mut characters = rest.chars();
    let stale = match characters.next()? {
        LIVE => false,
        STALE => true,
        _ => return None,
    };
    let mut hex = characters.as_str();
    if stale {
        let (_, units) = hex.split_once('.')?;
        hex = units;
    }
    if hex.len() % 4 != 0 || !hex.is_ascii() {
        return None;
    }
    let units = (0..hex.len())
        .step_by(4)
        .map(|start| u16::from_str_radix(&hex[start..start + 4], 16).ok())
        .collect::<Option<Vec<u16>>>()?;
    Some(JavaName { units, stale })
}

/// Whether `name` is a Java-only name.
pub(crate) fn is_java_only(name: &str) -> bool {
    decode(name).is_some()
}

/// `new String(units).getBytes(UTF_8)` decoded again: each lone surrogate
/// becomes `?`.
pub(crate) fn units_stored_form(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|character| character.unwrap_or('?'))
        .collect()
}

/// The key the segment writer stores for the tree name `name`, as every
/// reader decodes it.
pub(crate) fn stored_form(name: &str) -> Cow<'_, str> {
    match decode(name) {
        Some(java) => Cow::Owned(units_stored_form(&java.units)),
        None => Cow::Borrowed(name),
    }
}

/// The UTF-16 code units of the Java string the tree name `name` stands
/// for.
pub(crate) fn java_units(name: &str) -> Vec<u16> {
    match decode(name) {
        Some(java) => java.units,
        None => name.encode_utf16().collect(),
    }
}

/// `text` with every Java-only name in it shown in its stored form, as a
/// Java message carrying the name reads once encoded as UTF-8.
pub(crate) fn scrub(text: &str) -> Cow<'_, str> {
    if !text.contains(MARK) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(MARK) {
        out.push_str(&rest[..start]);
        let candidate = &rest[start..];
        let end = candidate
            .char_indices()
            .skip(1)
            .find(|(_, character)| !character.is_ascii_alphanumeric() && *character != '.')
            .map_or(candidate.len(), |(index, _)| index);
        match decode(&candidate[..end]) {
            Some(java) => out.push_str(&units_stored_form(&java.units)),
            None => out.push_str(&candidate[..end]),
        }
        rest = &candidate[end..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::{
        decode, is_java_only, java_units, name_of_units, scrub, stale_name, stored_form,
        units_stored_form,
    };

    /// `"\uDE00abc"`: the low half of U+1F600 left by a cut, then `abc`.
    const CUT: [u16; 4] = [0xDE00, 0x61, 0x62, 0x63];

    #[test]
    fn a_valid_java_string_is_its_own_name() {
        assert_eq!(
            name_of_units(&"x\u{1F600}".encode_utf16().collect::<Vec<_>>()),
            "x\u{1F600}"
        );
        assert!(!is_java_only("?abc"));
    }

    #[test]
    fn a_lone_surrogate_makes_a_java_only_name() {
        let name = name_of_units(&CUT);
        assert!(is_java_only(&name));
        assert_eq!(java_units(&name), CUT);
        assert!(!decode(&name).unwrap().stale);
        // The image: `"\uDE00abc".getBytes(UTF_8)` is [63, 97, 98, 99].
        assert_eq!(stored_form(&name), "?abc");
        assert_eq!(units_stored_form(&[0x61, 0xD83D]), "a?");
        let stale = stale_name(&CUT, 7);
        assert!(decode(&stale).unwrap().stale);
        assert_ne!(stale, stale_name(&CUT, 8));
        assert_eq!(stored_form(&stale), "?abc");
    }

    #[test]
    fn messages_show_the_stored_form() {
        let name = name_of_units(&CUT);
        let path = format!("/home/users/{name}/x");
        assert_eq!(scrub(&path), "/home/users/?abc/x");
        assert_eq!(scrub("/home/users/a"), "/home/users/a");
    }
}
