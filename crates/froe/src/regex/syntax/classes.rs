//! Character classes `[…]` (spec §3.3): unions, nested classes, `&&`
//! intersections, ranges, negation, and the case folding of members.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::RegexError;
use super::super::charset::{CharSet, Fold, has_wide_case_partner};
use super::escapes::ClassEscape;
use super::parser::Parser;

/// The members read so far in one class (or one sub-sequence of an `&&`
/// operand), as Java's class parser keeps them (spec §3.3; probe families
/// `fu-class2`, `cls`).
///
/// Lone code points below U+0100 collect in `bits`, apart from every other
/// member. `bits` is never emptied: an `&&` folds it into `prev` and lowers
/// `has_bits`, and a lone code point read after that raises it again, so
/// the whole collection rejoins the class at its end (`[a&&[b]&]` is `a`
/// and `&`).
#[derive(Default)]
struct Operand {
    /// The members other than `bits`, and every `&&` result.
    prev: Option<CharSet>,
    /// Every lone code point below U+0100 read so far.
    bits: Option<CharSet>,
    /// Whether one was read since the last `&&`.
    has_bits: bool,
    /// The last member that was not such a code point, or the last right
    /// operand; a lone code point clears it. An empty right operand
    /// intersects with it.
    curr: Option<CharSet>,
    /// Whether any member reads a whole code point.
    wide: bool,
}

/// Adds `set` to the union in `slot`.
fn join(slot: &mut Option<CharSet>, set: CharSet) {
    *slot = Some(match slot.take() {
        None => set,
        Some(CharSet::Union(mut members)) => {
            members.push(set);
            CharSet::Union(members)
        }
        Some(previous) => CharSet::Union(vec![previous, set]),
    });
}

impl Operand {
    /// A nested class or any member that is not a lone low code point.
    fn add_node(&mut self, set: CharSet, wide: bool) {
        self.wide |= wide;
        self.curr = Some(set.clone());
        join(&mut self.prev, set);
    }

    fn add_bits(&mut self, set: CharSet, wide: bool) {
        self.wide |= wide;
        self.has_bits = true;
        self.curr = None;
        join(&mut self.bits, set);
    }

    /// The set the members make at the class's `]`.
    fn finish(self) -> Option<CharSet> {
        let mut result = self.prev;
        if self.has_bits
            && let Some(bits) = self.bits
        {
            join(&mut result, bits);
        }
        result
    }
}

/// How a member reads: a lone code point (which may start a range), or a
/// set.
enum Member {
    Point(u32),
    Set(CharSet, bool),
}

