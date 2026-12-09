//! `org.tartarus.snowball.SnowballProgram` as Lucene 4.7.2 ships it: the
//! buffer, the five registers and the primitives over them.
//!
//! The registers are Java `int`s and the buffer Java `char`s. The buffer
//! is kept exactly `limit` units long — `replace_s` in Java moves the tail
//! inside a larger array, which is the same splice — and nothing beyond
//! `limit` is ever read: every primitive bounds itself by `limit` or
//! `limit_backward` first.

use super::ast::{Among, Direction};

/// Where a primitive would have thrown in Java.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// `slice_check`'s `IllegalArgumentException`.
    Slice { bra: i32, ket: i32, limit: i32 },
    /// An index outside the buffer, where Java would throw
    /// `ArrayIndexOutOfBoundsException`.
    Bounds,
}

/// One stemmer instance's state. Lucene keeps one per filter and reuses
/// it for every term, so the fields survive from one term to the next.
#[derive(Clone, Debug, Default)]
pub(super) struct Machine {
    pub(super) current: Vec<u16>,
    pub(super) cursor: i32,
    pub(super) limit: i32,
    pub(super) limit_backward: i32,
    pub(super) bra: i32,
    pub(super) ket: i32,
    /// The `I_` and `B_` fields.
    pub(super) scalars: Vec<i32>,
    /// The `S_` fields.
    pub(super) texts: Vec<Vec<u16>>,
}

impl Machine {
    /// A fresh instance of a class with these fields.
    pub(super) fn new(scalar_fields: usize, text_fields: usize) -> Self {
        Self {
            scalars: vec![0; scalar_fields],
            texts: vec![Vec::new(); text_fields],
            ..Self::default()
        }
    }

    /// `setCurrent(char[], int)`.
    pub(super) fn set_current(&mut self, text: &[u16]) {
        self.current = text.to_vec();
        self.cursor = 0;
        self.limit = to_int(text.len());
        self.limit_backward = 0;
        self.bra = 0;
        self.ket = self.limit;
    }

