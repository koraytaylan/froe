//! `java.util.regex.Matcher`: a reusable matcher over one input, with
//! successive `find()`, `find(int)`, `matches()`, group spans and the
//! replacement methods — `docs/analysis/java-regex.md` §12.
//!
//! The region is always the whole input, with anchoring and opaque bounds:
//! nothing froe ports changes either. Indices are UTF-16 code units, as
//! Java's are; the input is any sequence of units, unpaired surrogates
//! included.

use super::matcher::{Carried, Operation, search};
use super::replacement::expand;
use super::{Limits, MatcherException, Pattern, RegexError};

/// A matcher of one [`Pattern`] over one input: `pattern.matcher(input)`.
#[derive(Clone, Debug)]
pub struct Matcher {
    pattern: Pattern,
    text: Vec<u16>,
    state: Carried,
    /// `lastAppendPosition`.
    append_position: usize,
}

impl Matcher {
    /// `pattern.matcher(input)`.
    pub(super) fn new(pattern: Pattern, input: &[u16]) -> Self {
        Self {
            state: Carried::fresh(&pattern.program),
            pattern,
            text: input.to_vec(),
            append_position: 0,
        }
    }

    /// The pattern this matcher runs.
    #[must_use]
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// The input, as UTF-16 code units.
    #[must_use]
    pub fn text(&self) -> &[u16] {
        &self.text
    }

    /// `reset()`: no match, no append position, the `\G` position unset.
    pub fn reset(&mut self) {
        self.state = Carried::fresh(&self.pattern.program);
        self.append_position = 0;
    }

    /// `reset(input)`: a new input, then [`Matcher::reset`].
    pub fn reset_input(&mut self, input: &[u16]) {
        self.text.clear();
        self.text.extend_from_slice(input);
        self.reset();
    }

