//! The postings highlighter's passages, their BM25-like scorer in Java
//! `float` arithmetic, and `DefaultPassageFormatter`.
//!
//! Ported from the Apache-licensed Lucene 4.7.2 sources the image's
//! `oak-lucene` 1.90.0 bundle carries:
//! `highlighter/…/postingshighlight/{Passage,PassageScorer,
//! DefaultPassageFormatter}.java`. QI §6.2.2 names the configuration Oak
//! uses: `new PassageScorer()` (`k1 = 1.2f`, `b = 0.75f`, `pivot = 87f`) and
//! `new DefaultPassageFormatter()` (`<b>`, `</b>`, ellipsis `"... "`, no
//! escaping).
//!
//! Every formula performs Java's operations on Java's operand types in
//! source order: an `int` operand of a `float` operation widens to `f32`
//! (round to nearest, as Java's `int`-to-`float` conversion), a `float`
//! operand of a `double` operation widens exactly, and `Math.log` is
//! [`java_log`], the correctly rounded logarithm the scoring tasks share.

use crate::index::lucene::search::scoring::similarity::java_log;

/// `PassageScorer`: scores a passage as a miniature document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PassageScorer {
    k1: f32,
    b: f32,
    pivot: f32,
}

impl Default for PassageScorer {
    /// `new PassageScorer()`: BM25's `k1 = 1.2f` and `b = 0.75f`, and
    /// `pivot = 87f`, "a typical average English sentence length".
    fn default() -> Self {
        Self {
            k1: 1.2,
            b: 0.75,
            pivot: 87.0,
        }
    }
}

impl PassageScorer {
    /// `weight(contentLength, totalTermFreq)`:
    /// `(k1 + 1) * (float) Math.log(1 + (numDocs + 0.5D) / (totalTermFreq + 0.5D))`
    /// with `float numDocs = 1 + contentLength / pivot`. The highlighter
    /// passes the term's frequency in the document as `totalTermFreq`.
    #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float widening")]
    pub(crate) fn weight(&self, content_length: i32, total_term_freq: i32) -> f32 {
        let num_docs = 1.0_f32 + content_length as f32 / self.pivot;
        let ratio = (f64::from(num_docs) + 0.5) / (f64::from(total_term_freq) + 0.5);
        (self.k1 + 1.0) * java_log(1.0 + ratio) as f32
    }

    /// `tf(freq, passageLen)`:
    /// `freq / (freq + k1 * ((1 - b) + b * (passageLen / pivot)))`.
    #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float widening")]
    pub(crate) fn tf(&self, freq: i32, passage_len: i32) -> f32 {
        let norm = self.k1 * ((1.0 - self.b) + self.b * (passage_len as f32 / self.pivot));
        freq as f32 / (freq as f32 + norm)
    }

    /// `norm(passageStart)`: `1 + 1 / (float) Math.log(pivot + passageStart)`.
    #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float widening")]
    pub(crate) fn norm(&self, passage_start: i32) -> f32 {
        1.0 + 1.0 / java_log(f64::from(self.pivot + passage_start as f32)) as f32
    }
}

/// `Passage`: a stretch of the content and the matches inside it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Passage {
    /// `startOffset`, `-1` until the passage is placed.
    pub(crate) start_offset: i32,
    /// `endOffset`, `-1` until the passage is placed.
    pub(crate) end_offset: i32,
    /// `score`; `NaN` for the unscored passages of an empty highlight.
    pub(crate) score: f32,
    /// `(matchStarts[i], matchEnds[i], matchTerms[i])`, in the order
    /// `addMatch` added them until [`Self::sort`] orders them.
    pub(crate) matches: Vec<PassageMatch>,
}

/// One match of a passage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PassageMatch {
    /// The match's start offset.
    pub(crate) start: i32,
    /// The match's end offset.
    pub(crate) end: i32,
    /// The query term it matched, as its bytes.
    pub(crate) term: Vec<u8>,
}

impl Default for Passage {
    fn default() -> Self {
        Self {
            start_offset: -1,
            end_offset: -1,
            score: 0.0,
            matches: Vec::new(),
        }
    }
}

impl Passage {
    /// `addMatch(startOffset, endOffset, term)`.
    pub(crate) fn add_match(&mut self, start: i32, end: i32, term: &[u8]) {
        self.matches.push(PassageMatch {
            start,
            end,
            term: term.to_vec(),
        });
    }

