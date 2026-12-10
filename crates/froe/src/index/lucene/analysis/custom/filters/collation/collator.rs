//! `java.text.RuleBasedCollator`: built tables plus a strength and a
//! decomposition mode, and `getCollationKey(source).toByteArray()`.

use std::sync::Arc;

use super::super::super::error::JavaException;
use super::decomposition::{Decomposition, normalize};
use super::elements::{ElementIterator, NULL_ORDER};
use super::pattern::{IDENTICAL, SECONDARY, TERTIARY};
use super::tables::{Tables, build};

/// `RuleBasedCollator.COLLATIONKEYOFFSET`.
const KEY_OFFSET: i32 = 1;

/// A `RuleBasedCollator`.
#[derive(Clone, Debug)]
pub(crate) struct Collator {
    /// The built tables, shared between clones.
    tables: Arc<Tables>,
    /// `Collator.PRIMARY` to `Collator.IDENTICAL`.
    pub(crate) strength: i32,
    /// `Collator.getDecomposition()`.
    pub(crate) decomposition: Decomposition,
}

/// `RBCollationTables.reverse(result, from, to)`.
fn reverse(units: &mut [u16], from: usize, to: usize) {
    units[from..to].reverse();
}

impl Collator {
    /// `new RuleBasedCollator(rules)`: tertiary strength, canonical
    /// decomposition.
    pub(crate) fn from_rules(rules: &[u16]) -> Result<Self, JavaException> {
        Ok(Self::from_tables(
            Arc::new(build(rules)?),
            Decomposition::Canonical,
        ))
    }

    /// A collator over already built tables.
    pub(crate) fn from_tables(tables: Arc<Tables>, decomposition: Decomposition) -> Self {
        Self {
            tables,
            strength: TERTIARY,
            decomposition,
        }
    }

    /// `getCollationKey(source).toByteArray()`.
    pub(crate) fn key_bytes(&self, source: &[u16]) -> Result<Vec<u8>, JavaException> {
        let key = self.key(source)?;
        Ok(key.iter().flat_map(|unit| unit.to_be_bytes()).collect())
    }

    /// `getCollationKey(source)`'s key string.
    fn key(&self, source: &[u16]) -> Result<Vec<u16>, JavaException> {
        let tables = &*self.tables;
        let mut primary: Vec<u16> = Vec::new();
        let mut secondary: Vec<u16> = Vec::new();
        let mut tertiary: Vec<u16> = Vec::new();
        let compare_secondary = self.strength >= SECONDARY;
        let compare_tertiary = self.strength >= TERTIARY;
        let mut before_ignorables = 0;
        let mut cursor = ElementIterator::new(tables, self.strength, self.decomposition, source);
        loop {
            let order = cursor.next_order()?;
            if order == NULL_ORDER {
                break;
            }
            let secondary_order = i32::from(((order & 0xff00) >> 8) as i16);
            let tertiary_order = i32::from((order & 0xff) as i16);
            if (order as u32) >> 16 != 0 {
                primary.push((((order as u32) >> 16) as i32 + KEY_OFFSET) as u16);
                if compare_secondary {
                    if tables.french_secondary && before_ignorables < secondary.len() {
                        let length = secondary.len();
                        reverse(&mut secondary, before_ignorables, length);
                    }
                    secondary.push((secondary_order + KEY_OFFSET) as u16);
                    before_ignorables = secondary.len();
                }
                if compare_tertiary {
                    tertiary.push((tertiary_order + KEY_OFFSET) as u16);
                }
            } else {
                if compare_secondary && secondary_order != 0 {
                    let value =
                        secondary_order + i32::from(tables.max_secondary_order) + KEY_OFFSET;
                    secondary.push(value as u16);
                }
                if compare_tertiary && tertiary_order != 0 {
                    let value = tertiary_order + i32::from(tables.max_tertiary_order) + KEY_OFFSET;
                    tertiary.push(value as u16);
                }
            }
        }
        if tables.french_secondary {
            let length = secondary.len();
            if before_ignorables < length {
                reverse(&mut secondary, before_ignorables, length);
            }
            reverse(&mut secondary, 0, length);
        }
        primary.push(0);
        secondary.push(0);
        secondary.extend_from_slice(&tertiary);
        primary.extend_from_slice(&secondary);
        if self.strength == IDENTICAL {
            primary.push(0);
            primary.extend_from_slice(&normalize(source, self.decomposition));
        }
        Ok(primary)
    }
}
