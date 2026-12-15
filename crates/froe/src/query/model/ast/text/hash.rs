use crate::java_hash::{GenericJavaHashSet, JavaHashed};
use crate::query::model::values::{BinaryReference, JavaText, PropertyValue, Value};

use super::super::{Constraint, DynamicOperand, StaticOperand};
#[cfg(test)]
use super::work;
use super::{JavaSink, JavaString, JavaTextSink};

/// Streaming `java.lang.String::hashCode` over UTF-16 code units.
#[derive(Default)]
struct Utf16Hasher(i32);

impl Utf16Hasher {
    #[inline]
    fn push_unit(&mut self, unit: u16) {
        self.0 = self.0.wrapping_mul(31).wrapping_add(i32::from(unit));
    }
}

impl JavaTextSink for Utf16Hasher {
    #[inline]
    fn push(&mut self, character: char) {
        let mut buffer = [0_u16; 2];
        for &unit in &*character.encode_utf16(&mut buffer) {
            self.push_unit(unit);
        }
    }

    #[inline]
    fn push_str(&mut self, text: &str) {
        for unit in text.encode_utf16() {
            self.push_unit(unit);
        }
    }

    #[inline]
    fn push_text(&mut self, text: &JavaText) {
        if let Some(text) = text.as_str() {
            self.push_str(text);
        } else {
            self.push_units(&text.units());
        }
    }

    #[inline]
    fn push_units(&mut self, units: &[u16]) {
        for &unit in units {
            self.push_unit(unit);
        }
    }
}

/// Streaming 64-bit FNV-1a over UTF-16 code units, finalised with `SplitMix64`.
pub(super) struct StrongUtf16Hasher(u64);

impl Default for StrongUtf16Hasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl StrongUtf16Hasher {
    #[inline]
    fn push_unit(&mut self, unit: u16) {
        self.0 ^= u64::from(unit & 0xff);
        self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        self.0 ^= u64::from(unit >> 8);
        self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
    }

    #[inline]
    pub(super) fn finish(self) -> u64 {
        let mut x = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
}

impl JavaTextSink for StrongUtf16Hasher {
    #[inline]
    fn push(&mut self, character: char) {
        let mut buffer = [0_u16; 2];
        for &unit in &*character.encode_utf16(&mut buffer) {
            self.push_unit(unit);
        }
    }

    #[inline]
    fn push_str(&mut self, text: &str) {
        for unit in text.encode_utf16() {
            self.push_unit(unit);
        }
    }

    #[inline]
    fn push_text(&mut self, text: &JavaText) {
        if let Some(text) = text.as_str() {
            self.push_str(text);
        } else {
            self.push_units(&text.units());
        }
    }

    #[inline]
    fn push_units(&mut self, units: &[u16]) {
        for &unit in units {
            self.push_unit(unit);
        }
    }
}

/// Strong 64-bit collision-resistant hash over `operand`'s UTF-16 text
/// representation, distinguishing Java `hashCode()` collisions such as
/// `("Aa"|"BB")^k`.
pub(super) fn operand_strong_hash(operand: &StaticOperand) -> u64 {
    let mut hasher = StrongUtf16Hasher::default();
    operand.write_sink(&mut hasher);
    hasher.finish()
}

fn java_text_len(text: &JavaText) -> usize {
    match text.as_str() {
        Some(s) => s.len(),
        None => text.units().len(),
    }
}

fn property_value_work_units(value: &PropertyValue) -> usize {
    let mut total = 1usize;
    for item in &value.values {
        total = total.saturating_add(match item {
            Value::String(text) => java_text_len(text),
            Value::Date(text) | Value::StoredDecimal(text) => text.len(),
            Value::Binary(BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes)) => {
                bytes.len()
            }
            Value::Binary(BinaryReference::StoredExternal {
                blob_identifier, ..
            }) => blob_identifier.len(),
            Value::Binary(BinaryReference::Stored(_))
            | Value::Long(_)
            | Value::Double(_)
            | Value::Decimal(_)
            | Value::Boolean(_) => 8,
        });
    }
    total
}

/// Estimates the text-comparison work of `operand` without allocating.
pub(super) fn static_operand_work_units(operand: &StaticOperand) -> usize {
    match operand {
        StaticOperand::Literal(value) | StaticOperand::Cast { value, .. } => {
            property_value_work_units(value)
        }
        StaticOperand::BindVariable(name) => name.len().max(1),
    }
}

