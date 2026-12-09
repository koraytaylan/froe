//! `Clause.eval` (tika-core 1.28.5, `org.apache.tika.mime`) and
//! `MagicDetector.detect` over a byte prefix.

use super::regex::{WINDOW, Window};
use super::table::{Clause, Kind, Match};

/// Why froe cannot evaluate a clause.
pub(super) type Unknown = String;

impl Clause {
    /// `eval(data)`: `AndClause` and `OrClause` stop at the first clause
    /// that settles them, `MinShouldMatchClause` once `min` matched.
    pub(super) fn eval(&self, data: &[u8]) -> Result<bool, Unknown> {
        match self {
            Self::Match(found) => found.eval(data),
            Self::And(clauses) => {
                for clause in clauses {
                    if !clause.eval(data)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Or(clauses) => {
                for clause in clauses {
                    if clause.eval(data)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::MinShouldMatch(minimum, clauses) => {
                let mut matches = 0;
                for clause in clauses {
                    if clause.eval(data)? {
                        matches += 1;
                        if matches >= *minimum {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
        }
    }
}

impl Match {
    /// `MagicMatch.eval`: whether `MagicDetector.detect` over a
    /// `ByteArrayInputStream` of `data` answers its type.
    ///
    /// The detector skips to `offsetRangeBegin` (no match when the data
    /// ends first) and reads `length + (end - begin)` bytes into a
    /// zero-filled buffer. A regex is tried there whatever was read; a
    /// byte pattern needs at least `begin + length` bytes of data, then is
    /// compared at each offset of the range, masked, lower-cased for
    /// `stringignorecase` — `Character.toLowerCase` of the sign-extended
    /// byte, so only ASCII letters change.
    fn eval(&self, data: &[u8]) -> Result<bool, Unknown> {
        if data.len() < self.begin {
            return Ok(false);
        }
        let from = &data[self.begin..];
        if self.kind == Kind::UnknownRegex {
            return Err("a magic regular expression froe does not recognise".to_owned());
        }
        if let Kind::Regex(regex) = self.kind {
            if self.ignore_case {
                return Err("a case-insensitive magic regular expression".to_owned());
            }
            let range = self.end - self.begin;
            // The buffer holds `WINDOW + range` bytes; each region is
            // `[i, WINDOW + i)`, so the window from `i` sees all of it.
            let buffer = &from[..from.len().min(WINDOW + range)];
            return Ok((0..=range).any(|start| {
                regex.looking_at(Window {
                    data: buffer.get(start..).unwrap_or_default(),
                })
            }));
        }
        let length = self.pattern.len();
        if data.len() < self.begin + length {
            return Ok(false);
        }
        let byte = |index: usize| from.get(index).copied().unwrap_or(0);
        Ok((0..=self.end - self.begin).any(|start| {
            (0..length).all(|index| {
                let mut masked = byte(start + index) & self.mask_at(index);
                if self.ignore_case {
                    masked = masked.to_ascii_lowercase();
                }
                masked == self.pattern[index]
            })
        }))
    }

    /// The mask byte at `index`.
    fn mask_at(&self, index: usize) -> u8 {
        self.mask.as_ref().map_or(0xFF, |mask| mask[index])
    }
}
