//! The collator's decomposition modes (`Collator.setDecomposition`) and the
//! normalization facts its tables and rule pre-normalization read, all over
//! the shared Unicode 15.0 normaliser [`crate::java::unicode::normalizer`].
//!
//! Spec: `docs/clean-room/spec-java-normalizer.md` §1–§2 and
//! `docs/clean-room/spec-java-collator.md` §4 (decomposition modes, IDENTICAL
//! keys). Written clean-room; no JDK or prior-port source consulted.
//!
//! `NO_DECOMPOSITION` leaves the text as it is, `CANONICAL_DECOMPOSITION` is
//! NFD and `FULL_DECOMPOSITION` is NFKD; Hangul syllables decompose
//! algorithmically in both, and unpaired surrogates pass through.

use std::sync::OnceLock;

use crate::java::unicode::normalizer::{self, Form};
use crate::java::unicode::{code_points, to_utf16};

pub(crate) use crate::java::unicode::normalizer::{canonical_decomposition, combining_class};

/// `Collator.NO_DECOMPOSITION`, `CANONICAL_DECOMPOSITION` or
/// `FULL_DECOMPOSITION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decomposition {
    /// No normalization.
    None,
    /// NFD.
    Canonical,
    /// NFKD.
    Full,
}

impl Decomposition {
    const fn form(self) -> Option<Form> {
        match self {
            Self::None => None,
            Self::Canonical => Some(Form::Nfd),
            Self::Full => Some(Form::Nfkd),
        }
    }
}

/// The code points of `source` after the mode's normalization (an
/// unpaired surrogate is its own value).
pub(crate) fn normalized_code_points(source: &[u16], decomposition: Decomposition) -> Vec<u32> {
    let points = code_points(source);
    match decomposition.form() {
        Some(form) => normalizer::normalize_code_points(&points, form),
        None => points,
    }
}

/// `source` after the mode's normalization, as UTF-16.
pub(crate) fn normalize(source: &[u16], decomposition: Decomposition) -> Vec<u16> {
    match decomposition.form() {
        Some(form) => normalizer::normalize_utf16(source, form),
        None => source.to_vec(),
    }
}

/// Every code point with a canonical decomposition, Hangul syllables
/// excepted, with its NFD as UTF-16; ascending by code point.
pub(crate) fn composed_characters() -> &'static [(u32, Vec<u16>)] {
    static COMPOSED: OnceLock<Vec<(u32, Vec<u16>)>> = OnceLock::new();
    COMPOSED.get_or_init(|| {
        normalizer::canonically_decomposable()
            .iter()
            .map(|&point| {
                let decomposition =
                    canonical_decomposition(point).expect("a decomposable code point");
                (point, to_utf16(&decomposition))
            })
            .collect()
    })
}
