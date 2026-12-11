//! One paragraph through P2–P3 and the explicit rules X1–X8 of UAX #9
//! (revision 46, Unicode 15.0).
//!
//! Spec: `docs/clean-room/spec-java-bidi.md` §2.1. Public reference:
//! UAX #9. Written clean-room; no JDK or prior-port source consulted.

use super::data::Class;

/// The deepest explicit embedding level (BD2).
pub(super) const MAX_DEPTH: u8 = 125;

/// P2: the class of the first strong character of `classes` that is not
/// between an isolate initiator and its matching PDI, `None` when there is
/// none. A PDI with no open isolate is skipped like any neutral.
pub(super) fn first_strong(classes: &[Class]) -> Option<Class> {
    let mut open_isolates = 0usize;
    for &class in classes {
        match class {
            Class::LRI | Class::RLI | Class::FSI => open_isolates += 1,
            Class::PDI => open_isolates = open_isolates.saturating_sub(1),
            Class::L | Class::R | Class::AL if open_isolates == 0 => return Some(class),
            _ => {}
        }
    }
    None
}

/// One directional status stack entry (X1).
#[derive(Clone, Copy)]
struct Status {
    level: u8,
    /// `Some(L)` or `Some(R)` under an override.
    override_class: Option<Class>,
    isolate: bool,
}

/// The least level above `level` of the parity `odd` asks for.
fn next_level(level: u8, odd: bool) -> u8 {
    if (level % 2 == 1) == odd {
        level + 2
    } else {
        level + 1
    }
}

/// What X1–X8 make of one paragraph.
pub(super) struct Explicit {
    /// The classes after overrides, with FSI resolved to LRI or RLI.
    pub(super) types: Vec<Class>,
    /// Every code point's embedding level.
    pub(super) levels: Vec<u8>,
    /// For each isolate initiator, its matching PDI's index (BD9).
    pub(super) matching_pdi: Vec<Option<usize>>,
    /// The class each code point lends the text's overall direction: BN
    /// for what X9 removes, LRI or RLI for an isolate initiator even
    /// under an override, else its type.
    pub(super) direction_classes: Vec<Class>,
    /// The levels whose parities the overall direction sees.
    pub(super) flag_levels: Vec<u8>,
    /// Whether an FSI is left pending (see [`pending_fsi`]).
    pub(super) pending: bool,
}

/// BD9: for each isolate initiator, the index of its matching PDI.
fn match_isolates(classes: &[Class]) -> Vec<Option<usize>> {
    let mut matching = vec![None; classes.len()];
    let mut open = Vec::new();
    for (at, class) in classes.iter().enumerate() {
        if class.is_isolate_initiator() {
            open.push(at);
        } else if *class == Class::PDI
            && let Some(initiator) = open.pop()
        {
            matching[initiator] = Some(at);
        }
    }
    matching
}

/// The directional status stack (X1) with its overflow counters.
struct Stack {
    entries: Vec<Status>,
    overflow_isolates: usize,
    overflow_embeddings: usize,
    valid_isolates: usize,
}

impl Stack {
    fn new(paragraph_level: u8) -> Self {
        Self {
            entries: vec![Status {
                level: paragraph_level,
                override_class: None,
                isolate: false,
            }],
            overflow_isolates: 0,
            overflow_embeddings: 0,
            valid_isolates: 0,
        }
    }

    fn top(&self) -> Status {
        *self.entries.last().expect("the stack keeps its base entry")
    }

    fn fits(&self, level: u8) -> bool {
        level <= MAX_DEPTH && self.overflow_isolates == 0 && self.overflow_embeddings == 0
    }

    /// X2–X5: an embedding or override initiator.
    fn embed(&mut self, class: Class) {
        let level = next_level(self.top().level, matches!(class, Class::RLE | Class::RLO));
        if self.fits(level) {
            self.entries.push(Status {
                level,
                override_class: match class {
                    Class::RLO => Some(Class::R),
                    Class::LRO => Some(Class::L),
                    _ => None,
                },
                isolate: false,
            });
        } else if self.overflow_isolates == 0 {
            self.overflow_embeddings += 1;
        }
    }

    /// X5a–X5c: an isolate initiator of direction `rtl`.
    fn isolate(&mut self, rtl: bool) {
        let level = next_level(self.top().level, rtl);
        if self.fits(level) {
            self.valid_isolates += 1;
            self.entries.push(Status {
                level,
                override_class: None,
                isolate: true,
            });
        } else {
            self.overflow_isolates += 1;
        }
    }

