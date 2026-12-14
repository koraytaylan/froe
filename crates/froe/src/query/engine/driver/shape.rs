//! What a constraint is made of, as the engine asks before any row is
//! read: `ConstraintImpl.getPropertyExistenceConditions()`,
//! `getSelectors()`, `requiresFullTextIndex()` and
//! `containsUnfilteredFullTextCondition()`, with the dynamic operands'
//! `getPropertyExistence` and `getSelectors` (QE §4.2–§4.4), ported from
//! the `oak-core` `query/ast/` classes of Apache Jackrabbit Oak 1.90.0
//! (read at the tag).
//!
//! **Sets.** Oak's `getPropertyExistenceConditions()` and
//! `getSelectors()` are `HashSet`s. Their iteration order reaches the
//! filter only through `OrImpl.restrict`, whose `restrictProperty(p,
//! NOT_EQUAL, null)` calls go to different keys of a `HashMap` (or are
//! equal and deduplicated), and the selector through `restrictPushDown`,
//! whose pushed existence checks never throw and never stop a cursor;
//! neither outcome depends on the order, so a deduplicated list in
//! insertion order stands for each set.
//!
//! **Names.** A `PropertyExistenceImpl` of the statement is bound to the
//! query and normalises its name in `hashCode`, `equals` and `restrict`
//! (so an invalid one throws there); one derived from a comparison
//! (`getPropertyExistence`) or a full-text condition is created unbound
//! and keeps its name as written ([`Existence::bound`]). A `HashSet`
//! compares two conditions only when their hashes (each its own form)
//! agree, and then by the probing element's `equals`, which normalises
//! both names with its own query: a bound probe compares normal forms, a
//! derived probe the names as written ([`Existence::found_by`]).

use std::collections::HashMap;

use crate::hashing::utf16_string_hash;
use crate::query::QueryError;
use crate::query::engine::normalise::{OakNames, concat, normalize_property_name};
use crate::query::model::ast::{Constraint, DynamicOperand};
use crate::query::model::values::JavaText;

/// A `PropertyExistenceImpl`: `[selector].[property] IS NOT NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Existence {
    /// `selectorName`.
    pub(super) selector_name: String,
    /// `propertyName`, as written.
    pub(super) property_name: JavaText,
    /// Whether the condition is the statement's own, bound to the query
    /// (module docs, *Names*).
    pub(super) bound: bool,
    /// The name the condition hashes and restricts with: the Oak form
    /// when bound, as written otherwise.
    pub(super) key: JavaText,
}

impl Existence {
    /// A condition on `property_name` of `selector_name`.
    fn new(
        selector_name: &str,
        property_name: JavaText,
        bound: bool,
        names: &dyn OakNames,
    ) -> Result<Self, QueryError> {
        let key = if bound {
            normalize_property_name(&property_name, names)?
        } else {
            property_name.clone()
        };
        Ok(Self {
            selector_name: selector_name.to_owned(),
            property_name,
            bound,
            key,
        })
    }

    /// `hashCode()`: the selector's hash times 31 plus the name's, the
    /// name in the condition's own form.
    fn java_hash(&self) -> i32 {
        utf16_string_hash(&self.selector_name)
            .wrapping_mul(31)
            .wrapping_add(self.key.hash_code())
    }

    /// Whether a `HashSet` holding `known` finds it for `self` (the
    /// probing element of `add` or `contains`): equal hashes, then
    /// `self.equals(known)`, which reads both names through `self`'s
    /// `normalizePropertyName` — the normal forms when `self` is bound,
    /// the names as written when it is not.
    ///
    /// # Errors
    ///
    /// The `IllegalArgumentException` of `known`'s invalid name, read
    /// through a bound probe.
    fn found_by(&self, known: &Self, names: &dyn OakNames) -> Result<bool, QueryError> {
        if self.java_hash() != known.java_hash() || self.selector_name != known.selector_name {
            return Ok(false);
        }
        let theirs = if self.bound {
            normalize_property_name(&known.property_name, names)?
        } else {
            known.property_name.clone()
        };
        Ok(self.key == theirs)
    }

    /// The constraint the existence condition is.
    pub(super) fn constraint(&self) -> Constraint {
        Constraint::PropertyExistence {
            selector_name: self.selector_name.clone(),
            property_name: self.property_name.clone(),
        }
    }
}

/// `DynamicOperandImpl.getPropertyExistence()`: unbound.
fn operand_existence(operand: &DynamicOperand) -> Option<Existence> {
    match operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => (property_name != "*").then(|| Existence {
            selector_name: selector_name.clone(),
            property_name: property_name.clone(),
            bound: false,
            key: property_name.clone(),
        }),
        DynamicOperand::Length(inner)
        | DynamicOperand::LowerCase(inner)
        | DynamicOperand::UpperCase(inner)
        | DynamicOperand::First(inner) => operand_existence(inner),
        DynamicOperand::NodeName(_)
        | DynamicOperand::NodeLocalName(_)
        | DynamicOperand::Path(_)
        | DynamicOperand::Score(_)
        | DynamicOperand::Coalesce(..) => None,
    }
}

