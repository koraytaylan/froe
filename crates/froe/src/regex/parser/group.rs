//! Groups, inline flags and closures — `docs/analysis/java-regex.md` §3.6
//! to §3.8.
//!
//! A group handles its own closure, and reinterprets it: an optional group
//! becomes a branch with full backtracking into it, a counted group becomes
//! a `GroupCurly` when its body is deterministic and a `Loop` otherwise.
//! Those choices are why `(?:\R){2}` and `(?:\R)?` differ on `"\r\n"`.

use super::{Flags, Parser, ascii, is_supplementary};
use crate::regex::RegexError;
use crate::regex::node::{Kind, LOOKBEHIND_END, Mode, NodeId, Polarity, Reading};
use crate::regex::study;

/// `MAX_REPS`: the maximum of an unbounded quantifier.
pub(in crate::regex) const MAX_REPETITIONS: i32 = i32::MAX;

/// Whether a group records its span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    Yes,
    No,
}

impl Parser<'_> {
    /// `group0`, with the cursor on the `(`: the group's head and tail, or
    /// `None` for a pure flag group such as `(?i)`.
    pub(super) fn group(&mut self) -> Result<Option<(NodeId, NodeId)>, RegexError> {
        self.enter()?;
        let group = self.group_body();
        self.leave();
        group
    }

    fn group_body(&mut self) -> Result<Option<(NodeId, NodeId)>, RegexError> {
        let saved_flags = self.flags;
        let saved_top_closures = self.top_closures.len();
        let mut capture = Capture::No;
        let (head, tail) = if self.next()? == ascii('?') {
            let construct = self.skip()?;
            match char::from_u32(construct).unwrap_or('\0') {
                ':' => self.group_with_body(Capture::No)?,
                '=' | '!' => {
                    let (body, _) = self.group_with_body(Capture::No)?;
                    let polarity = if construct == ascii('=') {
                        Polarity::Positive
                    } else {
                        Polarity::Negative
                    };
                    let node = self.add(Kind::Lookahead {
                        condition: body,
                        polarity,
                    });
                    (node, node)
                }
                '>' => {
                    let (body, _) = self.group_with_body(Capture::No)?;
                    let node = self.add(Kind::Optional {
                        atom: body,
                        mode: Mode::Independent,
                    });
                    (node, node)
                }
                '<' => {
                    let point = self.read()?;
                    if point == ascii('=') || point == ascii('!') {
                        let node = self.lookbehind(point, saved_top_closures)?;
                        (node, node)
                    } else {
                        capture = Capture::Yes;
                        self.named_group(point)?
                    }
                }
                '$' | '@' => return Err(self.error("Unknown group type")),
                _ => {
                    self.unread()?;
                    self.add_flags()?;
                    let point = self.read()?;
                    if point == ascii(')') {
                        return Ok(None);
                    }
                    if point != ascii(':') {
                        return Err(self.error("Unknown inline modifier"));
                    }
                    self.group_with_body(Capture::No)?
                }
            }
        } else {
            capture = Capture::Yes;
            self.group_with_body(Capture::Yes)?
        };
        if self.read()? != ascii(')') {
            return Err(self.error("Unclosed group"));
        }
        self.flags = saved_flags;
        self.group_closure(head, tail, capture, saved_top_closures)
            .map(Some)
    }

    /// Applies the closure after a group and reinterprets it (§3.8).
    fn group_closure(
        &mut self,
        head: NodeId,
        tail: NodeId,
        capture: Capture,
        saved_top_closures: usize,
    ) -> Result<(NodeId, NodeId), RegexError> {
        let node = self.closure(head)?;
        if node == head {
            return Ok((head, tail));
        }
        if head == tail {
            // A quantified zero-width group: the closure node as built.
            return Ok((node, node));
        }
        // No memo for a loop inside a quantified group.
        self.top_closures.truncate(saved_top_closures);
        match self.nodes[node].kind {
            Kind::Optional {
                mode: Mode::Possessive,
                ..
            }
            | Kind::Repeat {
                mode: Mode::Possessive,
                ..
            } => Ok((node, node)),
            Kind::Optional { mode, .. } => {
                let join = self.add(Kind::BranchJoin);
                self.link(tail, join);
                let alternatives = if mode == Mode::Greedy {
                    vec![Some(head), None]
                } else {
                    vec![None, Some(head)]
                };
                Ok((self.add(Kind::Branch { alternatives, join }), join))
            }
            Kind::Repeat {
                minimum,
                maximum,
                mode,
                ..
            } => self.repeated_group(head, tail, capture, (minimum, maximum, mode)),
            _ => Err(self.error("Internal logic error")),
        }
    }

    /// A counted group: `GroupCurly` for a deterministic body, else a
    /// `Prolog` entering a `Loop` or `LazyLoop`.
    fn repeated_group(
        &mut self,
        head: NodeId,
        tail: NodeId,
        capture: Capture,
        (minimum, maximum, mode): (i32, i32, Mode),
    ) -> Result<(NodeId, NodeId), RegexError> {
        let Kind::GroupTail { local, slot } = self.nodes[tail].kind else {
            return Err(self.error("Internal logic error"));
        };
        if study::is_deterministic(&self.nodes, head, self.limits)? {
            let atom = self.nodes[head].next;
            let capture = capture == Capture::Yes;
            let node = self.add(Kind::GroupRepeat {
                atom,
                minimum,
                maximum,
                mode,
                local,
                slot,
                capture,
            });
            return Ok((node, node));
        }
        let loop_node = self.add(Kind::Loop {
            body: head,
            count_local: self.local_count,
            begin_local: local,
            minimum,
            maximum,
            memo: None,
            mode,
        });
        if mode == Mode::Greedy && maximum == MAX_REPETITIONS {
            self.top_closures.push(loop_node);
        }
        let entry = self.add(Kind::LoopEntry { loop_node });
        self.local_count += 1;
        self.link(tail, loop_node);
        Ok((entry, loop_node))
    }

    /// `createGroup`: a head and tail pair with a fresh local slot.
    fn new_group(&mut self, capture: Capture) -> (NodeId, NodeId) {
        let local = self.local_count;
        self.local_count += 1;
        let slot = match capture {
            Capture::Yes => {
                self.capturing_groups += 1;
                (self.capturing_groups - 1) * 2
            }
            Capture::No => 0,
        };
        let head = self.add(Kind::GroupHead { local });
        let tail = self.add(Kind::GroupTail { local, slot });
        (head, tail)
    }

    /// A group and its body, parsed up to (not including) the `)`.
    fn group_with_body(&mut self, capture: Capture) -> Result<(NodeId, NodeId), RegexError> {
        let (head, tail) = self.new_group(capture);
        let body = self.expression(tail)?;
        self.link(head, body);
        Ok((head, tail))
    }

    /// `(?<name>X)`: the name is defined before the body is parsed.
    fn named_group(&mut self, first: u32) -> Result<(NodeId, NodeId), RegexError> {
        let name = self.group_name(first)?;
        if self
            .named_groups
            .iter()
            .any(|(defined, _)| *defined == name)
        {
            return Err(self.error(format!("Named capturing group <{name}> is already defined")));
        }
        let (head, tail) = self.new_group(Capture::Yes);
        self.named_groups.push((name, self.capturing_groups - 1));
        let body = self.expression(tail)?;
        self.link(head, body);
        Ok((head, tail))
    }

    /// `(?<=X)` and `(?<!X)`, with the cursor past the `=` or `!` (§3.6).
    fn lookbehind(&mut self, kind: u32, saved_top_closures: usize) -> Result<NodeId, RegexError> {
        let start = self.cursor;
        let (head, tail) = self.group_with_body(Capture::No)?;
        self.link(tail, LOOKBEHIND_END);
        let info = study::study(&self.nodes, head, self.limits)?;
        if !info.maximum_valid {
            return Err(self.error("Look-behind group does not have an obvious maximum length"));
        }
        // A literal supplementary code point anywhere from here to the end
        // of the pattern makes the lookbehind count code points (§5.6).
        let reading = if self.text[start..self.length]
            .iter()
            .any(|&point| is_supplementary(point))
        {
            Reading::CodePoint
        } else {
            Reading::Unit
        };
        let polarity = if kind == ascii('=') {
            Polarity::Positive
        } else {
            Polarity::Negative
        };
        self.top_closures.truncate(saved_top_closures);
        Ok(self.add(Kind::Lookbehind {
            condition: head,
            minimum: info.minimum,
            maximum: info.maximum,
            polarity,
            reading,
        }))
    }

    /// `addFlag`: flag letters, then optionally `-` and the letters to clear.
    fn add_flags(&mut self) -> Result<(), RegexError> {
        let mut point = self.peek()?;
        loop {
            if point == ascii('-') {
                self.next()?;
                return self.remove_flags();
            }
            let Some(flag) = flag_for(point) else {
                return Ok(());
            };
            self.flags.insert(flag);
            point = self.next()?;
        }
    }

    fn remove_flags(&mut self) -> Result<(), RegexError> {
        let mut point = self.peek()?;
        while let Some(flag) = flag_for(point) {
            self.flags.remove(flag);
            point = self.next()?;
        }
        Ok(())
    }

    /// `closure`: the quantifier after a node, if any (§3.8).
    pub(super) fn closure(&mut self, previous: NodeId) -> Result<NodeId, RegexError> {
        match char::from_u32(self.peek()?).unwrap_or('\0') {
            '?' => {
                let mode = self.quantifier_mode()?;
                Ok(self.add(Kind::Optional {
                    atom: previous,
                    mode,
                }))
            }
            '*' => self.unbounded(previous, 0),
            '+' => self.unbounded(previous, 1),
            '{' => self.counted(previous),
            _ => Ok(previous),
        }
    }

    /// The mode after a quantifier, with the cursor on its last code point.
    fn quantifier_mode(&mut self) -> Result<Mode, RegexError> {
        let point = self.next()?;
        if point == ascii('?') {
            self.next()?;
            return Ok(Mode::Lazy);
        }
        if point == ascii('+') {
            self.next()?;
            return Ok(Mode::Possessive);
        }
        Ok(Mode::Greedy)
    }

    /// `curly(prev, cmin)`: `*`, `+` and `{n,}`; a greedy one over a single
    /// character is `CharPropertyGreedy`.
    fn unbounded(&mut self, previous: NodeId, minimum: i32) -> Result<NodeId, RegexError> {
        let mode = self.quantifier_mode()?;
        if mode == Mode::Greedy
            && let Kind::Property { predicate, reading } = &self.nodes[previous].kind
        {
            let kind = Kind::GreedyProperty {
                predicate: predicate.clone(),
                minimum,
                reading: *reading,
            };
            self.nodes[previous].kind = kind;
            return Ok(previous);
        }
        Ok(self.add(Kind::Repeat {
            atom: previous,
            minimum,
            maximum: MAX_REPETITIONS,
            mode,
        }))
    }

    /// `{n}`, `{n,}` and `{n,m}`, with the cursor on the `{`.
    fn counted(&mut self, previous: NodeId) -> Result<NodeId, RegexError> {
        let first = self.at(self.cursor + 1)?;
        if !is_ascii_digit(first) {
            return Err(self.error("Illegal repetition"));
        }
        self.skip()?;
        let mut point = first;
        let mut minimum: i32 = 0;
        loop {
            minimum = self.append_digit(minimum, point)?;
            point = self.read()?;
            if !is_ascii_digit(point) {
                break;
            }
        }
        let mut maximum = minimum;
        if point == ascii(',') {
            point = self.read()?;
            if point == ascii('}') {
                self.unread()?;
                return self.unbounded(previous, minimum);
            }
            maximum = 0;
            while is_ascii_digit(point) {
                maximum = self.append_digit(maximum, point)?;
                point = self.read()?;
            }
        }
        if point != ascii('}') {
            return Err(self.error("Unclosed counted closure"));
        }
        if maximum < minimum {
            return Err(self.error("Illegal repetition range"));
        }
        self.unread()?;
        let mode = self.quantifier_mode()?;
        if minimum == 0 && maximum == 1 {
            return Ok(self.add(Kind::Optional {
                atom: previous,
                mode,
            }));
        }
        Ok(self.add(Kind::Repeat {
            atom: previous,
            minimum,
            maximum,
            mode,
        }))
    }

    /// `value * 10 + digit`, refusing overflow as Java's `addExact` does.
    fn append_digit(&self, value: i32, digit: u32) -> Result<i32, RegexError> {
        value
            .checked_mul(10)
            .and_then(|tens| tens.checked_add((digit - ascii('0')) as i32))
            .ok_or_else(|| self.error("Illegal repetition range"))
    }
}

fn is_ascii_digit(point: u32) -> bool {
    (ascii('0')..=ascii('9')).contains(&point)
}

/// The flag an inline flag letter sets or clears.
fn flag_for(point: u32) -> Option<Flags> {
    Some(match char::from_u32(point)? {
        'i' => Flags::CASE_INSENSITIVE,
        'm' => Flags::MULTILINE,
        's' => Flags::DOTALL,
        'd' => Flags::UNIX_LINES,
        'u' => Flags::UNICODE_CASE,
        'c' => Flags::CANON_EQ,
        'x' => Flags::COMMENTS,
        'U' => Flags(Flags::UNICODE_CHARACTER_CLASS.0 | Flags::UNICODE_CASE.0),
        _ => return None,
    })
}
