//! Unicode NFC, as `java.text.Normalizer` computes it, for `(?c)`: the
//! shared Unicode 15.0 normaliser, [`crate::java::unicode::normalizer`],
//! which the clean-room WP1 probes check against the pinned JDK on every
//! code point and a seeded string corpus.

use crate::java::unicode::normalizer::{Form, normalize_code_points};

/// The NFC form of `points`.
pub(super) fn nfc(points: &[u32]) -> Vec<u32> {
    normalize_code_points(points, Form::Nfc)
}