/// `DynamicOperandImpl.getSelectors()`, deduplicated.
fn operand_selectors(operand: &DynamicOperand, out: &mut Vec<String>) {
    match operand {
        DynamicOperand::PropertyValue { selector_name, .. }
        | DynamicOperand::NodeName(selector_name)
        | DynamicOperand::NodeLocalName(selector_name)
        | DynamicOperand::Path(selector_name)
        | DynamicOperand::Score(selector_name) => add_name(out, selector_name),
        DynamicOperand::Length(inner)
        | DynamicOperand::LowerCase(inner)
        | DynamicOperand::UpperCase(inner)
        | DynamicOperand::First(inner) => operand_selectors(inner, out),
        DynamicOperand::Coalesce(first, second) => {
            operand_selectors(first, out);
            operand_selectors(second, out);
        }
    }
}

fn add_name(out: &mut Vec<String>, name: &str) {
    if !out.iter().any(|known| known == name) {
        out.push(name.to_owned());
    }
}

/// `ConstraintImpl.getSelectors()`, deduplicated.
pub(super) fn constraint_selectors(constraint: &Constraint) -> Vec<String> {
    let mut out = Vec::new();
    collect_selectors(constraint, &mut out);
    out
}

fn collect_selectors(constraint: &Constraint, out: &mut Vec<String>) {
    match constraint {
        Constraint::And(children) | Constraint::Or(children) => {
            for child in children {
                collect_selectors(child, out);
            }
        }
        Constraint::Not(child) => collect_selectors(child, out),
        Constraint::Comparison { operand1, .. } | Constraint::In { operand1, .. } => {
            operand_selectors(operand1, out);
        }
        Constraint::PropertyExistence { selector_name, .. }
        | Constraint::PropertyInexistence { selector_name, .. }
        | Constraint::FullTextSearch { selector_name, .. }
        | Constraint::SameNode { selector_name, .. }
        | Constraint::ChildNode { selector_name, .. }
        | Constraint::DescendantNode { selector_name, .. } => add_name(out, selector_name),
        Constraint::Spellcheck { .. }
        | Constraint::Suggest { .. }
        | Constraint::Similar { .. }
        | Constraint::Native { .. } => {}
    }
}

enum Bucket {
    One(usize),
    Many(Vec<usize>),
}

/// Insertion-ordered `Existence` set deduplicated in `O(1)` amortized by
/// `(selector_name, java_hash)` bucket, calling [`Existence::found_by`] only
/// on bucket matches to preserve Oak's asymmetric `HashSet` equality and
/// `names` error behavior.
#[derive(Default)]
struct ExistenceSet {
    items: Vec<Existence>,
    buckets: HashMap<String, HashMap<i32, Bucket>>,
}

impl ExistenceSet {
    fn insert(&mut self, existence: Existence, names: &dyn OakNames) -> Result<(), QueryError> {
        let hash = existence.java_hash();
        let selector_buckets = self
            .buckets
            .entry(existence.selector_name.clone())
            .or_default();
        match selector_buckets.get(&hash) {
            None => {
                let idx = self.items.len();
                self.items.push(existence);
                selector_buckets.insert(hash, Bucket::One(idx));
                return Ok(());
            }
            Some(Bucket::One(idx)) => {
                if existence.found_by(&self.items[*idx], names)? {
                    return Ok(());
                }
            }
            Some(Bucket::Many(indices)) => {
                for &idx in indices {
                    if existence.found_by(&self.items[idx], names)? {
                        return Ok(());
                    }
                }
            }
        }
        let idx = self.items.len();
        self.items.push(existence);
        match selector_buckets.get_mut(&hash) {
            Some(bucket @ Bucket::One(_)) => {
                let Bucket::One(first) = *bucket else {
                    unreachable!();
                };
                *bucket = Bucket::Many(vec![first, idx]);
            }
            Some(Bucket::Many(indices)) => indices.push(idx),
            None => unreachable!(),
        }
        Ok(())
    }

