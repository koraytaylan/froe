//! `CJKWidthFilter` and `CJKBigramFilter`.
//!
//! The width filter folds full-width ASCII and half-width katakana in
//! place. The bigram filter is the one stateful, buffering filter of the
//! group: it gathers the code points of adjacent CJK tokens and emits
//! overlapping bigrams (and, on request, unigrams) in their place. It is
//! evaluated here as Lucene pulls it — one `incrementToken` at a time over
//! the input — so each emitted term's `stop` is the source's end state at
//! the moment Lucene would emit it, after whatever it had read ahead.
//!
//! Lucene compares token types by **identity** against the standard
//! tokenizer's constants. Every type a tokenizer of the image sets is a
//! string literal, interned, so identity is equality here.

use std::vec;

use super::super::words::push_code_point;
use super::super::{JavaException, LanguageFilter, StreamEnd, Term, TermStream};
use crate::index::lucene::analysis::code_point_at;

/// `CJKWidthFilter.KANA_NORM`: the full-width forms of U+FF65..=U+FF9F.
#[rustfmt::skip]
const KANA_NORM: [u16; 59] = [
    0x30fb, 0x30f2, 0x30a1, 0x30a3, 0x30a5, 0x30a7, 0x30a9, 0x30e3, 0x30e5,
    0x30e7, 0x30c3, 0x30fc, 0x30a2, 0x30a4, 0x30a6, 0x30a8, 0x30aa, 0x30ab,
    0x30ad, 0x30af, 0x30b1, 0x30b3, 0x30b5, 0x30b7, 0x30b9, 0x30bb, 0x30bd,
    0x30bf, 0x30c1, 0x30c4, 0x30c6, 0x30c8, 0x30ca, 0x30cb, 0x30cc, 0x30cd,
    0x30ce, 0x30cf, 0x30d2, 0x30d5, 0x30d8, 0x30db, 0x30de, 0x30df, 0x30e0,
    0x30e1, 0x30e2, 0x30e4, 0x30e6, 0x30e8, 0x30e9, 0x30ea, 0x30eb, 0x30ec,
    0x30ed, 0x30ef, 0x30f3, 0x3099, 0x309a,
];

/// `KANA_COMBINE_VOICED`: what a voiced mark adds to U+30A6..=U+30FD.
#[rustfmt::skip]
const KANA_COMBINE_VOICED: [u16; 88] = [
    78, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1,
    0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 1,
    0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 8, 8, 8, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
];

/// `KANA_COMBINE_HALF_VOICED`: what a semi-voiced mark adds.
#[rustfmt::skip]
const KANA_COMBINE_HALF_VOICED: [u16; 88] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 2, 0, 0, 2,
    0, 0, 2, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// `CJKWidthFilter`: full-width ASCII variants to ASCII, half-width
/// katakana to full width, and a half-width (semi-)voiced mark folded into
/// the katakana before it where that kana has a voiced form.
pub(crate) fn fold_width(term: &mut Vec<u16>) {
    let len = term.len();
    let mut write = 0;
    for read in 0..len {
        let unit = term[read];
        if (0xff01..=0xff5e).contains(&unit) {
            term[write] = unit - 0xfee0;
            write += 1;
        } else if (0xff65..=0xff9f).contains(&unit) {
            if (unit == 0xff9e || unit == 0xff9f) && write > 0 && combine(term, write, unit) {
                continue;
            }
            term[write] = KANA_NORM[usize::from(unit - 0xff65)];
            write += 1;
        } else {
            term[write] = unit;
            write += 1;
        }
    }
    term.truncate(write);
}

/// `CJKWidthFilter.combine`: adds the mark to the unit before it, and says
/// whether that changed anything.
fn combine(term: &mut [u16], at: usize, mark: u16) -> bool {
    let previous = term[at - 1];
    if !(0x30a6..=0x30fd).contains(&previous) {
        return false;
    }
    let table = if mark == 0xff9f {
        &KANA_COMBINE_HALF_VOICED
    } else {
        &KANA_COMBINE_VOICED
    };
    term[at - 1] = previous + table[usize::from(previous - 0x30a6)];
    term[at - 1] != previous
}

/// Which scripts the bigram filter forms n-grams from: the Java filter's
/// `flags`, which the factory sets from `han`, `hiragana`, `katakana` and
/// `hangul`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scripts(u8);

impl Scripts {
    /// No script at all: every token passes through.
    pub(crate) const NONE: Self = Self(0);
    /// `HAN`: `<IDEOGRAPHIC>` tokens.
    pub(crate) const HAN: Self = Self(1);
    /// `HIRAGANA`: `<HIRAGANA>` tokens.
    pub(crate) const HIRAGANA: Self = Self(2);
    /// `KATAKANA`: `<KATAKANA>` tokens.
    pub(crate) const KATAKANA: Self = Self(4);
    /// `HANGUL`: `<HANGUL>` tokens.
    pub(crate) const HANGUL: Self = Self(8);
    /// All four, the filter's default.
    #[cfg(test)]
    pub(crate) const ALL: Self = Self(15);

