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

use crate::query::engine::evaluate::concat;
use crate::query::model::ast::{Constraint, DynamicOperand};

/// A `PropertyExistenceImpl`: `[selector].[property] IS NOT NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Existence {
    /// `selectorName`.
    pub(super) selector_name: String,
    /// `propertyName`.
    pub(super) property_name: String,
}

impl Existence {
    /// The constraint the existence condition is.
    pub(super) fn constraint(&self) -> Constraint {
        Constraint::PropertyExistence {
            selector_name: self.selector_name.clone(),
            property_name: self.property_name.clone(),
        }
    }
}

/// `DynamicOperandImpl.getPropertyExistence()`.
fn operand_existence(operand: &DynamicOperand) -> Option<Existence> {
    match operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => (property_name != "*").then(|| Existence {
            selector_name: selector_name.clone(),
            property_name: property_name.clone(),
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

/// `ConstraintImpl.getPropertyExistenceConditions()`: `AND` the union,
/// `OR` the intersection (module docs, *Sets*).
pub(super) fn existence_conditions(constraint: &Constraint) -> Vec<Existence> {
    match constraint {
        Constraint::And(children) => {
            let mut out: Vec<Existence> = Vec::new();
            for child in children {
                for existence in existence_conditions(child) {
                    if !out.contains(&existence) {
                        out.push(existence);
                    }
                }
            }
            out
        }
        Constraint::Or(children) => {
            let mut result: Option<Vec<Existence>> = None;
            for child in children {
                let conditions = existence_conditions(child);
                result = Some(match result {
                    None => {
                        let mut first: Vec<Existence> = Vec::new();
                        for existence in conditions {
                            if !first.contains(&existence) {
                                first.push(existence);
                            }
                        }
                        first
                    }
                    Some(mut kept) => {
                        kept.retain(|existence| conditions.contains(existence));
                        kept
                    }
                });
            }
            result.unwrap_or_default()
        }
        Constraint::Comparison { operand1, .. } | Constraint::In { operand1, .. } => {
            operand_existence(operand1).into_iter().collect()
        }
        Constraint::PropertyExistence {
            selector_name,
            property_name,
        } => vec![Existence {
            selector_name: selector_name.clone(),
            property_name: property_name.clone(),
        }],
        Constraint::FullTextSearch {
            selector_name,
            relative_path,
            property_name: Some(property_name),
            ..
        } => {
            let full = match relative_path {
                Some(relative_path) => {
                    concat(relative_path, property_name).unwrap_or_else(|_| property_name.clone())
                }
                None => property_name.clone(),
            };
            vec![Existence {
                selector_name: selector_name.clone(),
                property_name: full,
            }]
        }
        _ => Vec::new(),
    }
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
