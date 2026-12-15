//! Preflight the expanded alternative while its members are still references.
//! A shared subtree costs its full weight for *each* occurrence in the result.

use std::num::Saturating as Bytes;

use crate::query::QueryError;
use crate::query::model::ast::{Constraint, JavaString, Query, Source, StaticOperand, Union};
use crate::query::model::values::Value;

use super::{Key, Node};

/// Conservative estimate of retained AST and statement bytes. Leave room
/// for the original statement, conversion tables and subsequent planning.
const MAX_COPY_BYTES: usize = 64 * 1024 * 1024;

pub(super) fn check(
    query: &Query,
    members: &[Key<'_>],
    retained_units: usize,
) -> Result<(), QueryError> {
    let mut total = shared_bytes(query, retained_units) * Bytes(members.len());
    for member in members {
        total += member_bytes(&member.node);
        if total.0 > MAX_COPY_BYTES {
            return Err(QueryError::refused(
                "R-query-heap",
                format!(
                    "the OR to UNION alternative exceeds the {MAX_COPY_BYTES}-byte copy budget"
                ),
            ));
        }
    }
    Ok(())
}

/// One query and its enclosing union, including both copies of ORDER BY.
/// The union already contains the inline query and source. Charge only the
/// statement prefix and suffix retained by the cut, never the original OR.
fn shared_bytes(query: &Query, retained_units: usize) -> Bytes<usize> {
    let mut bytes = Bytes(size_of::<Union>()) + Bytes(retained_units) * Bytes(6);
    bytes += Bytes(size_of_val(query.columns.as_slice()));
    for column in &query.columns {
        bytes += Bytes(column.selector_name.len());
        // JavaText keeps UTF-8 and, for unpaired surrogates, UTF-16 too.
        bytes += Bytes(column.property_name.lossy().len()) * Bytes(3);
        bytes += Bytes(column.column_name.lossy().len()) * Bytes(3);
    }
    bytes += source_bytes(&query.source);
    // An empty statement takes its cut from the member's own rendered query.
    if query.statement.is_empty() {
        bytes *= Bytes(6);
    }
    bytes += Bytes(size_of_val(query.orderings.as_slice())) * Bytes(2);
    for ordering in &query.orderings {
        bytes += Bytes(ordering.operand.work_units()) * Bytes(32);
    }
    let options = &query.options;
    bytes += Bytes(size_of_val(options.prefetch.as_slice()));
    for name in options
        .prefetch
        .iter()
        .chain(&options.index_name)
        .chain(&options.index_tag)
    {
        bytes += Bytes(name.len());
    }
    bytes
}

fn source_bytes(source: &Source) -> Bytes<usize> {
    match source {
        Source::Join(join) => {
            // The rendered condition contains all of its strings.
            Bytes(size_of_val(join.as_ref()))
                + Bytes(join.condition.java_text().lossy().len())
                + source_bytes(&join.left)
                + source_bytes(&join.right)
        }
        Source::Selector(selector) => {
            let mut bytes = Bytes(selector.node_type.len())
                + Bytes(selector.selector_name.len())
                + Bytes(selector.node_type_name.as_ref().map_or(0, String::len));
            for types in [
                &selector.supertypes,
                &selector.primary_types,
                &selector.mixin_types,
            ] {
                if !types.is_empty() {
                    // Allow for the initial 16 slots and the table's growth,
                    // including tree slots and the entries' String headers.
                    bytes += Bytes(types.len().max(6)) * Bytes(512);
                    for name in types.iter() {
                        bytes += Bytes(name.len());
                    }
                }
            }
            bytes
        }
    }
}

fn member_bytes(node: &Node<'_>) -> Bytes<usize> {
    match node {
        Node::Tree(constraint) => constraint_bytes(constraint),
        Node::And(and) => {
            Bytes(size_of::<Constraint>())
                + and
                    .items
                    .iter()
                    .fold(Bytes(0), |sum, item| sum + member_bytes(item))
        }
    }
}

fn constraint_bytes(constraint: &Constraint) -> Bytes<usize> {
    let mut bytes = Bytes(size_of::<Constraint>());
    match constraint {
        Constraint::And(children) | Constraint::Or(children) => {
            for child in children {
                bytes += constraint_bytes(child);
            }
        }
        Constraint::Not(child) => bytes += constraint_bytes(child),
        leaf => {
            // Allow for quoted text (including doubled delimiters), both
            // JavaText encodings, and nested boxed dynamic operands.
            bytes += Bytes(leaf.work_units()) * Bytes(16);
            match leaf {
                Constraint::In { operand2, .. } => {
                    bytes += Bytes(size_of_val(operand2.as_slice()));
                    for value in operand2 {
                        bytes += literal_bytes(value);
                    }
                }
                Constraint::Comparison { operand2, .. }
                | Constraint::FullTextSearch {
                    expression: operand2,
                    ..
                }
                | Constraint::Spellcheck {
                    expression: operand2,
                    ..
                }
                | Constraint::Suggest {
                    expression: operand2,
                    ..
                }
                | Constraint::Native {
                    expression: operand2,
                    ..
                }
                | Constraint::Similar {
                    path_expression: operand2,
                    ..
                } => bytes += literal_bytes(operand2),
                _ => {}
            }
        }
    }
    bytes
}

fn literal_bytes(operand: &StaticOperand) -> Bytes<usize> {
    let (StaticOperand::Literal(value) | StaticOperand::Cast { value, .. }) = operand else {
        return Bytes(0);
    };
    let mut bytes = Bytes(size_of_val(value.values.as_slice()));
    for item in &value.values {
        // work_units uses a fixed numeric weight, but decimals own their digits.
        if let Value::Decimal(decimal) = item {
            bytes += Bytes(decimal.to_string().len()) * Bytes(8);
        }
    }
    bytes
}