    /// These scripts and another.
    #[must_use]
    pub(crate) const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    fn includes(self, token_type: &str) -> bool {
        match token_type {
            "<IDEOGRAPHIC>" => self.has(Self::HAN),
            "<HIRAGANA>" => self.has(Self::HIRAGANA),
            "<KATAKANA>" => self.has(Self::KATAKANA),
            "<HANGUL>" => self.has(Self::HANGUL),
            _ => false,
        }
    }
}

/// Whether unigrams accompany the bigrams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unigrams {
    /// `outputUnigrams`: every code point as well, bigrams stacked on them.
    Always,
    /// Only a CJK character with no CJK neighbour becomes a unigram.
    LoneOnly,
}

/// `CJKBigramFilter(input, flags, outputUnigrams)`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CjkBigramFilter {
    scripts: Scripts,
    unigrams: Unigrams,
}

impl CjkBigramFilter {
    /// The filter over these scripts.
    pub(crate) fn new(scripts: Scripts, unigrams: Unigrams) -> Self {
        Self { scripts, unigrams }
    }
}

impl LanguageFilter for CjkBigramFilter {
    fn filter(&self, input: TermStream) -> TermStream {
        let end = input.end;
        let mut pull = Pull::new(*self, input);
        let mut terms = Vec::new();
        while let Some(term) = pull.increment_token() {
            terms.push(term);
        }
        TermStream {
            terms,
            end,
            failure: pull.thrown,
        }
    }
}

/// One buffered code point and its offsets.
#[derive(Clone, Copy)]
struct Buffered {
    point: u32,
    start: u32,
    end: u32,
}

/// The filter's state over one stream, as `reset()` leaves it.
struct Pull {
    filter: CjkBigramFilter,
    input: vec::IntoIter<Term>,
    input_end: StreamEnd,
    /// What the pull past the input's last token throws, if it throws.
    input_failure: Option<JavaException>,
    /// Set once that pull has thrown: whatever is buffered is lost.
    thrown: Option<JavaException>,
    /// Where the source stands: the stop of the last token pulled, or its
    /// end state once it has returned `false`.
    source: StreamEnd,
    exhausted: bool,
    /// `loneState`: a token peeked at and put back.
    lone: Option<Term>,
    buffer: Vec<Buffered>,
    index: usize,
    last_end_offset: u32,
    /// `ngramState`: whether the next output is the bigram.
    bigram_next: bool,
}

impl Pull {
    fn new(filter: CjkBigramFilter, input: TermStream) -> Self {
        Self {
            filter,
            input: input.terms.into_iter(),
            input_end: input.end,
            input_failure: input.failure,
            thrown: None,
            source: StreamEnd::default(),
            exhausted: false,
            lone: None,
            buffer: Vec::new(),
            index: 0,
            last_end_offset: 0,
            bigram_next: false,
        }
    }

    /// `incrementToken`.
    fn increment_token(&mut self) -> Option<Term> {
        loop {
            if self.has_buffered_bigram() {
                return Some(self.next_from_buffer());
            }
            let Some(term) = self.do_next() else {
                if self.thrown.is_some() {
                    return None;
                }
                // Nothing left to read: a last lone code point, or the end.
                return self.has_buffered_unigram().then(|| self.flush_unigram());
            };
            if !self.filter.scripts.includes(&term.token_type) {
                if self.has_buffered_unigram() {
                    self.lone = Some(term);
                    return Some(self.flush_unigram());
                }
                return Some(term);
            }
            if term.start_offset != self.last_end_offset {
                // Not adjacent to what is buffered: a lone unigram goes out
                // first and the token is revisited; otherwise start over.
                if self.has_buffered_unigram() {
                    self.lone = Some(term);
                    return Some(self.flush_unigram());
                }
                self.index = 0;
                self.buffer.clear();
            }
            self.refill(&term);
        }
    }

    /// Case 1: two or more code points remain, so a bigram is ready — and
    /// with unigrams, the unigram before it, rewinding to revisit.
    fn next_from_buffer(&mut self) -> Term {
        if self.filter.unigrams == Unigrams::LoneOnly {
            return self.flush_bigram();
        }
        let term = if self.bigram_next {
            self.flush_bigram()
        } else {
            let term = self.flush_unigram();
            self.index -= 1;
            term
        };
        self.bigram_next = !self.bigram_next;
        term
    }

