//! The character categories of `java.net.URI` (its Javadoc, "Character
//! categories", over RFC 2396 §2 and Appendix A with RFC 2732's brackets),
//! as predicates over one UTF-16 code unit.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §2.2. Probe corpus:
//! `tests/fixtures/clean-room/wp12-java-net/` (`uri-sweep-*`). Written
//! clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::character::is_space_char;

/// An ASCII letter.
pub(crate) fn is_alpha(unit: u16) -> bool {
    matches!(unit, 0x41..=0x5A | 0x61..=0x7A)
}

/// An ASCII digit.
pub(crate) fn is_digit(unit: u16) -> bool {
    matches!(unit, 0x30..=0x39)
}

/// An ASCII letter or digit.
pub(crate) fn is_alphanum(unit: u16) -> bool {
    is_alpha(unit) || is_digit(unit)
}

/// An ASCII hexadecimal digit, either case.
pub(crate) fn is_hex(unit: u16) -> bool {
    is_digit(unit) || matches!(unit, 0x41..=0x46 | 0x61..=0x66)
}

/// Whether `unit` is one of the ASCII characters of `set`.
fn among(unit: u16, set: &str) -> bool {
    u8::try_from(unit).is_ok_and(|byte| set.as_bytes().contains(&byte))
}

/// RFC 2396 `mark`.
fn is_mark(unit: u16) -> bool {
    among(unit, "-_.!~*'()")
}

/// RFC 2396 `unreserved`.
pub(crate) fn is_unreserved(unit: u16) -> bool {
    is_alphanum(unit) || is_mark(unit)
}

/// RFC 2396 `reserved`, with RFC 2732's `[` and `]`.
fn is_reserved(unit: u16) -> bool {
    among(unit, ";/?:@&=+$,[]")
}

/// The Javadoc's "other": a non-ASCII unit that is neither a space
/// (`Character.isSpaceChar`) nor an ISO control. A surrogate unit, paired
/// or not, is "other".
pub(crate) fn is_other(unit: u16) -> bool {
    unit > 0x7F && !matches!(unit, 0x80..=0x9F) && !is_space_char(u32::from(unit))
}

/// What one component allows, beyond the escapes and "other" characters
/// that every class but [`Class::Scheme`] and [`Class::Scope`] admits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    /// `uric`: the opaque part, the query and the fragment.
    Uric,
    /// The path: `pchar`, `;` and `/`.
    Path,
    /// `userinfo`.
    UserInfo,
    /// `reg_name`.
    Registry,
    /// The characters an authority may hold at all: the registry's and
    /// the server's (`[`, `]`), with `%` as a plain character.
    Authority,
    /// The characters after the scheme's first letter.
    Scheme,
    /// An IPv6 scope identifier.
    Scope,
}

impl Class {
    /// Whether an escape (`%` and two hex digits) belongs to the class.
    pub(crate) fn takes_escapes(self) -> bool {
        matches!(
            self,
            Self::Uric | Self::Path | Self::UserInfo | Self::Registry
        )
    }

    /// Whether `unit`, other than an escape's `%`, belongs to the class.
    pub(crate) fn contains(self, unit: u16) -> bool {
        match self {
            Self::Uric => is_reserved(unit) || is_unreserved(unit) || is_other(unit),
            Self::Path => is_unreserved(unit) || among(unit, ":@&=+$,;/") || is_other(unit),
            Self::UserInfo => is_unreserved(unit) || among(unit, ";:&=+$,") || is_other(unit),
            Self::Registry => is_unreserved(unit) || among(unit, "$,;:@&=+") || is_other(unit),
            Self::Authority => is_unreserved(unit) || among(unit, "$,;:@&=+[]%") || is_other(unit),
            Self::Scheme => is_alphanum(unit) || among(unit, "+-."),
            Self::Scope => is_alphanum(unit) || among(unit, "._"),
        }
    }
}
