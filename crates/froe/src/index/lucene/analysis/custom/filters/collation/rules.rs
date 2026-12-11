//! `RuleBasedCollator`'s rule syntax: the entries of a pre-normalised rule
//! string, in the order the collator merges them into, with the pinned
//! JDK's parse errors.
//!
//! Spec: `docs/clean-room/spec-java-collator.md` §5 and
//! `docs/clean-room/questions/wp9.md`. Fitted black-box to the probes in
//! `tests/fixtures/clean-room/wp9-collator/`; written clean-room, no JDK or
//! prior-port source consulted.
//!
//! An entry is a relation (`<`, `;`, `,`, `=`, or the reset `&`), its
//! characters, and an optional `/` extension. Outside quotes, whitespace is
//! skipped; `'` quotes the next unit and everything up to the next `'`. The
//! merge keeps one list: every entry goes right after the entry before it
//! (or after its reset's target), replacing any earlier entry with the same
//! characters. A reset anchors at the last entry in the list whose
//! characters begin its own, and lends the rest (if any) to the next entry
//! as an extension. When an entry that took such a rest does not land at
//! the end of the list, the list's former last entry (found again by its
//! characters) stands for the entry before the next one.

use std::collections::HashMap;

use super::super::super::error::JavaException;
use super::prenormalize::prenormalize;

/// `Collator.PRIMARY`.
pub(crate) const PRIMARY: i32 = 0;
/// `Collator.SECONDARY`.
pub(crate) const SECONDARY: i32 = 1;
/// `Collator.TERTIARY`.
pub(crate) const TERTIARY: i32 = 2;
/// `Collator.IDENTICAL`.
pub(crate) const IDENTICAL: i32 = 3;

/// A rule's relation to the entry before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Relation {
    /// `&`: positions the following entries.
    Reset,
    /// `<`.
    Primary,
    /// `;`.
    Secondary,
    /// `,`.
    Tertiary,
    /// `=`.
    Identical,
}

impl Relation {
    fn of(unit: u16) -> Option<Self> {
        Some(match unit {
            0x26 => Self::Reset,
            0x3c => Self::Primary,
            0x3b => Self::Secondary,
            0x2c => Self::Tertiary,
            0x3d => Self::Identical,
            _ => return None,
        })
    }

    const fn symbol(self) -> u16 {
        match self {
            Self::Reset => 0x26,
            Self::Primary => 0x3c,
            Self::Secondary => 0x3b,
            Self::Tertiary => 0x2c,
            Self::Identical => 0x3d,
        }
    }
}

/// One parsed entry.
#[derive(Clone, Debug)]
pub(super) struct Entry {
    /// Its relation.
    pub(super) relation: Relation,
    /// The characters it orders.
    pub(super) chars: Vec<u16>,
    /// The `/` extension, plus what a longer reset added.
    pub(super) extension: Vec<u16>,
}

/// The merged rules.
pub(super) struct Rules {
    /// The non-reset entries in collation order.
    pub(super) entries: Vec<Entry>,
    /// A `@` modifier was seen: secondary differences compare backwards.
    pub(super) french: bool,
    /// A `!` modifier was seen: Thai and Lao vowels swap with consonants.
    pub(super) thai: bool,
}

/// The rule parser's whitespace.
const fn is_whitespace(unit: u16) -> bool {
    matches!(unit, 0x09 | 0x0a | 0x0c | 0x0d | 0x20)
}

/// `Character.isSpaceChar`.
const fn is_space_char(unit: u16) -> bool {
    matches!(
        unit,
        0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000
    )
}

/// Units an error message shows inside quotes when they start an entry's
/// characters or extension.
pub(super) const fn is_display_quoted(unit: u16) -> bool {
    is_whitespace(unit)
        || unit == 0x10
        || is_space_char(unit)
        || matches!(unit, 0x22..=0x2f | 0x3a..=0x40 | 0x5b..=0x60 | 0x7b..=0x7e)
}

