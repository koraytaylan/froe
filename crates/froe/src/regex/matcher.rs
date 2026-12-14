//! A reusable `java.util.regex.Matcher` over UTF-16 text (spec §10).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::engine::{self, Abort, Carried, Mode, Span};
use super::{JavaException, Limit, Pattern, RegexError, substitution};

/// `java.util.regex.Matcher` without regions: a pattern, an input it owns,
/// and the state successive searches carry.
#[derive(Clone, Debug)]
pub struct Matcher {
    pattern: Pattern,
    text: Vec<u16>,
    /// The most recent match's groups, if a search has succeeded since
    /// the last reset.
    groups: Option<Vec<Span>>,
    /// Where the next `find()` starts: the previous match's end.
    next_start: usize,
    /// Whether the previous successful match was empty; a failed search
    /// leaves it as it was (probe `java-regex-matcher`: `F F`).
    previous_empty: bool,
    /// Whether a search ran since the last reset (`\G` is then the
    /// previous match's end, else the search's start).
    searched: bool,
    carried: Carried,
    append_position: usize,
}

fn no_match() -> RegexError {
    RegexError::Exception(JavaException::illegal_state("No match found"))
}

impl Matcher {
    pub(super) fn new(pattern: Pattern, input: &[u16]) -> Self {
        Self {
            pattern,
            text: input.to_vec(),
            groups: None,
            next_start: 0,
            previous_empty: false,
            searched: false,
            carried: Carried::default(),
            append_position: 0,
        }
    }

    /// `reset(input)`.
    pub fn reset_input(&mut self, input: &[u16]) {
        self.text.clear();
        self.text.extend_from_slice(input);
        self.reset();
    }

    /// `reset()`.
    pub fn reset(&mut self) {
        self.groups = None;
        self.next_start = 0;
        self.previous_empty = false;
        self.searched = false;
        self.carried = Carried::default();
        self.append_position = 0;
    }