    /// `doNext`: the put-back token, or the next one from the input.
    fn do_next(&mut self) -> Option<Term> {
        if let Some(term) = self.lone.take() {
            return Some(term);
        }
        if self.exhausted {
            return None;
        }
        if let Some(term) = self.input.next() {
            self.source = term.stop;
            Some(term)
        } else {
            self.exhausted = true;
            self.source = self.input_end;
            self.thrown = self.input_failure.take();
            None
        }
    }

    /// `refill`: the token's code points join the buffer, each with its own
    /// offsets when the token's offsets span exactly its text, or the
    /// token's offsets when they do not (a char filter or synonym moved
    /// them).
    fn refill(&mut self, term: &Term) {
        if self.buffer.len() > 64 {
            // Only the last code point can still matter.
            let last = self.buffer.len() - 1;
            self.buffer.drain(..last);
            self.index -= last;
        }
        self.last_end_offset = term.end_offset;
        let exact =
            i64::from(term.end_offset) - i64::from(term.start_offset) == term.term.len() as i64;
        let mut start = term.start_offset;
        let mut at = 0;
        while at < term.term.len() {
            let (point, width) = code_point_at(&term.term, at);
            let buffered = if exact {
                let end = start + width as u32;
                let buffered = Buffered { point, start, end };
                start = end;
                buffered
            } else {
                Buffered {
                    point,
                    start: term.start_offset,
                    end: term.end_offset,
                }
            };
            self.buffer.push(buffered);
            at += width;
        }
    }

    /// A fresh token as `clearAttributes()` leaves one, then filled in.
    fn emit(&self, points: &[Buffered], token_type: &str) -> Term {
        let mut text = Vec::with_capacity(4);
        for buffered in points {
            push_code_point(&mut text, buffered.point);
        }
        let mut term = Term::new("", points[0].start, points[points.len() - 1].end);
        term.term = text;
        token_type.clone_into(&mut term.token_type);
        term.stop = self.source;
        term
    }

    /// `flushBigram`.
    fn flush_bigram(&mut self) -> Term {
        let mut term = self.emit(&self.buffer[self.index..self.index + 2], "<DOUBLE>");
        if self.filter.unigrams == Unigrams::Always {
            term.position_increment = 0;
            term.position_length = 2;
        }
        self.index += 1;
        term
    }

    /// `flushUnigram`.
    fn flush_unigram(&mut self) -> Term {
        let term = self.emit(&self.buffer[self.index..=self.index], "<SINGLE>");
        self.index += 1;
        term
    }

    fn has_buffered_bigram(&self) -> bool {
        self.buffer.len() > self.index + 1
    }

    fn has_buffered_unigram(&self) -> bool {
        match self.filter.unigrams {
            Unigrams::Always => self.buffer.len() == self.index + 1,
            Unigrams::LoneOnly => self.buffer.len() == 1 && self.index == 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CjkBigramFilter, Scripts, Unigrams, fold_width};
    use crate::index::lucene::analysis::language::{LanguageFilter, StreamEnd, Term, TermStream};

    fn ideographic(text: &str, start: u32) -> Term {
        let mut term = Term::new(text, start, start + text.encode_utf16().count() as u32);
        term.token_type = String::from("<IDEOGRAPHIC>");
        term
    }

    #[test]
    fn width_folds_full_width_ascii_and_voices_kana() {
        let mut term: Vec<u16> = "\u{ff21}\u{ff76}\u{ff9e}".encode_utf16().collect();
        fold_width(&mut term);
        assert_eq!(String::from_utf16_lossy(&term), "A\u{30ac}");
    }

    #[test]
    fn fold_width_100k_chars_completes_linearly() {
        let mut term: Vec<u16> = "\u{ff76}\u{ff9e}".repeat(50_000).encode_utf16().collect();
        let started = std::time::Instant::now();
        fold_width(&mut term);
        let elapsed = started.elapsed();
        assert_eq!(String::from_utf16_lossy(&term), "\u{30ac}".repeat(50_000));
        assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
    }

    #[test]
    fn adjacent_ideographs_become_overlapping_bigrams() {
        let stream = TermStream {
            terms: vec![
                ideographic("一", 0),
                ideographic("二", 1),
                ideographic("三", 2),
            ],
            end: StreamEnd {
                position_increment: 0,
                offset: 3,
            },
            failure: None,
        };
        let produced = CjkBigramFilter::new(Scripts::ALL, Unigrams::LoneOnly).filter(stream);
        let texts: Vec<String> = produced.terms.iter().map(Term::text).collect();
        assert_eq!(texts, ["一二", "二三"]);
        // The bigram is ready once the second ideograph is read.
        assert_eq!(produced.terms[0].stop.offset, 2);
    }
}