    /// `sort()`: the matches by start offset, with `InPlaceMergeSorter`,
    /// which is stable — equal starts keep the order they were added in.
    pub(crate) fn sort(&mut self) {
        self.matches.sort_by_key(|matched| matched.start);
    }

    /// `reset()`: unplaced, unscored and without matches.
    pub(crate) fn reset(&mut self) {
        self.start_offset = -1;
        self.end_offset = -1;
        self.score = 0.0;
        self.matches.clear();
    }
}

/// `DefaultPassageFormatter`'s tags and ellipsis as Oak uses them
/// (`new DefaultPassageFormatter()`: no escaping).
const PRE_TAG: &str = "<b>";
const POST_TAG: &str = "</b>";
const ELLIPSIS: &str = "... ";

/// `DefaultPassageFormatter.format(passages, content)` with Oak's
/// defaults, over the content's UTF-16 units: each passage's text, its
/// matches wrapped in `<b>`…`</b>` (an overlapping match continues the
/// previous one's tag), `"... "` before a passage that does not start
/// where the previous one ended, unescaped.
pub(crate) fn format(passages: &[Passage], content: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut pos = 0_i32;
    for passage in passages {
        // No ellipsis before the first passage or a connected one.
        if passage.start_offset > pos && pos > 0 {
            push_str(&mut out, ELLIPSIS);
        }
        pos = passage.start_offset;
        for matched in &passage.matches {
            let (start, end) = (matched.start, matched.end);
            // Terms may overlap.
            if start > pos {
                append(&mut out, content, pos, start);
            }
            if end > pos {
                push_str(&mut out, PRE_TAG);
                append(&mut out, content, pos.max(start), end);
                push_str(&mut out, POST_TAG);
                pos = end;
            }
        }
        // A term may span a sentence boundary.
        append(&mut out, content, pos, pos.max(passage.end_offset));
        pos = passage.end_offset;
    }
    out
}

/// `StringBuilder.append(content, start, end)`. The highlighter only
/// forms ranges inside the content.
fn append(out: &mut Vec<u16>, content: &[u16], start: i32, end: i32) {
    let start = usize::try_from(start).unwrap_or(0).min(content.len());
    let end = usize::try_from(end).unwrap_or(0).min(content.len());
    if start < end {
        out.extend_from_slice(&content[start..end]);
    }
}

fn push_str(out: &mut Vec<u16>, text: &str) {
    out.extend(text.encode_utf16());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn passage(start: i32, end: i32, matches: &[(i32, i32)]) -> Passage {
        let mut passage = Passage {
            start_offset: start,
            end_offset: end,
            ..Passage::default()
        };
        for &(from, to) in matches {
            passage.add_match(from, to, b"t");
        }
        passage
    }

    #[test]
    fn the_formatter_tags_matches_and_joins_passages_with_an_ellipsis() {
        let content = units("One fox. Two foxes here. The fox ran.");
        let passages = [passage(0, 9, &[(4, 7)]), passage(25, 37, &[(29, 32)])];
        assert_eq!(
            String::from_utf16(&format(&passages, &content)).unwrap(),
            "One <b>fox</b>. ... The <b>fox</b> ran."
        );
    }

    #[test]
    fn overlapping_matches_continue_the_previous_tag() {
        let content = units("abcdefgh");
        let passages = [passage(0, 8, &[(1, 4), (2, 6), (3, 5)])];
        assert_eq!(
            String::from_utf16(&format(&passages, &content)).unwrap(),
            "a<b>bcd</b><b>ef</b>gh"
        );
    }

    #[test]
    fn a_connected_passage_has_no_ellipsis() {
        let content = units("ab. cd. ef.");
        let passages = [passage(0, 4, &[(0, 2)]), passage(4, 8, &[(4, 6)])];
        assert_eq!(
            String::from_utf16(&format(&passages, &content)).unwrap(),
            "<b>ab</b>. <b>cd</b>. "
        );
    }

    #[test]
    fn sort_is_stable_by_start() {
        let mut passage = Passage::default();
        passage.add_match(5, 6, b"b");
        passage.add_match(1, 2, b"a");
        passage.add_match(5, 7, b"c");
        passage.sort();
        let terms: Vec<&[u8]> = passage.matches.iter().map(|m| m.term.as_slice()).collect();
        assert_eq!(terms, [&b"a"[..], b"b", b"c"]);
    }
}
