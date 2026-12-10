//! `java.text.RuleBasedCollator`: a built table plus a strength and a
//! decomposition mode, and `getCollationKey(source).toByteArray()`.
//! Written clean-room from the spec and the black-box probes; no JDK or
//! prior-port source consulted.
//!
//! Key layout (spec-java-collator §6.2, fitted to the WP9 probes): the
//! primaries, `0`, the secondaries, `0`, the tertiaries, and at `IDENTICAL`
//! `0` plus the normalised text, each a big-endian `char`. An element with a
//! primary adds `primary + 1`, `secondary + 1`, `tertiary + 1`; one without
//! adds its non-zero secondary and tertiary raised past the ignorable
//! counts. At `TERTIARY` and above the end marker -1 ends the key; below,
//! the strength mask turns it into an ordinary element.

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
        todo!()
    }
}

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
