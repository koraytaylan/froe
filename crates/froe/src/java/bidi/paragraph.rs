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

/// Precomputed O(N) isolate analysis for one paragraph: BD9 matching PDIs,
/// the first strong class inside each isolate initiator's direct level, and
/// any pending-FSI direction class lent to a following paragraph.
struct IsolateAnalysis {
    matching_pdi: Vec<Option<usize>>,
    first_strong_in: Vec<Option<Class>>,
    pending_class: Vec<Option<Class>>,
}

/// BD9 + `first_strong` + pending FSI computation in two linear passes.
fn analyse_isolates(original: &[Class], after: &[Class]) -> IsolateAnalysis {
    let count = original.len();
    let mut matching_pdi = vec![None; count];
    let mut first_strong_in = vec![None; count];
    let mut open: Vec<usize> = Vec::new();
    for (at, &class) in original.iter().enumerate() {
        if matches!(class, Class::L | Class::R | Class::AL)
            && let Some(&enclosing) = open.last()
            && first_strong_in[enclosing].is_none()
        {
            first_strong_in[enclosing] = Some(class);
        }
        if class.is_isolate_initiator() {
            open.push(at);
        } else if class == Class::PDI
            && let Some(initiator) = open.pop()
        {
            matching_pdi[initiator] = Some(at);
        }
    }

    let mut pending_class = vec![None; count];
    if !after.is_empty() {
        let mut next_pending = after.iter().find_map(|class| match class {
            Class::L | Class::LRE | Class::LRO => Some(Class::LRI),
            Class::R | Class::AL => Some(Class::RLI),
            _ => None,
        });
        for (at, &class) in original.iter().enumerate().rev() {
            if class == Class::FSI && matching_pdi[at].is_none() && first_strong_in[at].is_none() {
                pending_class[at] = Some(next_pending.unwrap_or(Class::FSI));
            }
            match class {
                Class::L | Class::LRE | Class::LRO => next_pending = Some(Class::LRI),
                Class::R | Class::AL => next_pending = Some(Class::RLI),
                _ => {}
            }
        }
    }

    IsolateAnalysis {
        matching_pdi,
        first_strong_in,
        pending_class,
    }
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

/// One run of X1–X8: the types and levels, with each pending FSI (see
/// [`analyse_isolates`]) resolved by its own paragraph (`searched` false) or by
/// the strong character found after it in the text (`searched` true).
fn run(
    original: &[Class],
    paragraph_level: u8,
    analysis: &IsolateAnalysis,
    searched: bool,
) -> (Vec<Class>, Vec<u8>) {
    let count = original.len();
    let mut types = original.to_vec();
    let mut levels = vec![paragraph_level; count];
    let mut stack = Stack::new(paragraph_level);
    for at in 0..count {
        let top = stack.top();
        levels[at] = top.level;
        match original[at] {
            class @ (Class::RLE | Class::LRE | Class::RLO | Class::LRO) => stack.embed(class),
            class @ (Class::RLI | Class::LRI | Class::FSI) => {
                let pending = analysis.pending_class[at].filter(|_| searched);
                let rtl = match (class, pending) {
                    (Class::RLI, _) | (_, Some(Class::RLI)) => true,
                    (Class::LRI, _) | (_, Some(Class::LRI)) => false,
                    // Nothing strong after it: the paragraph's direction.
                    (_, Some(_)) => paragraph_level % 2 == 1,
                    _ => matches!(analysis.first_strong_in[at], Some(Class::R | Class::AL)),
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
    (types, levels)
}

/// X1–X8 over one paragraph of classes `original` at `paragraph_level`;
/// `after` holds the classes of the paragraphs that follow it.
pub(super) fn explicit(original: &[Class], paragraph_level: u8, after: &[Class]) -> Explicit {
    let analysis = analyse_isolates(original, after);
    let (types, levels) = run(original, paragraph_level, &analysis, false);
    // The overall direction sees the levels a pending FSI would give if it
    // took the direction of the strong character after it in the text.
    let has_pending = analysis.pending_class.iter().any(Option::is_some);
    let flag_levels = if has_pending {
        run(original, paragraph_level, &analysis, true).1
    } else {
        levels.clone()
    };
    let direction_classes = (0..original.len())
        .map(|at| {
            if original[at].is_removed_by_x9() {
                Class::BN
            } else {
                analysis.pending_class[at].unwrap_or(types[at])
            }
        })
        .collect();
    Explicit {
        types,
        levels,
        matching_pdi: analysis.matching_pdi,
        direction_classes,
        flag_levels,
        pending: has_pending,
    }
}