/// Units the pre-normaliser quotes when a decomposition starts with them.
pub(super) const fn is_syntax_quoted(unit: u16) -> bool {
    unit < 0x80 && is_display_quoted(unit)
}

/// Unquoted units that end a parse with `Unquoted punctuation character`.
const fn is_unquoted_error(unit: u16) -> bool {
    is_syntax_quoted(unit)
        && !is_whitespace(unit)
        && !matches!(
            unit,
            0x10 | 0x26 | 0x27 | 0x2c | 0x2f | 0x3b | 0x3c | 0x3d | 0x40
        )
}

fn parse_error(message: &[u16]) -> JavaException {
    JavaException::with_units("java.text.ParseException", message)
}

/// `message` as UTF-16 followed by `units`.
fn text(message: &str, units: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = message.encode_utf16().collect();
    out.extend_from_slice(units);
    out
}

/// An entry as the error messages show it.
fn display(relation: Relation, chars: &[u16], extension: &[u16]) -> Vec<u16> {
    fn part(out: &mut Vec<u16>, units: &[u16]) {
        if units.first().is_some_and(|&unit| is_display_quoted(unit)) {
            out.push(0x27);
            out.extend_from_slice(units);
            out.push(0x27);
        } else {
            out.extend_from_slice(units);
        }
    }
    let mut out = vec![relation.symbol()];
    part(&mut out, chars);
    if !extension.is_empty() {
        out.push(0x2f);
        part(&mut out, extension);
    }
    out
}

impl Entry {
    fn display(&self) -> Vec<u16> {
        display(self.relation, &self.chars, &self.extension)
    }
}

/// Reads entries one at a time, as the merge asks for them.
struct Parser<'a> {
    units: &'a [u16],
    at: usize,
}

impl Parser<'_> {
    /// The next entry, `None` at the end of the rules.
    fn next_entry(&mut self) -> Result<Option<Entry>, JavaException> {
        let units = self.units;
        let length = units.len();
        let mut relation = None;
        let mut chars: Vec<u16> = Vec::new();
        let mut extension = Vec::new();
        let mut in_extension = false;
        let mut in_quote = false;
        while self.at < length {
            let unit = units[self.at];
            if in_quote {
                if unit == 0x27 {
                    in_quote = false;
                } else if in_extension {
                    extension.push(unit);
                } else {
                    chars.push(unit);
                }
                self.at += 1;
                continue;
            }
            if is_whitespace(unit) {
                self.at += 1;
                continue;
            }
            if let Some(found) = Relation::of(unit) {
                if relation.is_some() {
                    break;
                }
                relation = Some(found);
                self.at += 1;
                continue;
            }
            if unit == 0x2f {
                in_extension = true;
                self.at += 1;
                continue;
            }
            if unit == 0x27 {
                in_quote = true;
                self.at += 1;
                let Some(&quoted) = units.get(self.at) else {
                    return Err(JavaException::string_index_out_of_bounds(format!(
                        "Index {} out of bounds for length {length}",
                        self.at
                    )));
                };
                if in_extension && !chars.is_empty() {
                    extension.push(quoted);
                } else {
                    chars.push(quoted);
                }
                self.at += 1;
                continue;
            }
            if relation.is_none() {
                let end = (self.at + 10).min(length);
                return Err(parse_error(&text(
                    "missing char (=,;<&) : ",
                    &units[self.at..end],
                )));
            }
            if is_unquoted_error(unit) {
                return Err(parse_error(&text(
                    &format!("Unquoted punctuation character : {unit:x}"),
                    &[],
                )));
            }
            if in_extension {
                extension.push(unit);
            } else {
                chars.push(unit);
            }
            self.at += 1;
        }
        let Some(relation) = relation else {
            return Ok(None);
        };
        if chars.is_empty() {
            let end = (self.at + 10).min(length);
            return Err(parse_error(&text(
                "missing chars (=,;<&): ",
                &units[self.at..end],
            )));
        }
        Ok(Some(Entry {
            relation,
            chars,
            extension,
        }))
    }
}