impl Parser<'_> {
    /// A class after its `[`: the set and whether it reads a whole code
    /// point.
    pub(super) fn class(&mut self) -> Result<(CharSet, bool), RegexError> {
        self.enter()?;
        let negated = self.peek_is('^');
        if negated {
            self.at += 1;
        }
        let operand = self.class_members(true)?;
        self.nesting -= 1;
        let wide = operand.wide;
        let Some(set) = operand.finish() else {
            return Err(self.error("Unclosed character class"));
        };
        if negated {
            return Ok((CharSet::Complement(Box::new(set)), true));
        }
        Ok((set, wide))
    }

    /// Members up to the class's `]`, which is consumed when `closes`.
    fn class_members(&mut self, closes: bool) -> Result<Operand, RegexError> {
        let start_nesting = self.nesting;
        let result = self.class_members_inner(closes);
        self.nesting = start_nesting;
        result
    }

    fn class_members_inner(&mut self, closes: bool) -> Result<Operand, RegexError> {
        let mut operand = Operand::default();
        let mut first = true;
        loop {
            let Some(element) = self.peek() else {
                return Err(self.error("Unclosed character class"));
            };
            let point = if element.quoted {
                u32::MAX
            } else {
                element.point
            };
            match char::from_u32(point).unwrap_or('\0') {
                '[' => {
                    self.at += 1;
                    let (set, wide) = self.class()?;
                    operand.add_node(set, wide);
                }
                '&' if self.next_is_ampersand() => {
                    self.enter()?;
                    self.at += 2;
                    self.intersection(&mut operand)?;
                }
                ']' if !(closes && first) => {
                    if closes {
                        self.at += 1;
                    }
                    return Ok(operand);
                }
                _ => {
                    let (set, wide) = self.member()?;
                    if is_bits(&set) {
                        operand.add_bits(set, wide);
                    } else {
                        operand.add_node(set, wide);
                    }
                }
            }
            first = false;
        }
    }

    fn next_is_ampersand(&self) -> bool {
        self.text
            .get(self.at + 1)
            .is_some_and(|element| !element.quoted && element.point == u32::from('&'))
    }

    /// `&&` and its right operand. The operand is a run of nested classes,
    /// up to the class's `]` or the next `&`; any other member there starts
    /// a sub-sequence that runs to the `]` (`[ab&&[a]c&&[c]]` is
    /// `[ab]` meeting `[a]` joined with `[c&&[c]]`). A single `&` that ends
    /// the run is then read as a member (probe family `cls`).
    fn intersection(&mut self, operand: &mut Operand) -> Result<(), RegexError> {
        let mut right = None;
        while let Some(element) = self.peek() {
            if !element.quoted
                && (element.point == u32::from(']') || element.point == u32::from('&'))
            {
                break;
            }
            let (set, wide) = if !element.quoted && element.point == u32::from('[') {
                self.at += 1;
                self.class()?
            } else {
                let sub = self.class_members(false)?;
                let wide = sub.wide;
                let Some(set) = sub.finish() else { continue };
                (set, wide)
            };
            operand.wide |= wide;
            join(&mut right, set);
        }
        if self.peek().is_none() {
            return Err(self.error("Unclosed character class"));
        }
        let had_bits = operand.has_bits;
        let had_prev = operand.prev.is_some();
        if operand.has_bits {
            if let Some(bits) = operand.bits.clone() {
                join(&mut operand.prev, bits);
            }
            operand.has_bits = false;
        }
        if right.is_some() {
            operand.curr.clone_from(&right);
        }
        let Some(left) = operand.prev.take() else {
            let Some(right) = right else {
                return Err(self.error("Bad class syntax"));
            };
            operand.prev = Some(right);
            return Ok(());
        };
        operand.prev = Some(match operand.curr.clone() {
            Some(curr) => CharSet::Intersection(Box::new(left), Box::new(curr)),
            None if had_bits && had_prev => return Err(self.error("Bad intersection syntax")),
            None => left,
        });
        Ok(())
    }

    /// One member: a code point or a range, or an escape's set.
    fn member(&mut self) -> Result<(CharSet, bool), RegexError> {
        let fold = self.flags.fold();
        let start = match self.member_start()? {
            Member::Set(set, wide) => return Ok((set, wide)),
            Member::Point(point) => point,
        };
        if self.peek_is('-') {
            let after = self.text.get(self.at + 1).copied();
            let literal_dash = after.is_some_and(|element| {
                !element.quoted
                    && (element.point == u32::from('[') || element.point == u32::from(']'))
            });
            if !literal_dash {
                self.at += 1;
                let end = self.range_end()?;
                if end < start {
                    return Err(self.error("Illegal character range"));
                }
                let wide = end >= 0xD800 || fold == Fold::Unicode;
                return Ok((CharSet::Range(start, end, fold), wide));
            }
        }
        Ok(single(start, fold))
    }

    fn member_start(&mut self) -> Result<Member, RegexError> {
        let element = self.peek().unwrap_or(super::source::Element {
            point: 0,
            quoted: false,
            raw_supplementary: false,
        });
        self.at += 1;
        if element.quoted || element.point != u32::from('\\') {
            return Ok(Member::Point(element.point));
        }
        if self.starts_vertical_tab_range() {
            // `\v` before `-` is U+000B, as it is closing a range, even
            // when the `-` is then a member itself (`[\v-a]`, `[\v-]`,
            // `[\v-[b]]`; probe families `class` and `esc`).
            self.at += 1;
            return Ok(Member::Point(0x0B));
        }
        Ok(match self.class_escape()? {
            ClassEscape::Point(point) => Member::Point(point),
            ClassEscape::Set(set, wide) => Member::Set(set, wide),
        })
    }

    /// Whether the cursor, after a `\`, is on `v-` (at the end of the
    /// pattern that is an unfinished range: probe family `esc`).
    fn starts_vertical_tab_range(&self) -> bool {
        let unquoted = |index: usize, wanted: char| {
            self.text
                .get(index)
                .is_some_and(|element| !element.quoted && element.point == u32::from(wanted))
        };
        unquoted(self.at, 'v') && unquoted(self.at + 1, '-')
    }

    fn range_end(&mut self) -> Result<u32, RegexError> {
        let Some(element) = self.peek() else {
            self.at += 1;
            return Err(self.error("Illegal character range"));
        };
        self.at += 1;
        if !element.quoted && element.point == u32::from('\\') {
            return self.range_end_escape();
        }
        Ok(element.point)
    }
}

/// Whether a member collects with the lone code points below U+0100 (see
/// `Operand`). Under `iu` a code point that matches one at or above U+0100
/// counts as another member (probe family `iub`: `k`, `s`, `ÿ`, `µ`).
fn is_bits(set: &CharSet) -> bool {
    match *set {
        CharSet::Single(point, fold) => {
            point < 0x100 && (fold != Fold::Unicode || !has_wide_case_partner(point))
        }
        _ => false,
    }
}

/// A single member under the fold in force: under `i` alone only ASCII
/// letters gain their other case (spec §8).
fn single(point: u32, fold: Fold) -> (CharSet, bool) {
    let wide = point >= 0xD800 || fold == Fold::Unicode;
    (CharSet::Single(point, fold), wide)
}