    /// `groupCount()`.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.pattern.program().group_count
    }

    /// `find()`: the next match after the previous one.
    ///
    /// # Errors
    ///
    /// [`RegexError::IndexOutOfBounds`] where Java's matcher reads past the
    /// input; [`RegexError::TooComplex`] past froe's bounds.
    pub fn find(&mut self) -> Result<bool, RegexError> {
        let start = self.next_start + usize::from(self.previous_empty);
        if start > self.text.len() {
            // No search runs, and the previous match stays readable
            // (`appendReplacement` still succeeds; probe
            // `java-regex-matcher`, the `S` rows).
            return Ok(false);
        }
        self.search(Mode::Find(start))
    }

    /// `find(start)`: reset, then search from `start`.
    ///
    /// # Errors
    ///
    /// `IndexOutOfBoundsException("Illegal start index")` outside the
    /// input, else as [`Matcher::find`].
    pub fn find_from(&mut self, start: i64) -> Result<bool, RegexError> {
        if start < 0 || start > self.text.len() as i64 {
            return Err(RegexError::Exception(JavaException::index_out_of_bounds(
                "Illegal start index",
            )));
        }
        self.reset();
        self.search(Mode::Find(start as usize))
    }

    /// `matches()`: the whole input.
    ///
    /// # Errors
    ///
    /// As [`Matcher::find`].
    pub fn matches(&mut self) -> Result<bool, RegexError> {
        self.search(Mode::WholeInput)
    }

    /// `lookingAt()`: a match anchored at 0 that need not reach the end.
    ///
    /// # Errors
    ///
    /// As [`Matcher::find`].
    pub fn looking_at(&mut self) -> Result<bool, RegexError> {
        self.search(Mode::Prefix)
    }

    fn search(&mut self, mode: Mode) -> Result<bool, RegexError> {
        if i32::try_from(self.text.len()).is_err() {
            self.groups = None;
            return Err(RegexError::TooComplex(Limit::Length));
        }
        if !self.searched {
            self.carried.previous_end = match mode {
                Mode::Find(start) => start,
                Mode::WholeInput | Mode::Prefix => 0,
            };
            self.searched = true;
        }
        let program = self.pattern.program();
        match engine::search(program, &self.text, mode, self.carried) {
            Ok((found, carried)) => {
                self.carried = carried;
                let Some(groups) = found else {
                    // The next `find()` starts where the last completed
                    // sub-match of this failed search ended, the position
                    // `\b{g}` also measures from (probe
                    // `java-regex-matcher`, `a{2}` on `aab` from 1).
                    self.groups = None;
                    self.next_start = self.carried.grapheme_anchor;
                    self.carried.previous_end = self.next_start;
                    self.previous_empty = false;
                    return Ok(false);
                };
                if let Some((first, last)) = groups[0] {
                    self.next_start = last;
                    self.previous_empty = first == last;
                }
                self.groups = Some(groups);
                Ok(true)
            }
            Err(abort) => {
                self.groups = None;
                if let Abort::Read(read) = abort {
                    // The search had recorded a sub-match ending at the
                    // end of the input; the next `find()` starts there
                    // (spec §10.4; probe `java-regex-matcher`).
                    let end = usize::try_from(read.index()).unwrap_or(self.text.len());
                    self.next_start = end;
                    self.carried.grapheme_anchor = end;
                    self.carried.previous_end = end;
                    self.previous_empty = false;
                }
                Err(match abort {
                    Abort::TooDeep => RegexError::TooComplex(Limit::Depth),
                    Abort::Read(read) => RegexError::IndexOutOfBounds(read),
                })
            }
        }
    }

    /// The current match's span of `group`, checked as Java checks it.
    fn span(&self, group: i64) -> Result<Span, RegexError> {
        let groups = self.groups.as_ref().ok_or_else(no_match)?;
        usize::try_from(group)
            .ok()
            .and_then(|group| groups.get(group).copied())
            .ok_or_else(|| {
                RegexError::Exception(JavaException::index_out_of_bounds(format!(
                    "No group {group}"
                )))
            })
    }

    /// `start(group)`: −1 when the group did not participate.
    ///
    /// # Errors
    ///
    /// `IllegalStateException` without a match;
    /// `IndexOutOfBoundsException` for a group that does not exist.
    pub fn start(&self, group: i64) -> Result<i32, RegexError> {
        Ok(self.span(group)?.map_or(-1, |(start, _)| start as i32))
    }

    /// `end(group)`: −1 when the group did not participate.
    ///
    /// # Errors
    ///
    /// As [`Matcher::start`].
    pub fn end(&self, group: i64) -> Result<i32, RegexError> {
        Ok(self.span(group)?.map_or(-1, |(_, end)| end as i32))
    }

    /// `group(group)`: `None` when the group did not participate.
    ///
    /// # Errors
    ///
    /// As [`Matcher::start`].
    pub fn group(&self, group: i64) -> Result<Option<Vec<u16>>, RegexError> {
        Ok(self
            .span(group)?
            .map(|(start, end)| self.text[start..end].to_vec()))
    }

    /// The number of the group named `name`, checked after the current
    /// match as the named accessors check it.
    fn named(&self, name: &str) -> Result<i64, RegexError> {
        if self.groups.is_none() {
            return Err(no_match());
        }
        self.pattern
            .program()
            .group_named(name)
            .map(|group| group as i64)
            .ok_or_else(|| {
                RegexError::Exception(JavaException::illegal_argument(format!(
                    "No group with name <{name}>"
                )))
            })
    }

    /// `start(name)`.
    ///
    /// # Errors
    ///
    /// `IllegalStateException` without a match;
    /// `IllegalArgumentException("No group with name <name>")`.
    pub fn start_named(&self, name: &str) -> Result<i32, RegexError> {
        self.start(self.named(name)?)
    }

    /// `end(name)`.
    ///
    /// # Errors
    ///
    /// As [`Matcher::start_named`].
    pub fn end_named(&self, name: &str) -> Result<i32, RegexError> {
        self.end(self.named(name)?)
    }

    /// `group(name)`.
    ///
    /// # Errors
    ///
    /// As [`Matcher::start_named`].
    pub fn group_named(&self, name: &str) -> Result<Option<Vec<u16>>, RegexError> {
        self.group(self.named(name)?)
    }

    /// `appendReplacement(output, replacement)`.
    ///
    /// # Errors
    ///
    /// `IllegalStateException` without a match; the replacement's own
    /// exceptions (spec §10.3), with `output` untouched.
    pub fn append_replacement(
        &mut self,
        output: &mut Vec<u16>,
        replacement: &[u16],
    ) -> Result<(), RegexError> {
        let groups = self.groups.as_ref().ok_or_else(no_match)?;
        let (start, end) = groups[0].unwrap_or((self.append_position, self.append_position));
        if self.append_position > start || end > self.text.len() || start > end {
            return Err(RegexError::Exception(JavaException::index_out_of_bounds(
                format!(
                    "Invalid appendReplacement bounds: append_position={}, start={start}, end={end}, len={}",
                    self.append_position,
                    self.text.len()
                ),
            )));
        }
        let expanded =
            substitution::expand(replacement, self.pattern.program(), groups, &self.text)?;
        output.extend_from_slice(&self.text[self.append_position..start]);
        output.extend_from_slice(&expanded);
        self.append_position = end;
        Ok(())
    }

    /// `appendTail(output)`.
    pub fn append_tail(&self, output: &mut Vec<u16>) {
        output.extend_from_slice(&self.text[self.append_position..]);
    }

    /// `replaceAll(replacement)`.
    ///
    /// # Errors
    ///
    /// As [`Matcher::find`] and [`Matcher::append_replacement`].
    pub fn replace_all(&mut self, replacement: &[u16]) -> Result<Vec<u16>, RegexError> {
        self.replace(replacement, true)
    }

    /// `replaceFirst(replacement)`.
    ///
    /// # Errors
    ///
    /// As [`Matcher::replace_all`].
    pub fn replace_first(&mut self, replacement: &[u16]) -> Result<Vec<u16>, RegexError> {
        self.replace(replacement, false)
    }

    fn replace(&mut self, replacement: &[u16], every: bool) -> Result<Vec<u16>, RegexError> {
        self.reset();
        if !self.find()? {
            return Ok(self.text.clone());
        }
        let mut output = Vec::with_capacity(self.text.len());
        loop {
            self.append_replacement(&mut output, replacement)?;
            if !every || !self.find()? {
                break;
            }
        }
        self.append_tail(&mut output);
        Ok(output)
    }
}
