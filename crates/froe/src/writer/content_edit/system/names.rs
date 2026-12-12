//! JCR names as the registration APIs map them to Oak names
//! (`write-registration-and-blobs.md` §3.2): `oak-core-spi`
//! `namepath/JcrNameParser` over the repository's namespace registry.
//!
//! A name is `prefix:local` with a registered prefix, an unprefixed local
//! name, or the expanded `{uri}local` with a registered URI (mapped to its
//! prefix). The prefix must be an XML `NCName`; the local name must be
//! non-empty, not `.` or `..`, free of `/ : [ ] * |`, and may contain only
//! the space among white-space characters, and not at either end. froe's
//! `NCName` test is Unicode's alphabetic and numeric classes plus `_ - .`
//! and U+00B7, which covers every XML name character class in use.

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::content::node::PropertyValues;
use crate::content::property::{PropertyType, PropertyValue};
use crate::error::Result;

/// The prefix → URI mappings of `/jcr:system/rep:namespaces`: every
/// single `STRING` property whose name has no colon
/// (`Namespaces.getNamespaceMap`).
#[derive(Clone, Debug, Default)]
pub(super) struct NamespaceMappings {
    by_prefix: BTreeMap<String, String>,
}

impl NamespaceMappings {
    /// The mappings stored under `content_root`.
    pub(super) fn read(content_root: &NodeState<'_>) -> Result<Self> {
        let mut by_prefix = BTreeMap::new();
        if let Some(system) = content_root.child_node("jcr:system")?
            && let Some(namespaces) = system.child_node("rep:namespaces")?
        {
            for property in namespaces.stored_properties()? {
                if let (PropertyType::String, PropertyValues::Single(PropertyValue::String(uri))) =
                    (property.property_type, &property.values)
                    && !property.name.contains(':')
                {
                    by_prefix.insert(property.name.clone(), uri.clone());
                }
            }
        }
        Ok(Self { by_prefix })
    }

    /// The mappings `pairs` (prefix, URI), for tests.
    #[cfg(test)]
    pub(super) fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self {
            by_prefix: pairs
                .iter()
                .map(|(prefix, uri)| ((*prefix).to_owned(), (*uri).to_owned()))
                .collect(),
        }
    }

    /// The URI `prefix` maps to.
    pub(super) fn uri(&self, prefix: &str) -> Option<&str> {
        self.by_prefix.get(prefix).map(String::as_str)
    }

    /// The prefix mapped to `uri`.
    pub(super) fn prefix_of(&self, uri: &str) -> Option<&str> {
        self.by_prefix
            .iter()
            .find(|(_, mapped)| *mapped == uri)
            .map(|(prefix, _)| prefix.as_str())
    }

    /// The Oak name of the JCR name `name`, or `None` where
    /// `getOakNameOrNull` gives none or `JcrNameParser` refuses it.
    pub(super) fn oak_name(&self, name: &str) -> Option<String> {
        if let Some(expanded) = name.strip_prefix('{') {
            let (uri, local) = expanded.split_once('}')?;
            if !is_valid_local_name(local) {
                return None;
            }
            if uri.is_empty() {
                return Some(local.to_owned());
            }
            let prefix = self.prefix_of(uri)?;
            return Some(if prefix.is_empty() {
                local.to_owned()
            } else {
                format!("{prefix}:{local}")
            });
        }
        match name.split_once(':') {
            Some((prefix, local)) => {
                (is_ncname(prefix) && self.uri(prefix).is_some() && is_valid_local_name(local))
                    .then(|| name.to_owned())
            }
            None => is_valid_local_name(name).then(|| name.to_owned()),
        }
    }
}

/// `XMLChar.isValidNCName`, as described in the module documentation.
pub(super) fn is_ncname(text: &str) -> bool {
    let mut characters = text.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_')
        && characters.all(|character| {
            character.is_alphanumeric() || matches!(character, '_' | '-' | '.' | '\u{B7}')
        })
}

/// A local name as `JcrNameParser` accepts it.
fn is_valid_local_name(local: &str) -> bool {
    if local.is_empty() || local == "." || local == ".." {
        return false;
    }
    let last = local.chars().count() - 1;
    local.chars().enumerate().all(|(position, character)| {
        if matches!(character, '/' | ':' | '[' | ']' | '*' | '|') {
            return false;
        }
        if character.is_whitespace() {
            return character == ' ' && position != 0 && position != last;
        }
        true
    })
}

#[cfg(test)]
impl NamespaceMappings {
    /// Mappings holding exactly `pairs`.
    pub(super) fn with<const N: usize>(pairs: [(&str, &str); N]) -> Self {
        Self {
            by_prefix: pairs
                .iter()
                .map(|(prefix, uri)| ((*prefix).to_owned(), (*uri).to_owned()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NamespaceMappings;

    fn mappings() -> NamespaceMappings {
        let mut mappings = NamespaceMappings::default();
        for (prefix, uri) in [("nt", "http://www.jcp.org/jcr/nt/1.0"), ("ex", "urn:ex")] {
            mappings.by_prefix.insert(prefix.to_owned(), uri.to_owned());
        }
        mappings
    }

    #[test]
    fn names_resolve_through_registered_prefixes_only() {
        let mappings = mappings();
        assert_eq!(mappings.oak_name("ex:thing").as_deref(), Some("ex:thing"));
        assert_eq!(
            mappings.oak_name("{urn:ex}thing").as_deref(),
            Some("ex:thing")
        );
        assert_eq!(mappings.oak_name("{}thing").as_deref(), Some("thing"));
        assert_eq!(
            mappings.oak_name("plain name").as_deref(),
            Some("plain name")
        );
        for refused in [
            "",
            "zz:thing",
            "ex:",
            "ex:a:b",
            "ex:a*",
            "{urn:none}x",
            ".",
            " lead",
            "1x:y",
        ] {
            assert_eq!(mappings.oak_name(refused), None, "{refused:?}");
        }
    }
}