    fn contains(&self, probe: &Existence, names: &dyn OakNames) -> Result<bool, QueryError> {
        let Some(selector_buckets) = self.buckets.get(&probe.selector_name) else {
            return Ok(false);
        };
        match selector_buckets.get(&probe.java_hash()) {
            None => Ok(false),
            Some(Bucket::One(idx)) => probe.found_by(&self.items[*idx], names),
            Some(Bucket::Many(indices)) => {
                for &idx in indices {
                    if probe.found_by(&self.items[idx], names)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }
}

/// `ConstraintImpl.getPropertyExistenceConditions()`: `AND` the union,
/// `OR` the intersection (module docs, *Sets*).
///
/// # Errors
///
/// The `IllegalArgumentException` of a bound condition's invalid name.
pub(super) fn existence_conditions(
    constraint: &Constraint,
    names: &dyn OakNames,
) -> Result<Vec<Existence>, QueryError> {
    let mut set = ExistenceSet::default();
    collect_existence_into(constraint, names, &mut set)?;
    Ok(set.items)
}

fn collect_existence_into(
    root: &Constraint,
    names: &dyn OakNames,
    out: &mut ExistenceSet,
) -> Result<(), QueryError> {
    let mut pending = vec![root];
    while let Some(constraint) = pending.pop() {
        match constraint {
            Constraint::And(children) => {
                pending.extend(children.iter().rev());
            }
            Constraint::Or(children) => {
                let mut result: Option<Vec<Existence>> = None;
                for child in children {
                    let conditions = existence_conditions(child, names)?;
                    result = Some(match result {
                        None => conditions,
                        Some(kept) => {
                            let mut other_set = ExistenceSet::default();
                            for item in conditions {
                                other_set.insert(item, names)?;
                            }
                            let mut retained = Vec::with_capacity(kept.len());
                            for existence in kept {
                                if other_set.contains(&existence, names)? {
                                    retained.push(existence);
                                }
                            }
                            retained
                        }
                    });
                }
                for existence in result.unwrap_or_default() {
                    out.insert(existence, names)?;
                }
            }
            Constraint::Comparison { operand1, .. } | Constraint::In { operand1, .. } => {
                if let Some(existence) = operand_existence(operand1) {
                    out.insert(existence, names)?;
                }
            }
            Constraint::PropertyExistence {
                selector_name,
                property_name,
            } => {
                out.insert(
                    Existence::new(selector_name, property_name.clone(), true, names)?,
                    names,
                )?;
            }
            Constraint::FullTextSearch {
                selector_name,
                relative_path,
                property_name: Some(property_name),
                ..
            } => {
                let full = match relative_path {
                    Some(relative_path) => concat(relative_path, property_name)
                        .unwrap_or_else(|_| property_name.clone()),
                    None => property_name.clone(),
                };
                out.insert(Existence::new(selector_name, full, false, names)?, names)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// `ConstraintImpl.requiresFullTextIndex()`.
pub(super) fn requires_full_text_index(constraint: &Constraint) -> bool {
    match constraint {
        Constraint::And(children) | Constraint::Or(children) => {
            children.iter().any(requires_full_text_index)
        }
        Constraint::Not(child) => requires_full_text_index(child),
        Constraint::FullTextSearch { .. }
        | Constraint::Spellcheck { .. }
        | Constraint::Suggest { .. }
        | Constraint::Similar { .. }
        | Constraint::Native { .. } => true,
        _ => false,
    }
}

/// `ConstraintImpl.containsUnfilteredFullTextCondition()`: a full-text
/// condition no index can apply — under `NOT`, or beside a plain
/// condition in an `OR`.
pub(super) fn contains_unfiltered_full_text(constraint: &Constraint) -> bool {
    match constraint {
        Constraint::And(children) => children.iter().any(contains_unfiltered_full_text),
        Constraint::Or(children) => {
            let (mut full_text, mut plain) = (false, false);
            for child in children {
                if contains_unfiltered_full_text(child) {
                    return true;
                }
                if requires_full_text_index(child) {
                    full_text = true;
                } else {
                    plain = true;
                }
                if full_text && plain {
                    return true;
                }
            }
            false
        }
        Constraint::Not(child) => {
            contains_unfiltered_full_text(child) || requires_full_text_index(child)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::query::model::ast::{Operator, StaticOperand};
    use crate::query::model::values::{PropertyType, PropertyValue, Value};

    struct IdentityNames;

    impl OakNames for IdentityNames {
        fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError> {
            Ok(path.clone())
        }
    }

    fn balanced_and_tree(depth: u32, next_id: &mut usize) -> Constraint {
        if depth == 0 {
            let id = *next_id;
            *next_id += 1;
            return Constraint::Comparison {
                operand1: DynamicOperand::PropertyValue {
                    selector_name: "s".to_owned(),
                    property_name: JavaText::from(format!("p_{id}")),
                    property_type: None,
                },
                operator: Operator::Equal,
                operand2: StaticOperand::Literal(PropertyValue::single(
                    PropertyType::Long,
                    Value::Long(1),
                )),
            };
        }
        Constraint::And(vec![
            balanced_and_tree(depth - 1, next_id),
            balanced_and_tree(depth - 1, next_id),
        ])
    }

    #[test]
    fn existence_conditions_handles_balanced_depth_15_and_tree_linearly() {
        let mut next_id = 0usize;
        let tree = balanced_and_tree(15, &mut next_id);
        assert_eq!(next_id, 32_768);

        let started = Instant::now();
        let result = existence_conditions(&tree, &IdentityNames).expect("succeeds");
        let elapsed = started.elapsed();

        assert!(
            elapsed.as_secs_f64() < 1.0,
            "32,768-leaf existence_conditions took {elapsed:?}"
        );
        assert_eq!(result.len(), 32_768);
        assert_eq!(result[0].property_name, "p_0");
        assert_eq!(result[32_767].property_name, "p_32767");
    }
}