pub(super) fn dynamic_operand_work_units(operand: &DynamicOperand) -> usize {
    let mut total = 0usize;
    let mut pending = vec![operand];
    while let Some(current) = pending.pop() {
        match current {
            DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                ..
            } => {
                total = total
                    .saturating_add(selector_name.len())
                    .saturating_add(java_text_len(property_name))
                    .saturating_add(4);
            }
            DynamicOperand::Length(inner)
            | DynamicOperand::LowerCase(inner)
            | DynamicOperand::UpperCase(inner)
            | DynamicOperand::First(inner) => {
                total = total.saturating_add(6);
                pending.push(inner);
            }
            DynamicOperand::Coalesce(first, second) => {
                total = total.saturating_add(8);
                pending.push(second);
                pending.push(first);
            }
            DynamicOperand::NodeName(selector)
            | DynamicOperand::NodeLocalName(selector)
            | DynamicOperand::Path(selector)
            | DynamicOperand::Score(selector) => {
                total = total.saturating_add(selector.len()).saturating_add(8);
            }
        }
    }
    total
}

fn leaf_constraint_work_units(constraint: &Constraint) -> usize {
    match constraint {
        Constraint::Comparison {
            operand1, operand2, ..
        } => 3usize
            .saturating_add(dynamic_operand_work_units(operand1))
            .saturating_add(static_operand_work_units(operand2)),
        Constraint::In { operand1, operand2 } => operand2.iter().fold(
            4usize.saturating_add(dynamic_operand_work_units(operand1)),
            |acc, value| acc.saturating_add(static_operand_work_units(value)),
        ),
        Constraint::PropertyExistence {
            selector_name,
            property_name,
        }
        | Constraint::PropertyInexistence {
            selector_name,
            property_name,
        } => selector_name
            .len()
            .saturating_add(java_text_len(property_name))
            .saturating_add(12),
        Constraint::FullTextSearch {
            selector_name,
            relative_path,
            property_name,
            expression,
            ..
        } => selector_name
            .len()
            .saturating_add(relative_path.as_ref().map_or(0, java_text_len))
            .saturating_add(property_name.as_ref().map_or(0, java_text_len))
            .saturating_add(static_operand_work_units(expression))
            .saturating_add(12),
        Constraint::SameNode {
            selector_name,
            path,
        }
        | Constraint::ChildNode {
            selector_name,
            path,
        }
        | Constraint::DescendantNode {
            selector_name,
            path,
        } => selector_name
            .len()
            .saturating_add(java_text_len(path))
            .saturating_add(12),
        Constraint::Spellcheck {
            selector_name,
            expression,
        }
        | Constraint::Suggest {
            selector_name,
            expression,
        } => selector_name
            .len()
            .saturating_add(static_operand_work_units(expression))
            .saturating_add(12),
        Constraint::Native {
            selector_name,
            language,
            expression,
        } => selector_name
            .len()
            .saturating_add(language.len())
            .saturating_add(static_operand_work_units(expression))
            .saturating_add(12),
        Constraint::Similar {
            selector_name,
            property_name,
            path_expression,
        } => selector_name
            .len()
            .saturating_add(property_name.as_ref().map_or(0, java_text_len))
            .saturating_add(static_operand_work_units(path_expression))
            .saturating_add(12),
        Constraint::And(_) | Constraint::Or(_) | Constraint::Not(_) => 1,
    }
}

/// Iterative estimate of `constraint`'s rendered text size for proportional
/// comparison-work accounting.
pub(super) fn constraint_work_units(constraint: &Constraint) -> usize {
    let mut total = 0usize;
    let mut pending = vec![constraint];
    while let Some(current) = pending.pop() {
        match current {
            Constraint::And(children) | Constraint::Or(children) => {
                total = total.saturating_add(children.len().max(1));
                pending.extend(children);
            }
            Constraint::Not(child) => {
                total = total.saturating_add(4);
                pending.push(child);
            }
            leaf => total = total.saturating_add(leaf_constraint_work_units(leaf)),
        }
    }
    total
}