    /// `groupCount()`: the capturing groups, group 0 not counted.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.pattern.group_count()
    }

    fn length(&self) -> i32 {
        i32::try_from(self.text.len()).unwrap_or(i32::MAX)
    }

    /// `find()`: the next match, starting where the previous one ended —
    /// one unit later after an empty match — or at the start after a
    /// reset. Past the end of the input it fails without searching and
    /// clears the groups.
    pub fn find(&mut self) -> Result<bool, RegexError> {
        let mut next = self.state.last;
        if next == self.state.first {
            next += 1;
        }
        next = next.max(0);
        if next > self.length() {
            self.state.groups.fill(-1);
            return Ok(false);
        }
        self.search(Operation::Find, next)
    }

    /// `find(start)`: resets, then searches from `start`; outside
    /// `0..=length` Java's `IndexOutOfBoundsException("Illegal start
    /// index")`.
    pub fn find_from(&mut self, start: i64) -> Result<bool, RegexError> {
        let Some(start) = i32::try_from(start)
            .ok()
            .filter(|&start| (0..=self.length()).contains(&start))
        else {
            return Err(MatcherException::index_out_of_bounds("Illegal start index"));
        };
        self.reset();
        self.search(Operation::Find, start)
    }

    /// `matches()`: whether the whole input matches.
    pub fn matches(&mut self) -> Result<bool, RegexError> {
        self.search(Operation::Matches, 0)
    }

    fn search(&mut self, operation: Operation, from: i32) -> Result<bool, RegexError> {
        search(
            &self.pattern.program,
            &self.text,
            operation,
            from,
            &mut self.state,
            Limits::DEFAULT,
        )
    }

    /// The span slot of `group`, after Java's checks: no match is
    /// `IllegalStateException`, a group outside `0..=groupCount()` is
    /// `IndexOutOfBoundsException("No group n")`.
    fn slot(&self, group: i64) -> Result<usize, RegexError> {
        if self.state.first < 0 {
            return Err(MatcherException::illegal_state("No match found"));
        }
        usize::try_from(group)
            .ok()
            .filter(|&group| group <= self.group_count())
            .map(|group| group * 2)
            .ok_or_else(|| MatcherException::index_out_of_bounds(format!("No group {group}")))
    }

    /// `start(group)`: where the group's last capture starts, `-1` when it
    /// captured nothing.
    pub fn start(&self, group: i64) -> Result<i32, RegexError> {
        Ok(self.state.groups[self.slot(group)?])
    }

    /// `end(group)`.
    pub fn end(&self, group: i64) -> Result<i32, RegexError> {
        Ok(self.state.groups[self.slot(group)? + 1])
    }

    /// `group(group)`: the captured units, `None` for Java's `null`.
    pub fn group(&self, group: i64) -> Result<Option<&[u16]>, RegexError> {
        let slot = self.slot(group)?;
        Ok(self.span_text(slot))
    }

    fn span_text(&self, slot: usize) -> Option<&[u16]> {
        let start = usize::try_from(self.state.groups[slot]).ok()?;
        let end = usize::try_from(self.state.groups[slot + 1]).ok()?;
        self.text.get(start..end)
    }

    /// The slot of the group named `name`, after `start(String)`'s checks.
    fn named_slot(&self, name: &str) -> Result<usize, RegexError> {
        if self.state.first < 0 {
            return Err(MatcherException::illegal_state("No match found"));
        }
        self.pattern
            .group_index(name)
            .map(|group| group * 2)
            .ok_or_else(|| {
                MatcherException::illegal_argument(format!("No group with name <{name}>"))
            })
    }

    /// `start(name)`.
    pub fn start_named(&self, name: &str) -> Result<i32, RegexError> {
        Ok(self.state.groups[self.named_slot(name)?])
    }

    /// `end(name)`.
    pub fn end_named(&self, name: &str) -> Result<i32, RegexError> {
        Ok(self.state.groups[self.named_slot(name)? + 1])
    }

    /// `group(name)`.
    pub fn group_named(&self, name: &str) -> Result<Option<&[u16]>, RegexError> {
        let slot = self.named_slot(name)?;
        Ok(self.span_text(slot))
    }

    /// `appendReplacement(output, replacement)`: the input since the last
    /// append, then the expanded replacement. The replacement is expanded
    /// first, so an invalid one throws with `output` unchanged.
    pub fn append_replacement(
        &mut self,
        output: &mut Vec<u16>,
        replacement: &[u16],
    ) -> Result<(), RegexError> {
        if self.state.first < 0 {
            return Err(MatcherException::illegal_state("No match found"));
        }
        let expanded = expand(self, replacement)?;
        let first = usize::try_from(self.state.first).unwrap_or(0);
        output.extend_from_slice(self.text.get(self.append_position..first).unwrap_or(&[]));
        output.extend_from_slice(&expanded);
        self.append_position = usize::try_from(self.state.last).unwrap_or(0);
        Ok(())
    }

    /// `appendTail(output)`: the input since the last append.
    pub fn append_tail(&self, output: &mut Vec<u16>) {
        output.extend_from_slice(self.text.get(self.append_position..).unwrap_or(&[]));
    }

    /// `replaceAll(replacement)`: resets, then replaces every match.
    pub fn replace_all(&mut self, replacement: &[u16]) -> Result<Vec<u16>, RegexError> {
        self.reset();
        if !self.find()? {
            return Ok(self.text.clone());
        }
        let mut output = Vec::with_capacity(self.text.len());
        loop {
            self.append_replacement(&mut output, replacement)?;
            if !self.find()? {
                break;
            }
        }
        self.append_tail(&mut output);
        Ok(output)
    }

    /// `replaceFirst(replacement)`: resets, then replaces the first match.
    pub fn replace_first(&mut self, replacement: &[u16]) -> Result<Vec<u16>, RegexError> {
        self.reset();
        if !self.find()? {
            return Ok(self.text.clone());
        }
        let mut output = Vec::with_capacity(self.text.len());
        self.append_replacement(&mut output, replacement)?;
        self.append_tail(&mut output);
        Ok(output)
    }
}