/// The merged list: entries linked in collation order, found by their
/// characters.
struct List {
    /// Every entry ever placed; removed ones stay as dead slots.
    nodes: Vec<Node>,
    /// The live slot of each character string.
    index: HashMap<Vec<u16>, usize>,
    /// The first and last live slots.
    head: Option<usize>,
    tail: Option<usize>,
}

struct Node {
    entry: Entry,
    previous: Option<usize>,
    next: Option<usize>,
}

impl List {
    fn find(&self, chars: &[u16]) -> Option<usize> {
        self.index.get(chars).copied()
    }

    /// The entry with `reset`'s characters and extension.
    fn find_exact(&self, reset: &Entry) -> Option<usize> {
        self.find(&reset.chars)
            .filter(|&slot| self.nodes[slot].entry.extension == reset.extension)
    }

    fn remove(&mut self, slot: usize) {
        let (previous, next) = (self.nodes[slot].previous, self.nodes[slot].next);
        match previous {
            Some(previous) => self.nodes[previous].next = next,
            None => self.head = next,
        }
        match next {
            Some(next) => self.nodes[next].previous = previous,
            None => self.tail = previous,
        }
        self.index.remove(&self.nodes[slot].entry.chars);
    }

    /// Places `entry` after `after` (at the end for `None`).
    fn insert(&mut self, entry: Entry, after: Option<usize>) -> usize {
        let slot = self.nodes.len();
        let next = match after {
            Some(after) => self.nodes[after].next,
            None => None,
        };
        let previous = if after.is_some() { after } else { self.tail };
        self.index.insert(entry.chars.clone(), slot);
        self.nodes.push(Node {
            entry,
            previous,
            next,
        });
        match previous {
            Some(previous) => self.nodes[previous].next = Some(slot),
            None => self.head = Some(slot),
        }
        match next {
            Some(next) => self.nodes[next].previous = Some(slot),
            None => self.tail = Some(slot),
        }
        slot
    }

    fn into_entries(self) -> Vec<Entry> {
        let mut nodes: Vec<Option<Node>> = self.nodes.into_iter().map(Some).collect();
        let mut out = Vec::with_capacity(self.index.len());
        let mut at = self.head;
        while let Some(slot) = at {
            let node = nodes[slot].take().expect("a live slot is visited once");
            at = node.next;
            out.push(node.entry);
        }
        out
    }
}

/// The merge state between entries.
struct Merge {
    list: List,
    /// The slot the next entry goes after; `None` until the first entry.
    point: Option<usize>,
    /// The entry before, and its slot when it is in the list (a reset has
    /// none).
    previous: Option<(Entry, Option<usize>)>,
    /// A reset waiting for the entry it positions.
    reset: Option<Entry>,
    /// Whether `previous` stands in for an entry that took a reset's rest:
    /// it is then found by its characters when the next entry comes.
    stand_in: bool,
}

impl Merge {
    fn previous_display(&self) -> Vec<u16> {
        self.previous
            .as_ref()
            .map(|(previous, _)| previous.display())
            .unwrap_or_default()
    }