/// `ConstraintImpl` as a key of a Java hash collection (the type's docs):
///
/// * `AndImpl`/`OrImpl`: `List.hashCode()` of the children; equal only to
///   the same class with `List.equals` children;
/// * `InImpl`: `operand1.hashCode()`; equal only to an `InImpl` with an
///   equal `operand1` and an equal `HashSet` of `operand2`;
/// * every other: `toString().hashCode()`; equal to any constraint of the
///   same text — an `AndImpl` or `OrImpl` included, since `equals` runs on
///   the receiver's class (`self` is Java's receiver).
///
/// Not `Comparable`: tree-slot ties follow the identity-hash decision
/// (plan 0013 STATUS), with `java_hash`'s one order.
impl JavaHashed for Constraint {
    fn java_hash_code(&self) -> i32 {
        #[cfg(test)]
        work::tick();
        match self {
            Self::And(children) | Self::Or(children) => list_hash_code(children),
            Self::In { operand1, .. } => operand1.java_hash_code(),
            // `PropertyExistenceImpl`/`PropertyInexistenceImpl.hashCode()`:
            // `selectorName.hashCode() * 31 + pn.hashCode()`, `pn` the
            // property name as `normalizePropertyName` gives it (the name
            // itself before `init`); equality stays `toString` equality.
            Self::PropertyExistence {
                selector_name,
                property_name,
            }
            | Self::PropertyInexistence {
                selector_name,
                property_name,
            } => crate::hashing::utf16_string_hash(selector_name)
                .wrapping_mul(31)
                .wrapping_add(property_name.hash_code()),
            _ => {
                let mut hasher = Utf16Hasher::default();
                self.write_sink(&mut hasher);
                hasher.0
            }
        }
    }

    fn java_equals(&self, other: &Self) -> bool {
        #[cfg(test)]
        work::tick();
        match (self, other) {
            (Self::And(mine), Self::And(theirs)) | (Self::Or(mine), Self::Or(theirs)) => {
                list_equals(mine, theirs)
            }
            (
                Self::In {
                    operand1: mine,
                    operand2: my_values,
                },
                Self::In {
                    operand1: theirs,
                    operand2: their_values,
                },
            ) => mine.java_equals(theirs) && hash_sets_equal(my_values, their_values),
            // `AndImpl`, `OrImpl` and `InImpl` equal only their own class.
            (Self::And(_) | Self::Or(_) | Self::In { .. }, _) => false,
            _ => self.java_text() == other.java_text(),
        }
    }
}

/// `List.hashCode()`: `31 * h + e.hashCode()` from 1.
fn list_hash_code(children: &[Constraint]) -> i32 {
    children.iter().fold(1i32, |hash, child| {
        hash.wrapping_mul(31).wrapping_add(child.java_hash_code())
    })
}

/// `List.equals`: the same length and `mine[i].equals(theirs[i])`.
fn list_equals(mine: &[Constraint], theirs: &[Constraint]) -> bool {
    mine.len() == theirs.len()
        && mine
            .iter()
            .zip(theirs)
            .all(|(mine, theirs)| mine.java_equals(theirs))
}

/// Borrowed wrapper for `StaticOperand` inside `GenericJavaHashSet` so
/// `hash_sets_equal` checks set equality without cloning operands.
#[derive(Clone, Copy)]
struct StaticOperandRef<'a>(&'a StaticOperand);

impl JavaHashed for StaticOperandRef<'_> {
    fn java_hash_code(&self) -> i32 {
        self.0.java_hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.0.java_equals(other.0)
    }

    fn java_compare_to(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.0.java_compare_to(other.0)
    }
}

/// `new HashSet<>(mine).equals(new HashSet<>(theirs))`
/// (`AbstractSet.equals`): the same size, and the first set contains
/// every element of the second.
fn hash_sets_equal(mine: &[StaticOperand], theirs: &[StaticOperand]) -> bool {
    if mine.is_empty() && theirs.is_empty() {
        return true;
    }
    if mine.is_empty() || theirs.is_empty() {
        return false;
    }
    let mine = GenericJavaHashSet::copy_of_collection(mine.iter().map(StaticOperandRef));
    let theirs = GenericJavaHashSet::copy_of_collection(theirs.iter().map(StaticOperandRef));
    mine.len() == theirs.len() && theirs.iter().all(|value| mine.contains(value))
}

/// `DynamicOperandImpl` as a key: `toString().hashCode()`, equal when the
/// texts are. Not `Comparable` (the identity-hash decision applies).
impl JavaHashed for DynamicOperand {
    fn java_hash_code(&self) -> i32 {
        let mut hasher = Utf16Hasher::default();
        self.write_sink(&mut hasher);
        hasher.0
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.java_text() == other.java_text()
    }
}
