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
//! and keeps its name as written ([`Existence::bound`]). Two conditions
//! are the same when their names, so read, are; a bound condition and a
//! derived one whose name only its normal form makes equal are kept
//! apart (Oak's `HashSet` would compare them by the probing element's
//! own form).

use crate::query::QueryError;
use crate::query::engine::evaluate::concat;
use crate::query::engine::normalise::{OakNames, normalize_property_name};
use crate::query::model::ast::{Constraint, DynamicOperand};

/// A `PropertyExistenceImpl`: `[selector].[property] IS NOT NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Existence {
    /// `selectorName`.
    pub(super) selector_name: String,
    /// `propertyName`, as written.
    pub(super) property_name: String,
    /// Whether the condition is the statement's own, bound to the query
    /// (module docs, *Names*).
    pub(super) bound: bool,
    /// The name the condition hashes and restricts with: the Oak form
    /// when bound, as written otherwise.
    pub(super) key: String,
}

impl Existence {
    /// A condition on `property_name` of `selector_name`.
    fn new(
        selector_name: &str,
        property_name: String,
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

    /// `equals`: the same selector and key.
    fn same(&self, other: &Self) -> bool {
        self.selector_name == other.selector_name && self.key == other.key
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
    let add = |out: &mut Vec<Existence>, existence: Existence| {
        if !out.iter().any(|known| known.same(&existence)) {
            out.push(existence);
        }
    };
    Ok(match constraint {
        Constraint::And(children) => {
            let mut out: Vec<Existence> = Vec::new();
            for child in children {
                for existence in existence_conditions(child, names)? {
                    add(&mut out, existence);
                }
            }
            out
        }
        Constraint::Or(children) => {
            let mut result: Option<Vec<Existence>> = None;
            for child in children {
                let conditions = existence_conditions(child, names)?;
                result = Some(match result {
                    None => {
                        let mut first: Vec<Existence> = Vec::new();
                        for existence in conditions {
                            add(&mut first, existence);
                        }
                        first
                    }
                    Some(mut kept) => {
                        kept.retain(|existence| {
                            conditions.iter().any(|other| other.same(existence))
                        });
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
        } => vec![Existence::new(
            selector_name,
            property_name.clone(),
            true,
            names,
        )?],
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
            vec![Existence::new(selector_name, full, false, names)?]
        }
        _ => Vec::new(),
    })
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
