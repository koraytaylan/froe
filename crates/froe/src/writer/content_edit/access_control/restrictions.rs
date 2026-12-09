//! Restrictions (`write-access-control.md` §2.6): the one restriction
//! provider in the image, `RestrictionProviderImpl`, with
//! `AbstractRestrictionProvider`'s creation, reading and validation.
//!
//! The repository level (a `null` path) supports no restriction at all. A
//! restriction's stored arity is its definition's, whichever of the two
//! maps the caller used; a stored property of another type is ignored when
//! read and refused when validated.

use std::collections::BTreeMap;

use crate::content::property::PropertyType;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};

/// A restriction set by name, compared as `RestrictionImpl.equals` does:
/// name, type and values.
pub(crate) type Restrictions = BTreeMap<String, TypedProperty>;

/// `GlobPattern.MAX_WILDCARD`.
const MAXIMUM_WILDCARDS: usize = 20;

/// Whether a policy or entry sits at the repository level (a `null` path)
/// or on a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PolicyLevel {
    /// The repository level, which supports no restriction.
    Repository,
    /// A node.
    Node,
}

/// One supported restriction: its name, its required type and arity.
struct Definition {
    name: &'static str,
    property_type: PropertyType,
    multiple: bool,
}

/// `RestrictionProviderImpl`'s definitions, none mandatory.
const DEFINITIONS: [Definition; 7] = [
    Definition {
        name: "rep:glob",
        property_type: PropertyType::String,
        multiple: false,
    },
    Definition {
        name: "rep:ntNames",
        property_type: PropertyType::Name,
        multiple: true,
    },
    Definition {
        name: "rep:prefixes",
        property_type: PropertyType::String,
        multiple: true,
    },
    Definition {
        name: "rep:itemNames",
        property_type: PropertyType::Name,
        multiple: true,
    },
    Definition {
        name: "rep:current",
        property_type: PropertyType::String,
        multiple: true,
    },
    Definition {
        name: "rep:globs",
        property_type: PropertyType::String,
        multiple: true,
    },
    Definition {
        name: "rep:subtrees",
        property_type: PropertyType::String,
        multiple: true,
    },
];

fn definition(name: &str) -> Option<&'static Definition> {
    DEFINITIONS
        .iter()
        .find(|definition| definition.name == name)
}

/// `createRestriction(path, name, value)` or `(path, name, values…)`: the
/// stored property, or the `AccessControlException`'s message.
pub(crate) fn create(
    level: PolicyLevel,
    name: &str,
    given: &TypedProperty,
) -> Result<TypedProperty, String> {
    if level == PolicyLevel::Repository {
        return Err("Unsupported restriction at null".to_owned());
    }
    let definition = definition(name).ok_or_else(|| format!("Unsupported restriction: {name}"))?;
    if given
        .values()
        .iter()
        .any(|value| value.property_type() != definition.property_type)
        || given.property_type() != definition.property_type
    {
        return Err(format!(
            "Unsupported restriction: Expected value of type {}",
            definition.property_type.jcr_name()
        ));
    }
    let values: Vec<TypedValue> = given.values().to_vec();
    if definition.multiple {
        Ok(TypedProperty::multiple(definition.property_type, values)
            .unwrap_or_else(|_| unreachable!("every value has the definition's type")))
    } else if values.len() == 1 {
        Ok(TypedProperty::single(
            values
                .into_iter()
                .next()
                .unwrap_or_else(|| unreachable!("one value")),
        ))
    } else {
        Err("Unsupported restriction: Expected single value.".to_owned())
    }
}

/// Whether a property of the restrictions tree is a restriction: not
/// `rep:principalName`, `rep:privileges`, a `jcr:` name or a hidden one.
fn is_restriction_property(name: &str) -> bool {
    name != "rep:principalName"
        && name != "rep:privileges"
        && !name.starts_with("jcr:")
        && !name.starts_with(':')
}

/// The restriction properties of a restrictions tree's `properties`.
fn restriction_properties(properties: &[(String, TypedProperty)]) -> Vec<&(String, TypedProperty)> {
    properties
        .iter()
        .filter(|(name, _)| is_restriction_property(name))
        .collect()
}

/// `readRestrictions(path, ace)` over the restrictions tree's properties:
/// the supported ones of the definition's type and arity; none at the
/// repository level.
pub(crate) fn read(level: PolicyLevel, properties: &[(String, TypedProperty)]) -> Restrictions {
    if level == PolicyLevel::Repository {
        return Restrictions::new();
    }
    restriction_properties(properties)
        .into_iter()
        .filter(|(name, property)| {
            definition(name).is_some_and(|definition| {
                definition.property_type == property.property_type()
                    && definition.multiple == property.is_multiple()
            })
        })
        .map(|(name, property)| (name.clone(), property.clone()))
        .collect()
}

/// `RestrictionProviderImpl.validateRestrictions(path, ace)` over the
/// restrictions tree's properties: the `AccessControlException`'s message
/// when it fails.
pub(crate) fn validate(
    level: PolicyLevel,
    properties: &[(String, TypedProperty)],
) -> Result<(), String> {
    let restrictions = restriction_properties(properties);
    if level == PolicyLevel::Repository {
        return if restrictions.is_empty() {
            Ok(())
        } else {
            Err("Restrictions not supported with 'null' path.".to_owned())
        };
    }
    for (name, property) in &restrictions {
        let definition =
            definition(name).ok_or_else(|| format!("Unsupported restriction: {name}"))?;
        if definition.property_type != property.property_type()
            || definition.multiple != property.is_multiple()
        {
            return Err(format!(
                "Invalid restriction type '{}'. Expected {}",
                property.property_type().jcr_name(),
                definition.property_type.jcr_name()
            ));
        }
    }
    for (name, property) in &restrictions {
        if name == "rep:glob" || name == "rep:globs" {
            for value in property.values() {
                if let TypedValue::String(glob) = value
                    && glob.chars().filter(|character| *character == '*').count()
                        > MAXIMUM_WILDCARDS
                {
                    return Err(format!(
                        "Number of wildcards in rep:glob exceeds allowed limit: {glob}"
                    ));
                }
            }
        }
    }
    Ok(())
}
