//! Character classes — `docs/analysis/java-regex.md` §3.4 and §6.2.
//!
//! A class parses into one predicate. Its quirks are all the JDK's and all
//! in the corpus: negation covers the intersections too, `]` first is a
//! literal, a right operand of `&&` runs to the closing `]`, an empty right
//! operand intersects with the most recent operand (or fails when that
//! operand went into the Latin-1 bitset), and there is no POSIX bracket
//! syntax.

use super::escape::{Context, Create, RangeEnd};
use super::{Escaped, Flags, Parser, ascii};
use crate::regex::RegexError;
use crate::regex::predicate::{Predicate, ascii_lower, ascii_upper};
use crate::regex::unicode::{to_lower_case, to_upper_case};

/// Whether the class consumes its closing `]` (a nested `[…]` does; the
/// right operand of `&&` leaves it for the enclosing class).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Close {
    Consume,
    Leave,
}

/// The Latin-1 bitset the JDK's `BitClass` accumulates.
#[derive(Clone, Copy, Debug, Default)]
struct Bits([u64; 4]);

impl Bits {
    fn insert(&mut self, point: u32) {
        self.0[(point / 64) as usize] |= 1 << (point % 64);
    }

    fn into_predicate(self) -> Predicate {
        Predicate::Latin1(self.0)
    }
}

/// The code points that bypass the bitset under `(?iu)` because their case
/// partners lie outside Latin-1 or are ASCII (§3.4).
const UNICODE_CASE_EXCEPTIONS: [u32; 10] =
    [0xFF, 0xB5, 0x49, 0x69, 0x53, 0x73, 0x4B, 0x6B, 0xC5, 0xE5];

/// Joins `addition` onto an optional accumulated predicate.
fn union(accumulated: Option<Predicate>, addition: Predicate) -> Predicate {
    match accumulated {
        Some(accumulated) => accumulated.union(addition),
        None => addition,
    }
}