    /// X6a: a PDI.
    fn close_isolate(&mut self) {
        if self.overflow_isolates > 0 {
            self.overflow_isolates -= 1;
        } else if self.valid_isolates > 0 {
            self.overflow_embeddings = 0;
            while self.entries.last().is_some_and(|status| !status.isolate) {
                self.entries.pop();
            }
            self.entries.pop();
            self.valid_isolates -= 1;
        }
    }

    /// X7: a PDF.
    fn close_embedding(&mut self) {
        if self.overflow_isolates > 0 {
        } else if self.overflow_embeddings > 0 {
            self.overflow_embeddings -= 1;
        } else if !self.top().isolate && self.entries.len() >= 2 {
            self.entries.pop();
        }
    }
}

/// The direction class an FSI at `at` lends the text when a paragraph
/// separator leaves it open, another paragraph follows (`after`) and no
/// strong character follows it in its own paragraph: LRI or RLI after the
/// first L, LRE, LRO, R or AL after it in the whole text, else FSI. `None`
/// when the FSI is not left pending so.
fn pending_fsi(original: &[Class], at: usize, matched: bool, after: &[Class]) -> Option<Class> {
    if original[at] != Class::FSI
        || after.is_empty()
        || matched
        || first_strong(&original[at + 1..]).is_some()
    {
        return None;
    }
    let class = original[at + 1..]
        .iter()
        .chain(after)
        .find_map(|class| match class {
            Class::L | Class::LRE | Class::LRO => Some(Class::LRI),
            Class::R | Class::AL => Some(Class::RLI),
            _ => None,
        });
    Some(class.unwrap_or(Class::FSI))
}

/// One run of X1–X8: the types and levels, with each pending FSI (see
/// [`pending_fsi`]) resolved by its own paragraph (`searched` false) or by
/// the strong character found after it in the text (`searched` true).
fn run(
    original: &[Class],
    paragraph_level: u8,
    matching_pdi: &[Option<usize>],
    after: &[Class],
    searched: bool,
) -> (Vec<Class>, Vec<u8>, Vec<Option<Class>>) {
    let count = original.len();
    let mut types = original.to_vec();
    let mut levels = vec![paragraph_level; count];
    let mut pending = vec![None; count];
    let mut stack = Stack::new(paragraph_level);
    for at in 0..count {
        let top = stack.top();
        levels[at] = top.level;
        match original[at] {
            class @ (Class::RLE | Class::LRE | Class::RLO | Class::LRO) => stack.embed(class),
            class @ (Class::RLI | Class::LRI | Class::FSI) => {
                pending[at] = pending_fsi(original, at, matching_pdi[at].is_some(), after);
                let rtl = match (class, pending[at].filter(|_| searched)) {
                    (Class::RLI, _) | (_, Some(Class::RLI)) => true,
                    (Class::LRI, _) | (_, Some(Class::LRI)) => false,
                    // Nothing strong after it: the paragraph's direction.
                    (_, Some(_)) => paragraph_level % 2 == 1,
                    _ => {
                        let end = matching_pdi[at].unwrap_or(count);
                        matches!(
                            first_strong(&original[at + 1..end]),
                            Some(Class::R | Class::AL)
                        )
                    }
                };
                types[at] = if rtl { Class::RLI } else { Class::LRI };
                stack.isolate(rtl);
            }
            Class::PDI => {
                stack.close_isolate();
                // The image leaves isolate controls neutral under an
                // override (UAX #9 X5a–X6a would make them L or R).
                levels[at] = stack.top().level;
            }
            Class::PDF => stack.close_embedding(),
            Class::B => levels[at] = paragraph_level,
            Class::BN => {}
            _ => {
                if let Some(class) = top.override_class {
                    types[at] = class;
                }
            }
        }
    }
    (types, levels, pending)
}

/// X1–X8 over one paragraph of classes `original` at `paragraph_level`;
/// `after` holds the classes of the paragraphs that follow it.
pub(super) fn explicit(original: &[Class], paragraph_level: u8, after: &[Class]) -> Explicit {
    let matching_pdi = match_isolates(original);
    let (types, levels, pending) = run(original, paragraph_level, &matching_pdi, after, false);
    // The overall direction sees the levels a pending FSI would give if it
    // took the direction of the strong character after it in the text.
    let has_pending = pending.iter().any(Option::is_some);
    let flag_levels = if has_pending {
        run(original, paragraph_level, &matching_pdi, after, true).1
    } else {
        levels.clone()
    };
    let direction_classes = (0..original.len())
        .map(|at| {
            if original[at].is_removed_by_x9() {
                Class::BN
            } else {
                pending[at].unwrap_or(types[at])
            }
        })
        .collect();
    Explicit {
        types,
        levels,
        matching_pdi,
        direction_classes,
        flag_levels,
        pending: has_pending,
    }
}
