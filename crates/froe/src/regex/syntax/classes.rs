//! Character classes `[…]` (spec §3.3): unions, nested classes, `&&`
//! intersections, ranges, negation, and the case folding of members.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::RegexError;
use super::super::charset::{CharSet, Fold};
use super::escapes::ClassEscape;
use super::parser::Parser;

/// The members read so far in one class (or one `&&` operand).
#[derive(Default)]
struct Operand {
    /// Their union.
    union: Option<CharSet>,
    /// The most recent nested class or other non-Latin-1-point member,
    /// when it was the last thing read: an empty `&&` operand intersects
    /// with it.
    last_nested: Option<CharSet>,
    /// Whether such a member was read at all.
    any_nested: bool,
    /// Whether any member reads a whole code point.
    wide: bool,
}

impl Operand {
    fn add(&mut self, set: CharSet, wide: bool) {
        self.wide |= wide;
        self.union = Some(match self.union.take() {
            None => set,
            Some(CharSet::Union(mut members)) => {
                members.push(set);
                CharSet::Union(members)
            }
            Some(previous) => CharSet::Union(vec![previous, set]),
        });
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
        let Some(set) = operand.union else {
            return Err(self.error("Unclosed character class"));
        };
        if negated {
            return Ok((CharSet::Complement(Box::new(set)), true));
        }
        Ok((set, operand.wide))
    }

    /// Members up to the class's `]`, which is consumed when `closes`.
    fn class_members(&mut self, closes: bool) -> Result<Operand, RegexError> {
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
                    operand.add(set.clone(), wide);
                    operand.last_nested = Some(set);
                    operand.any_nested = true;
                }
                '&' if self.next_is_ampersand() => {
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
                    // A lone code point below U+0100 is kept apart from
                    // every other member (ranges, escapes' sets, higher
                    // code points), which an empty `&&` operand treats
                    // like a nested class (probe family `fu-class2`).
                    // Under `iu` every lone code point is such a member
                    // (full fuzz probe: `(?iU)[^Kx-zs&&&]` compiles).
                    if matches!(set, CharSet::Single(point, fold) if point < 0x100 && fold != Fold::Unicode)
                    {
                        operand.last_nested = None;
                    } else {
                        operand.last_nested = Some(set.clone());
                        operand.any_nested = true;
                    }
                    operand.add(set, wide);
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

    /// `&&` and its right operand, which runs to the class's `]`.
    fn intersection(&mut self, operand: &mut Operand) -> Result<(), RegexError> {
        // A third `&` leaves the right operand empty; it then starts the
        // next member (`[a&&&b]` is `a`, `&` and `b`; probe family `class`).
        let right = if self.peek_is('&') {
            Operand::default()
        } else {
            self.class_members(false)?
        };
        let wide = operand.wide || right.wide;
        let left = operand.union.take();
        let mut last = None;
        operand.union = match (left, right.union) {
            (Some(left), Some(right)) => {
                Some(CharSet::Intersection(Box::new(left), Box::new(right)))
            }
            (None, Some(right)) => Some(right),
            (Some(left), None) => match operand.last_nested.take() {
                Some(nested) => {
                    // A further empty operand meets the same member again
                    // (`[^\sA-Z&&&&]` compiles; fuzz probe).
                    last = Some(nested.clone());
                    Some(CharSet::Intersection(Box::new(left), Box::new(nested)))
                }
                None if operand.any_nested => return Err(self.error("Bad intersection syntax")),
                None => Some(left),
            },
            (None, None) => return Err(self.error("Bad class syntax")),
        };
        operand.wide = wide;
        operand.last_nested = last;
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
            // `\v` opening a range is U+000B, as it is closing one
            // (`[\v-a]`; probe family `class`).
            self.at += 1;
            return Ok(Member::Point(0x0B));
        }
        Ok(match self.class_escape()? {
            ClassEscape::Point(point) => Member::Point(point),
            ClassEscape::Set(set, wide) => Member::Set(set, wide),
        })
    }

    /// Whether the cursor, after a `\`, is on `v-` followed by a range end.
    fn starts_vertical_tab_range(&self) -> bool {
        let unquoted = |index: usize, wanted: char| {
            self.text
                .get(index)
                .is_some_and(|element| !element.quoted && element.point == u32::from(wanted))
        };
        unquoted(self.at, 'v')
            && unquoted(self.at + 1, '-')
            && self.at + 2 < self.text.len()
            && !unquoted(self.at + 2, '[')
            && !unquoted(self.at + 2, ']')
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

/// A single member under the fold in force: under `i` alone only ASCII
/// letters gain their other case (spec §8).
fn single(point: u32, fold: Fold) -> (CharSet, bool) {
    let wide = point >= 0xD800 || fold == Fold::Unicode;
    (CharSet::Single(point, fold), wide)
}
