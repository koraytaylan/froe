//! Function restrictions: a `function` property definition's value, and
//! the fields it is indexed under.
//!
//! `oak-search` 1.90.0 `FulltextDocumentMaker.indexFunctionRestrictions`,
//! between the null-check and the not-null-check markers:
//!
//! ```java
//! for (PropertyDefinition pd : indexingRule.getFunctionRestrictions()) {
//!     PropertyState functionValue = FunctionIndexProcessor.tryCalculateValue(path, state, pd.functionCode);
//!     if (functionValue != null) {
//!         if (pd.ordered) fieldAdded |= addTypedOrderedFields(fields, functionValue, pd.function, pd);
//!         fieldAdded |= addTypedFields(fields, functionValue, pd.function, pd);
//!     }
//! }
//! ```
//!
//! `FunctionIndexProcessor.tryCalculateValue` runs the Polish notation
//! (`function*lower*@name`, split on `*` as `String.split` does) from its
//! last token to its second on a stack: `@x` pushes property `x` (through
//! its ancestors when relative; `:localname`, `:name` and `:path` of the
//! document's path synthesized), any other token pops its argument —
//! `coalesce` two — and pushes what `calculateFunction` computes; an
//! absent value is the `EMPTY_PROPERTY_STATE` marker. What the stack
//! holds at the end is the value, `null` for the marker. A pop of an
//! empty stack — a property name holding `*` splits into tokens no
//! function knows — throws `NoSuchElementException`, which the maker
//! rethrows and the commit fails on.

use super::conversions;
use super::{DocumentMaker, DocumentState};
use crate::content::BinaryValue;
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::{PropertyType, PropertyValue};
use crate::index::lucene::documents::rules::IndexingRule;
use crate::index::{IndexError, IndexResult};

/// One stack slot.
enum Slot {
    /// `EMPTY_PROPERTY_STATE`.
    Empty,
    /// A property, and whether it is the stored one — whose `size(i)` is
    /// its record's byte length — or one `calculateFunction` created,
    /// whose `size(i)` is the length of its string form.
    Value {
        property: PropertyState,
        stored: bool,
    },
}

impl DocumentMaker<'_> {
    /// `indexFunctionRestrictions`.
    pub(super) fn index_function_restrictions(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &IndexingRule,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        for definition in &rule.function_restrictions {
            let Some(function) = &definition.function else {
                continue;
            };
            let Some(mut value) = calculate_value(node, path, function)? else {
                continue;
            };
            value.name.clone_from(function);
            if definition.ordered {
                self.index_ordered(node.provider(), &value, definition, state)?;
            }
            // `addTypedFields`: every value the definition's value pattern
            // includes, typed by the value's own type — whatever
            // `propertyIndex` says.
            self.index_typed(node.provider(), &value, definition, state)?;
        }
        Ok(())
    }
}

/// `FunctionIndexProcessor.tryCalculateValue(path, state, functionCode)`.
fn calculate_value(
    node: &NodeState<'_>,
    path: &str,
    function: &str,
) -> IndexResult<Option<PropertyState>> {
    let code = function_code(function);
    let mut stack: Vec<Slot> = Vec::new();
    for token in code.iter().skip(1).rev() {
        let slot = if let Some(name) = token.strip_prefix('@') {
            property_of(node, path, name)?
        } else {
            calculate_function(node, path, token, &mut stack)?
        };
        stack.push(slot);
    }
    match stack.pop() {
        Some(Slot::Value { property, .. }) => Ok(Some(property)),
        Some(Slot::Empty) => Ok(None),
        None => Err(empty_stack(path, function)),
    }
}

/// `getFunctionCode`: `functionDescription.split("\\*")`, trailing empty
/// strings dropped.
fn function_code(function: &str) -> Vec<&str> {
    let mut code: Vec<&str> = function.split('*').collect();
    while code.last().is_some_and(|token| token.is_empty()) {
        code.pop();
    }
    code
}

/// `ArrayDeque.pop` of an empty stack.
fn empty_stack(path: &str, function: &str) -> IndexError {
    IndexError::DocumentFailed {
        path: path.to_owned(),
        exception: "NoSuchElementException".to_owned(),
        details: format!("the function {function} pops an empty stack"),
    }
}

