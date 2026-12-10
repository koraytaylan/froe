//! `NameValidator` (specification §5.3): every added property name, every
//! added child name, and every `NAME` and `PATH` value added or changed —
//! the whole of an arrived subtree included — must be a valid JCR name in a
//! registered namespace.

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::error::Result;
use crate::index::strict_strings;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::problem::{EditError, EditResult};

pub(crate) struct NameValidator {
    prefixes: Vec<String>,
}

fn violation(path: &ContentPath, code: u32, message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        "NameValidator",
        path.as_str(),
        format!("name {code}: {message}"),
    )
}

/// `Namespaces.isValidLocalName` with the default system properties.
pub(crate) fn is_valid_local_name(local: &str) -> bool {
    if local.is_empty() || local == "." || local == ".." {
        return false;
    }
    let characters: Vec<char> = local.chars().collect();
    let last = characters.len() - 1;
    for (index, &character) in characters.iter().enumerate() {
        let space = matches!(character, ' ' | '\t' | '\n' | '\r');
        if space {
            if index == 0 || index == last || character != ' ' {
                return false;
            }
        } else if "/:[]|*".contains(character) || (character as u32) < 32 {
            return false;
        }
    }
    true
}

impl NameValidator {
    /// The prefixes registered under `/jcr:system/rep:namespaces`: the
    /// `rep:prefixes` of `rep:nsdata`, and every `STRING` property of
    /// `rep:namespaces` whose name has no colon.
    pub(crate) fn new(content_root: &NodeState<'_>) -> Result<Self> {
        let mut prefixes = Vec::new();
        if let Some(system) = content_root.child_node("jcr:system")?
            && let Some(namespaces) = system.child_node("rep:namespaces")?
        {
            if let Some(data) = namespaces.child_node("rep:nsdata")? {
                prefixes.extend(
                    strict_strings(data.property("rep:prefixes")?.as_ref()).unwrap_or_default(),
                );
            }
            for property in namespaces.stored_properties()? {
                if !property.name.contains(':') && property.property_type == PropertyType::String {
                    prefixes.push(property.name);
                }
            }
        }
        Ok(Self { prefixes })
    }

    /// `checkValidName`, of the name as the hooks read it back: a
    /// Java-only name by its stored form ([`crate::java_name`]).
    fn check_name(&self, path: &ContentPath, name: &str) -> EditResult<()> {
        let name = &*crate::java_name::stored_form(name);
        let local = match name.find(':') {
            Some(0) => &name[1..],
            Some(colon) => {
                let prefix = &name[..colon];
                if !self.prefixes.iter().any(|registered| registered == prefix) {
                    return Err(violation(
                        path,
                        1,
                        format!("invalid namespace prefix in {name}"),
                    ));
                }
                &name[colon + 1..]
            }
            None => name,
        };
        let local = if local.len() > 3 && local.ends_with(']') {
            match local.rfind('[') {
                Some(open)
                    if local[open + 1..local.len() - 1]
                        .chars()
                        .all(|c| c.is_ascii_digit())
                        && open + 2 < local.len() =>
                {
                    &local[..open]
                }
                _ => return Err(violation(path, 2, format!("invalid name index in {name}"))),
            }
        } else {
            local
        };
        if is_valid_local_name(local) {
            Ok(())
        } else {
            Err(violation(path, 3, format!("invalid name {name:?}")))
        }
    }

    /// `checkValidValue`: NAME values whole, PATH values element by element.
    fn check_value(&self, path: &ContentPath, property: &PropertyState) -> EditResult<()> {
        let values: Vec<&PropertyValue> = match &property.values {
            PropertyValues::Single(value) => vec![value],
            PropertyValues::Multiple(values) => values.iter().collect(),
        };
        match property.property_type {
            PropertyType::Name => {
                for value in values {
                    self.check_name(path, &value_text(value))?;
                }
            }
            PropertyType::Path => {
                for value in values {
                    for element in value_text(value)
                        .split('/')
                        .filter(|element| !element.is_empty())
                    {
                        self.check_name(path, element)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn check(&self, change: &NodeChange<'_>) -> EditResult<()> {
        let Some(after) = &change.after else {
            return Ok(());
        };
        let path = &change.path;
        match &change.before {
            None => {
                if let Some(name) = path.name()
                    && !name.starts_with(':')
                {
                    self.check_name(path, name)?;
                }
                for property in after.stored_properties()? {
                    self.check_name(path, &property.name)?;
                    self.check_value(path, &property)?;
                }
                let template = after.template()?;
                for name in template
                    .primary_type
                    .iter()
                    .chain(template.mixin_types.iter())
                {
                    self.check_name(path, name)?;
                }
            }
            Some(before) => {
                let before_properties = before.stored_properties()?;
                for property in after.stored_properties()? {
                    match before_properties
                        .iter()
                        .find(|old| old.name == property.name)
                    {
                        None => {
                            self.check_name(path, &property.name)?;
                            self.check_value(path, &property)?;
                        }
                        Some(old) if *old != property => self.check_value(path, &property)?,
                        Some(_) => {}
                    }
                }
                let (before, after) = (before.template()?, after.template()?);
                if before.mixin_types != after.mixin_types {
                    for name in &after.mixin_types {
                        self.check_name(path, name)?;
                    }
                }
            }
        }
        Ok(())
    }
}
