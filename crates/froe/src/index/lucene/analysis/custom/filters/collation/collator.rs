//! `java.text.RuleBasedCollator`: a built table plus a strength and a
//! decomposition mode, and `getCollationKey(source).toByteArray()`.
//! Written clean-room from the spec and the black-box probes; no JDK or
//! prior-port source consulted. `Collator::key` was rewritten separately
//! (inventory R23b, WP9 follow-up) from spec-java-collator §6.2 and the
//! probes in `tests/fixtures/clean-room/wp9-collator/` and
//! `wp9-collator-keys/`.
//!
//! Key layout: the primary weights, `0`, the secondary weights, `0`, the
//! tertiary weights, and at `IDENTICAL` `0` plus the normalised text, each
//! a big-endian UTF-16 unit. The elements are first masked to the strength
//! (below `TERTIARY` the end marker -1 so becomes an ordinary element; at
//! `TERTIARY` and above it ends the key). An element with a primary weight
//! gives `primary + 1`, `secondary + 1` and `tertiary + 1` (as 16-bit
//! units, so `0xffff + 1` is 0); a primary ignorable one gives only its
//! non-zero secondary and tertiary, raised past the counts of secondary and
//! tertiary entries before the first primary one. Under the French `@`
//! modifier the secondary level is read backwards, except that each run
//! of consecutive ignorable weights keeps its order.

use std::sync::Arc;

use super::super::super::error::JavaException;
use super::decomposition::{Decomposition, normalize};
use super::rules::{IDENTICAL, PRIMARY, SECONDARY, TERTIARY, parse};
use super::table::{NULL_ORDER, Table};

/// A `RuleBasedCollator`.
#[derive(Clone, Debug)]
pub(crate) struct Collator {
    /// The built table, shared between clones.
    table: Arc<Table>,
    /// `Collator.PRIMARY` to `Collator.IDENTICAL`.
    pub(crate) strength: i32,
    /// `Collator.getDecomposition()`.
    pub(crate) decomposition: Decomposition,
}

impl Collator {
    /// `new RuleBasedCollator(rules)`: tertiary strength, canonical
    /// decomposition.
    pub(crate) fn from_rules(rules: &[u16]) -> Result<Self, JavaException> {
        Ok(Self::from_table(
            Arc::new(build(rules)?),
            Decomposition::Canonical,
        ))
    }

    /// A collator over an already built table.
    pub(super) fn from_table(table: Arc<Table>, decomposition: Decomposition) -> Self {
        Self {
            table,
            strength: TERTIARY,
            decomposition,
        }
    }

    /// `getCollationKey(source).toByteArray()`.
    pub(crate) fn key_bytes(&self, source: &[u16]) -> Vec<u8> {
        self.key(source)
            .iter()
            .flat_map(|unit| unit.to_be_bytes())
            .collect()
    }

    /// `getCollationKey(source)`'s key string.
    pub(super) fn key(&self, source: &[u16]) -> Vec<u16> {
        let mask: u32 = match self.strength {
            PRIMARY => 0xffff_0000,
            SECONDARY => 0xffff_ff00,
            _ => 0xffff_ffff,
        };
        let ends_on_marker = self.strength >= TERTIARY;
        let mut levels = Levels::default();
        for element in self.table.elements(source, self.decomposition) {
            if element == NULL_ORDER && ends_on_marker {
                break;
            }
            levels.add(element & mask, &self.table);
        }
        if self.table.french {
            levels.french_order();
        }
        let mut key = levels.primary;
        key.push(0);
        if self.strength >= SECONDARY {
            key.extend(levels.secondary.iter().map(|(weight, _)| *weight));
        }
        key.push(0);
        if self.strength >= TERTIARY {
            key.extend(levels.tertiary);
        }
        if self.strength == IDENTICAL {
            key.push(0);
            key.extend(normalize(source, self.decomposition));
        }
        key
    }
}

/// Where a secondary weight came from: an element with a primary weight,
/// or a primary ignorable one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Origin {
    Based,
    Ignorable,
}

/// The three weight sequences of a key, built in one pass.
#[derive(Default)]
struct Levels {
    primary: Vec<u16>,
    secondary: Vec<(u16, Origin)>,
    tertiary: Vec<u16>,
}

impl Levels {
    /// Adds one (masked) element's weights.
    fn add(&mut self, element: u32, table: &Table) {
        // Weights are UTF-16 units: the sums wrap as `char` arithmetic.
        let weight = |value: u32| (value & 0xffff) as u16;
        let primary = element >> 16;
        let secondary = (element >> 8) & 0xff;
        let tertiary = element & 0xff;
        if primary != 0 {
            self.primary.push(weight(primary + 1));
            self.secondary.push((weight(secondary + 1), Origin::Based));
            self.tertiary.push(weight(tertiary + 1));
            return;
        }
        if secondary != 0 {
            let raised = secondary + table.max_secondary.unsigned_abs() + 1;
            self.secondary.push((weight(raised), Origin::Ignorable));
        }
        if tertiary != 0 {
            let raised = tertiary + table.max_tertiary.unsigned_abs() + 1;
            self.tertiary.push(weight(raised));
        }
    }

    /// French secondary ordering: the secondary level reads backwards, but
    /// a run of consecutive primary-ignorable weights keeps its own order
    /// (it moves as one block).
    fn french_order(&mut self) {
        self.secondary.reverse();
        for run in self
            .secondary
            .chunk_by_mut(|(_, left), (_, right)| left == right)
        {
            if run[0].1 == Origin::Ignorable {
                run.reverse();
            }
        }
    }
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod key_tests;

#[cfg(test)]
impl Collator {
    /// The collation elements of `source` under this decomposition.
    pub(super) fn table_elements(&self, source: &[u16]) -> Vec<u32> {
        self.table.elements(source, self.decomposition)
    }
}

/// Parses `rules` and builds their table.
pub(super) fn build(rules: &[u16]) -> Result<Table, JavaException> {
    Table::build(parse(rules)?)
}