/// `getProperty(path, state, propertyName)`.
fn property_of(node: &NodeState<'_>, path: &str, name: &str) -> IndexResult<Slot> {
    let mut state = *node;
    let mut name = name;
    if depth(name) != 1 {
        let (parent, own) = match name.rfind('/') {
            Some(at) => (&name[..at], &name[at + 1..]),
            None => ("", name),
        };
        for element in parent.split('/').filter(|element| !element.is_empty()) {
            match state.child_node(element)? {
                Some(child) => state = child,
                None => return Ok(Slot::Empty),
            }
        }
        name = own;
    }
    let own_name = path.rsplit('/').next().unwrap_or("");
    let synthesized = match name {
        ":localname" => Some(
            own_name
                .split_once(':')
                .map_or(own_name, |(_, local)| local),
        ),
        ":name" => Some(own_name),
        ":path" => Some(path),
        _ => None,
    };
    if let Some(text) = synthesized {
        return Ok(Slot::Value {
            property: computed(
                vec![PropertyValue::String(text.to_owned())],
                PropertyType::String,
            ),
            stored: false,
        });
    }
    Ok(match state.property(name)? {
        Some(property) if count(&property) > 0 => Slot::Value {
            property,
            stored: true,
        },
        _ => Slot::Empty,
    })
}

/// `PathUtils.getDepth`: the number of elements.
fn depth(path: &str) -> usize {
    path.split('/')
        .filter(|element| !element.is_empty())
        .count()
}

/// `PropertyState.count()`.
fn count(property: &PropertyState) -> usize {
    match &property.values {
        PropertyValues::Single(_) => 1,
        PropertyValues::Multiple(values) => values.len(),
    }
}

/// A property `calculateFunction` creates: `PropertyStates.createProperty(
/// "value", …)`, single for one value and an array otherwise.
fn computed(mut values: Vec<PropertyValue>, property_type: PropertyType) -> PropertyState {
    let values = if values.len() == 1 {
        PropertyValues::Single(values.remove(0))
    } else {
        PropertyValues::Multiple(values)
    };
    PropertyState {
        name: "value".to_owned(),
        property_type,
        values,
    }
}

/// `calculateFunction(functionName, stack)`.
fn calculate_function(
    node: &NodeState<'_>,
    path: &str,
    function_name: &str,
    stack: &mut Vec<Slot>,
) -> IndexResult<Slot> {
    let mut argument = stack
        .pop()
        .ok_or_else(|| empty_stack(path, function_name))?;
    if function_name == "coalesce" {
        let second = stack
            .pop()
            .ok_or_else(|| empty_stack(path, function_name))?;
        if matches!(argument, Slot::Empty) {
            argument = second;
        }
    }
    let Slot::Value { property, stored } = argument else {
        return Ok(Slot::Empty);
    };
    let values: &[PropertyValue] = match &property.values {
        PropertyValues::Single(value) => std::slice::from_ref(value),
        PropertyValues::Multiple(values) => values,
    };
    let provider = node.provider();
    let mut results = Vec::with_capacity(values.len());
    let mut result_type = PropertyType::String;
    for (index, value) in values.iter().enumerate() {
        let text = || conversions::text_or_failure(provider, (path, &property.name), value);
        let result = match function_name {
            "lower" => PropertyValue::String(text()?.to_lowercase()),
            "upper" => PropertyValue::String(text()?.to_uppercase()),
            "coalesce" => PropertyValue::String(text()?),
            "length" => {
                result_type = PropertyType::Long;
                PropertyValue::Long(size(value, stored)?)
            }
            "first" => {
                if index > 0 {
                    break;
                }
                PropertyValue::String(text()?)
            }
            // `LOG.debug("Unknown function {}"); return null;`, which the
            // caller pushes as the empty marker.
            _ => return Ok(Slot::Empty),
        };
        results.push(result);
    }
    Ok(Slot::Value {
        property: computed(results, result_type),
        stored: false,
    })
}

/// `PropertyState.size(i)`: a stored binary's length, a stored value's
/// record length — its UTF-8 bytes — and a created value's string length
/// in UTF-16 units.
fn size(value: &PropertyValue, stored: bool) -> IndexResult<i64> {
    let length = match value {
        PropertyValue::Binary(BinaryValue::Inline { length, .. }) => {
            return Ok(i64::try_from(*length).unwrap_or(i64::MAX));
        }
        PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
            return Err(IndexError::Record(
                crate::Error::ExternalBinaryContentUnavailable {
                    blob_identifier: blob_identifier.clone(),
                },
            ));
        }
        other => {
            let text = other.as_text().unwrap_or_default();
            if stored {
                text.len()
            } else {
                text.encode_utf16().count()
            }
        }
    };
    Ok(i64::try_from(length).unwrap_or(i64::MAX))
}