    /// The unit at an index the caller has bounded.
    fn at(&self, index: i32) -> Result<u16, Fault> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.current.get(index))
            .copied()
            .ok_or(Fault::Bounds)
    }

    /// `in_grouping`, `out_grouping` and their `_b` forms.
    pub(super) fn grouping(
        &mut self,
        direction: Direction,
        inside: bool,
        bits: &[u16],
        min: i32,
        max: i32,
    ) -> Result<bool, Fault> {
        let (exhausted, index, step) = match direction {
            Direction::Forward => (self.cursor >= self.limit, self.cursor, 1),
            Direction::Backward => (self.cursor <= self.limit_backward, self.cursor - 1, -1),
        };
        if exhausted {
            return Ok(false);
        }
        let unit = i32::from(self.at(index)?);
        let member = if unit > max || unit < min {
            false
        } else {
            let offset = (unit - min) as usize;
            bits.get(offset >> 3).ok_or(Fault::Bounds)? & (1 << (offset & 7)) != 0
        };
        if member != inside {
            return Ok(false);
        }
        self.cursor += step;
        Ok(true)
    }

    /// `eq_s` and `eq_s_b`.
    pub(super) fn equals(&mut self, direction: Direction, text: &[u16]) -> Result<bool, Fault> {
        let size = to_int(text.len());
        let start = match direction {
            Direction::Forward if self.limit - self.cursor >= size => self.cursor,
            Direction::Backward if self.cursor - self.limit_backward >= size => self.cursor - size,
            _ => return Ok(false),
        };
        for (offset, &unit) in text.iter().enumerate() {
            if self.at(start + to_int(offset))? != unit {
                return Ok(false);
            }
        }
        self.cursor = match direction {
            Direction::Forward => self.cursor + size,
            Direction::Backward => start,
        };
        Ok(true)
    }

    /// `find_among` and `find_among_b`: a binary search for the longest
    /// entry matching at the cursor, then the walk down its substrings.
    pub(super) fn find_among(
        &mut self,
        direction: Direction,
        table: &[Among],
    ) -> Result<i32, Fault> {
        let (mut i, common_i) = self.among_search(direction, table)?;
        let start = self.cursor;
        loop {
            let entry = &table[i];
            let size = to_int(entry.text.len());
            if common_i >= size {
                self.cursor = match direction {
                    Direction::Forward => start + size,
                    Direction::Backward => start - size,
                };
                // A named condition is a private method that `Among`
                // invokes reflectively; the JVM refuses the access, the
                // `IllegalAccessException` is caught as a failed
                // condition, and the cursor is left where it was put.
                if !entry.has_condition {
                    return Ok(entry.result);
                }
            }
            if entry.substring < 0 {
                return Ok(0);
            }
            i = entry.substring as usize;
        }
    }

    /// The first loop of `find_among`: the index it settles on and how
    /// many units that entry shares with the text at the cursor.
    fn among_search(&self, direction: Direction, table: &[Among]) -> Result<(usize, i32), Fault> {
        let (mut i, mut j) = (0i32, to_int(table.len()));
        let (mut common_i, mut common_j) = (0i32, 0i32);
        let mut first_key_inspected = false;
        loop {
            let k = i + ((j - i) >> 1);
            let mut common = common_i.min(common_j);
            let diff = self.compare(direction, &table[k as usize].text, &mut common)?;
            if diff < 0 {
                j = k;
                common_j = common;
            } else {
                i = k;
                common_i = common;
            }
            if j - i <= 1 {
                if i > 0 || j == i || first_key_inspected {
                    break;
                }
                first_key_inspected = true;
            }
        }
        Ok((i as usize, common_i))
    }

    /// The inner comparison loop: `diff` as Java computes it, with
    /// `common` advanced over the units that agree.
    fn compare(&self, direction: Direction, key: &[u16], common: &mut i32) -> Result<i32, Fault> {
        let size = to_int(key.len());
        let c = self.cursor;
        let mut diff = 0;
        let mut index = match direction {
            Direction::Forward => *common,
            Direction::Backward => size - 1 - *common,
        };
        while (direction == Direction::Forward && index < size)
            || (direction == Direction::Backward && index >= 0)
        {
            let (edge, position) = match direction {
                Direction::Forward => (c + *common == self.limit, c + *common),
                Direction::Backward => (c - *common == self.limit_backward, c - 1 - *common),
            };
            if edge {
                return Ok(-1);
            }
            diff = i32::from(self.at(position)?) - i32::from(key[index as usize]);
            if diff != 0 {
                break;
            }
            *common += 1;
            index += match direction {
                Direction::Forward => 1,
                Direction::Backward => -1,
            };
        }
        Ok(diff)
    }

    /// `replace_s`: the units between `c_bra` and `c_ket` become `text`;
    /// answers the change in length.
    pub(super) fn replace(&mut self, c_bra: i32, c_ket: i32, text: &[u16]) -> Result<i32, Fault> {
        if c_bra < 0 || c_bra > c_ket || c_ket > self.limit {
            return Err(Fault::Bounds);
        }
        let adjustment = to_int(text.len()) - (c_ket - c_bra);
        self.current
            .splice(c_bra as usize..c_ket as usize, text.iter().copied());
        self.limit += adjustment;
        if self.cursor >= c_ket {
            self.cursor += adjustment;
        } else if self.cursor > c_bra {
            self.cursor = c_bra;
        }
        Ok(adjustment)
    }

    /// `slice_check`.
    pub(super) fn slice_check(&self) -> Result<(), Fault> {
        if self.bra < 0 || self.bra > self.ket || self.ket > self.limit {
            return Err(Fault::Slice {
                bra: self.bra,
                ket: self.ket,
                limit: self.limit,
            });
        }
        Ok(())
    }

    /// `slice_from`.
    pub(super) fn slice_from(&mut self, text: &[u16]) -> Result<(), Fault> {
        self.slice_check()?;
        self.replace(self.bra, self.ket, text).map(drop)
    }

    /// `insert`: a replacement that also moves `bra` and `ket`.
    pub(super) fn insert(&mut self, c_bra: i32, c_ket: i32, text: &[u16]) -> Result<(), Fault> {
        let adjustment = self.replace(c_bra, c_ket, text)?;
        if c_bra <= self.bra {
            self.bra += adjustment;
        }
        if c_bra <= self.ket {
            self.ket += adjustment;
        }
        Ok(())
    }

    /// `slice_to` (the slice) or `assign_to` (the whole buffer).
    pub(super) fn copy_out(&self, whole: bool) -> Result<Vec<u16>, Fault> {
        if whole {
            return Ok(self.current.clone());
        }
        self.slice_check()?;
        Ok(self.current[self.bra as usize..self.ket as usize].to_vec())
    }
}

/// A buffer length as a Java `int`; terms never approach 2³¹ units.
fn to_int(length: usize) -> i32 {
    i32::try_from(length).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Direction, Machine};

    #[test]
    fn replace_moves_the_cursor_as_java_does() {
        let mut machine = Machine::new(0, 0);
        machine.set_current(&"abcdef".encode_utf16().collect::<Vec<_>>());
        machine.cursor = 4;
        machine.replace(1, 3, &[0x78]).expect("in range");
        assert_eq!(String::from_utf16_lossy(&machine.current), "axdef");
        assert_eq!((machine.cursor, machine.limit), (3, 5));
    }

    #[test]
    fn equals_backward_consumes_the_suffix() {
        let mut machine = Machine::new(0, 0);
        machine.set_current(&"stig".encode_utf16().collect::<Vec<_>>());
        machine.cursor = 4;
        let ig: Vec<u16> = "ig".encode_utf16().collect();
        assert_eq!(machine.equals(Direction::Backward, &ig), Ok(true));
        assert_eq!(machine.cursor, 2);
    }
}