    /// Merges one parsed entry.
    fn add(&mut self, entry: Entry) -> Result<(), JavaException> {
        if entry.relation == Relation::Reset {
            // A reset that another reset replaces still becomes the entry
            // before, so the second one never names the last entry.
            if let Some(replaced) = self.reset.replace(entry) {
                self.previous = Some((replaced, None));
                self.stand_in = false;
            }
            return Ok(());
        }
        if std::mem::take(&mut self.stand_in)
            && let Some((previous, slot)) = &mut self.previous
        {
            *slot = self.list.find(&previous.chars);
            if self.reset.is_none() {
                if slot.is_none() {
                    let shown = previous.display();
                    return Err(parse_error(&text("couldn't find last entry: ", &shown)));
                }
                self.point = *slot;
            }
        }
        // A reset is the entry before, unless it names the last entry
        // (characters and extension): then the rules go on from that entry.
        if let Some(reset) = &self.reset {
            let exact = self.list.find_exact(reset);
            let names_last = exact.is_some()
                && self
                    .previous
                    .as_ref()
                    .is_some_and(|(_, slot)| *slot == exact);
            if names_last {
                self.reset = None;
                self.point = exact;
            } else {
                self.previous = Some((reset.clone(), None));
            }
        }
        let same = self.previous.as_ref().is_some_and(|(previous, _)| {
            previous.chars == entry.chars && previous.extension == entry.extension
        });
        if same {
            if entry.relation == Relation::Identical {
                return Ok(());
            }
            let mut message = text("The entries ", &self.previous_display());
            message.extend(text(" and ", &entry.display()));
            message.extend(text(
                " are adjacent in the rules, but have conflicting strengths: A character can't be unequal to itself.",
                &[],
            ));
            return Err(parse_error(&message));
        }
        // The last entry of the list as it stands now.
        let last = self
            .list
            .tail
            .map(|tail| self.list.nodes[tail].entry.clone());
        // An earlier entry with the same characters leaves first; the entry
        // the new one goes after must survive that.
        if let Some(old) = self.list.find(&entry.chars) {
            if self.reset.is_none() && self.point == Some(old) {
                let shown = self.previous_display();
                return Err(parse_error(&text("couldn't find last entry: ", &shown)));
            }
            self.list.remove(old);
        }
        let mut extension = match self.reset.take() {
            Some(reset) => self.position_at(&reset)?,
            None => Vec::new(),
        };
        let excess = !extension.is_empty();
        extension.extend_from_slice(&entry.extension);
        let placed = Entry {
            relation: entry.relation,
            chars: entry.chars,
            extension,
        };
        let slot = self.list.insert(placed.clone(), self.point);
        self.point = Some(slot);
        self.previous = Some((placed, Some(slot)));
        // An entry that took a reset's rest and did not land at the end
        // leaves the list's former last entry as the entry before.
        if excess
            && self.list.tail != Some(slot)
            && let Some(last) = last
        {
            self.previous = Some((last, None));
            self.stand_in = true;
        }
        Ok(())
    }

    /// Points at the last entry in the list whose characters begin the
    /// reset's (whatever its extension; an exact match has no precedence);
    /// returns the characters past them.
    fn position_at(&mut self, reset: &Entry) -> Result<Vec<u16>, JavaException> {
        let mut at = self.list.tail;
        while let Some(slot) = at {
            let node = &self.list.nodes[slot];
            if let Some(rest) = reset.chars.strip_prefix(node.entry.chars.as_slice()) {
                self.point = Some(slot);
                return Ok(rest.to_vec());
            }
            at = node.previous;
        }
        Err(parse_error(&text("couldn't find: ", &reset.display())))
    }
}

/// Parses and merges `source` (pre-normalising it first).
pub(super) fn parse(source: &[u16]) -> Result<Rules, JavaException> {
    if source.is_empty() {
        return Err(parse_error(&text("Build rules empty.", &[])));
    }
    let units = prenormalize(source)?;
    let mut parser = Parser {
        units: &units,
        at: 0,
    };
    let mut merge = Merge {
        list: List {
            nodes: Vec::new(),
            index: HashMap::new(),
            head: None,
            tail: None,
        },
        point: None,
        previous: None,
        reset: None,
        stand_in: false,
    };
    while let Some(entry) = parser.next_entry()? {
        merge.add(entry)?;
    }
    // A final `@` or `!` (on more than one character) is a modifier; the
    // merge above still compared the characters with it.
    let mut rules = Rules {
        entries: merge.list.into_entries(),
        french: false,
        thai: false,
    };
    for entry in &mut rules.entries {
        if entry.chars.len() > 1 {
            match entry.chars.last() {
                Some(0x40) => {
                    rules.french = true;
                    entry.chars.pop();
                }
                Some(0x21) => {
                    rules.thai = true;
                    entry.chars.pop();
                }
                _ => {}
            }
        }
    }
    Ok(rules)
}
