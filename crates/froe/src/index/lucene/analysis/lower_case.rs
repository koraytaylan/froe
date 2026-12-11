//! The lower-case filter.
//!
//! `docs/analysis/lucene-oak-analysis.md` §3, from
//! `analysis/core/LowerCaseFilter.java` over
//! `analysis/util/CharacterUtils.java`.
//!
//! The filter rewrites each term **per code point** through
//! `Character.toLowerCase(int)` — the running JVM's own table, which
//! [`super::unicode::to_lower_case`] carries as a fixture enumerated from
//! the pinned image. It changes no offset and no position, and it maps one
//! code point to one: the lower case of `İ` is `i` here, not `i` plus a
//! combining dot. An unpaired surrogate is a code point of its own to
//! `CharacterUtils.codePointAt`, has no lower case, and stays as it is.

use super::Staged;
use super::language::words::lower_case_code_points;

/// Lower-cases every term in place.
pub(super) fn filter(mut stream: Staged) -> Staged {
    for staged in &mut stream.tokens {
        staged.token.term = lower_case_code_points(&staged.token.term);
    }
    stream
}
