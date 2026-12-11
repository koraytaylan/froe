//! The pattern text as the parser reads it: code points, with `\Q…\E`
//! quoting already applied to the whole pattern (spec §3.1).
//!
//! The quoted text is rewritten in place: an ASCII letter or digit, or
//! any non-ASCII code point, stays one position, marked so that no escape
//! reads it as syntax; every other (ASCII) quoted character becomes `\`
//! and itself, two positions. A digit that opens a quote becomes the
//! hexadecimal escape `\x3N`, four positions, so that no escape before
//! the quote can read it (probe family `fu-quote`).
//! Error indices count positions in this rewritten text, which is why they
//! drift from the original after a quote (probe family `quote-err`).
//!
//! Written clean-room; no JDK or prior-port source consulted.

/// One position of the parse text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Element {
    pub(super) point: u32,
    /// A code point quoted by `\Q…\E` as itself: a literal that no
    /// escape or flag group reads as syntax.
    pub(super) quoted: bool,
    /// A supplementary code point written as itself (not by an escape);
    /// it makes a lookbehind before it count code points (spec §6.6).
    pub(super) raw_supplementary: bool,
}

/// The parse text of a pattern's code points.
pub(super) fn prepare(points: &[u32]) -> Vec<Element> {
    let mut elements = Vec::with_capacity(points.len());
    let mut at = 0;
    while at < points.len() {
        let point = points[at];
        if point != u32::from('\\') || at + 1 >= points.len() {
            elements.push(plain(point));
            at += 1;
            continue;
        }
        let escaped = points[at + 1];
        if escaped != u32::from('Q') {
            elements.push(plain(point));
            elements.push(plain(escaped));
            at += 2;
            continue;
        }
        at += 2;
        let opening = at;
        while at < points.len() {
            if points[at] == u32::from('\\') && points.get(at + 1) == Some(&u32::from('E')) {
                at += 2;
                break;
            }
            let quoted = points[at];
            if at == opening && char::from_u32(quoted).is_some_and(|digit| digit.is_ascii_digit()) {
                for part in ['\\', 'x', '3'] {
                    elements.push(plain(u32::from(part)));
                }
                elements.push(plain(quoted));
            } else if quoted >= 0x80
                || char::from_u32(quoted).is_some_and(|letter| letter.is_ascii_alphanumeric())
            {
                elements.push(Element {
                    quoted: true,
                    ..plain(quoted)
                });
            } else {
                elements.push(plain(u32::from('\\')));
                elements.push(plain(quoted));
            }
            at += 1;
        }
    }
    elements
}

fn plain(point: u32) -> Element {
    Element {
        point,
        quoted: false,
        raw_supplementary: point >= 0x1_0000,
    }
}