impl Parser<'_> {
    /// `clazz`: the cursor is on the code point before the class body.
    pub(super) fn class(&mut self, close: Close) -> Result<Predicate, RegexError> {
        self.enter()?;
        let class = self.class_body(close);
        self.leave();
        class
    }

    fn class_body(&mut self, close: Close) -> Result<Predicate, RegexError> {
        let mut previous: Option<Predicate> = None;
        let mut current: Option<Predicate> = None;
        let mut bits = Bits::default();
        let mut has_bits = false;
        let mut point = self.next()?;
        let negate = point == ascii('^') && self.at(self.cursor - 1)? == ascii('[');
        if negate {
            point = self.next()?;
        }
        loop {
            if point == ascii('[') {
                let nested = self.class(Close::Consume)?;
                current = Some(nested.clone());
                previous = Some(union(previous, nested));
                point = self.peek()?;
                continue;
            }
            if point == ascii('&') {
                if self.next()? == ascii('&') {
                    point =
                        self.intersection(&mut previous, &mut current, &mut bits, &mut has_bits)?;
                    continue;
                }
                // A lone `&` is a literal.
                self.unread()?;
            } else if point == 0 && self.cursor >= self.length {
                return Err(self.error("Unclosed character class"));
            } else if point == ascii(']') && (previous.is_some() || has_bits) {
                if close == Close::Consume {
                    self.next()?;
                }
                let result = match (previous, has_bits) {
                    (None, _) => bits.into_predicate(),
                    (Some(previous), true) => previous.union(bits.into_predicate()),
                    (Some(previous), false) => previous,
                };
                return Ok(if negate { result.negate() } else { result });
            }
            match self.element(&mut bits)? {
                None => {
                    // The bits hold it: no predicate is the most recent operand.
                    has_bits = true;
                    current = None;
                }
                Some(element) => {
                    current = Some(element.clone());
                    previous = Some(union(previous, element));
                }
            }
            point = self.peek()?;
        }
    }

    /// `&&` and its right operand, with the cursor on the second `&`;
    /// returns the code point the class loop continues with.
    fn intersection(
        &mut self,
        previous: &mut Option<Predicate>,
        current: &mut Option<Predicate>,
        bits: &mut Bits,
        has_bits: &mut bool,
    ) -> Result<u32, RegexError> {
        let mut point = self.next()?;
        let mut right: Option<Predicate> = None;
        while point != ascii(']') && point != ascii('&') {
            let operand = if point == ascii('[') {
                self.class(Close::Consume)?
            } else {
                self.unread()?;
                self.class(Close::Leave)?
            };
            right = Some(union(right, operand));
            point = self.peek()?;
        }
        if *has_bits {
            // The bits are a union, which binds tighter than `&&`.
            let bit_predicate = bits.into_predicate();
            match previous.take() {
                None => {
                    *previous = Some(bit_predicate.clone());
                    *current = Some(bit_predicate);
                }
                Some(accumulated) => *previous = Some(accumulated.union(bit_predicate)),
            }
            *has_bits = false;
        }
        if let Some(right) = &right {
            *current = Some(right.clone());
        }
        match previous.take() {
            None => match right {
                None => return Err(self.error("Bad class syntax")),
                Some(right) => *previous = Some(right),
            },
            Some(accumulated) => match current {
                None => return Err(self.error("Bad intersection syntax")),
                Some(current) => *previous = Some(accumulated.intersection(current.clone())),
            },
        }
        Ok(point)
    }

    /// `range`: one class element; `None` when it went into the bitset.
    fn element(&mut self, bits: &mut Bits) -> Result<Option<Predicate>, RegexError> {
        let mut point = self.peek()?;
        if point == ascii('\\') {
            let letter = self.next_escaped()?;
            if letter == ascii('p') || letter == ascii('P') {
                return self.property_escape(letter).map(Some);
            }
            let range = if self.at(self.cursor + 1)? == ascii('-') {
                RangeEnd::Yes
            } else {
                RangeEnd::No
            };
            self.unread()?;
            match self.escape(Context::InClass, Create::Yes, range)? {
                Escaped::Point(literal) => point = literal,
                Escaped::Predicate(predicate) => return Ok(Some(predicate)),
                Escaped::Node(_) | Escaped::Meta => return Err(self.error("Unexpected character")),
            }
        } else {
            self.next()?;
        }
        if self.peek()? == ascii('-') {
            let end = self.at(self.cursor + 1)?;
            if end == ascii('[') {
                return Ok(self.bits_or_single(bits, point));
            }
            if end != ascii(']') {
                self.next()?;
                let last = self.peek()?;
                let last = if last == ascii('\\') {
                    match self.escape(Context::InClass, Create::No, RangeEnd::Yes)? {
                        Escaped::Point(literal) => Some(literal),
                        _ => None,
                    }
                } else {
                    self.next()?;
                    Some(last)
                };
                let Some(last) = last.filter(|last| *last >= point) else {
                    return Err(self.error("Illegal character range"));
                };
                return Ok(Some(self.range(point, last)));
            }
        }
        Ok(self.bits_or_single(bits, point))
    }

    /// A range predicate, case-expanded per the flags (§6.2).
    fn range(&self, first: u32, last: u32) -> Predicate {
        match (
            self.flags.has(Flags::CASE_INSENSITIVE),
            self.flags.has(Flags::UNICODE_CASE),
        ) {
            (false, _) => Predicate::Range { first, last },
            (true, false) => Predicate::AsciiCaselessRange { first, last },
            (true, true) => Predicate::UnicodeCaselessRange { first, last },
        }
    }

    /// `bitsOrSingle`: Latin-1 code points go into the bitset with their
    /// case partners; the rest become a single predicate.
    fn bits_or_single(&self, bits: &mut Bits, point: u32) -> Option<Predicate> {
        let caseless = self.flags.has(Flags::CASE_INSENSITIVE);
        let unicode_case = self.flags.has(Flags::UNICODE_CASE);
        if point >= 256 || caseless && unicode_case && UNICODE_CASE_EXCEPTIONS.contains(&point) {
            return Some(self.single(point));
        }
        if caseless {
            if point < 0x80 {
                bits.insert(ascii_upper(point));
                bits.insert(ascii_lower(point));
            } else if unicode_case {
                bits.insert(to_lower_case(point));
                bits.insert(to_upper_case(point));
            }
        }
        bits.insert(point);
        None
    }

    /// `family`: the property name after `\p` or `\P` (§3.5), with the
    /// cursor on the code point before the name or its `{`.
    pub(super) fn family(
        &mut self,
        single_letter: bool,
        complement: bool,
    ) -> Result<Predicate, RegexError> {
        self.next()?;
        let name: Vec<u32> = if single_letter {
            let letter = self.at(self.cursor)?;
            self.read()?;
            vec![letter]
        } else {
            let start = self.cursor;
            self.text[self.length] = ascii('}');
            let scanned = self.scan_to_close();
            self.text[self.length] = 0;
            scanned?;
            let end = self.cursor;
            if end > self.length {
                return Err(self.error("Unclosed character family"));
            }
            if start + 1 >= end {
                return Err(self.error("Empty character family"));
            }
            self.text[start..end - 1].to_vec()
        };
        let predicate = self.resolve_property(&name)?;
        if complement {
            // Java cannot tell whether a complement accepts supplementary
            // code points, so it scans by code point (§4.4).
            self.has_supplementary = true;
            return Ok(predicate.negate());
        }
        Ok(predicate)
    }

    /// Reads up to and past the next `}` (the sentinel guarantees one).
    fn scan_to_close(&mut self) -> Result<(), RegexError> {
        while self.read()? != ascii('}') {}
        Ok(())
    }
}
