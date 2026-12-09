//! Single-version restore (`write-versioning.md` §3.9, commit side):
//! `VersionEditor` sees `jcr:baseVersion` changed to `restore-<id>` and
//! `ReadWriteVersionManager.restore` replaces the versionable's state with
//! the version's frozen node — `VersionableState.restoreFrozen`, with its
//! property, child and copied-node rules — then leaves the node checked in
//! with that version as its base.
//!
//! A restore that would need a chained restore of an `nt:versionedChild`
//! whose node is gone is refused (**R-version-restore**).

use crate::content::node::{PropertyState, PropertyValues};
use crate::writer::content_edit::model::{ContentPath, OnParentVersion, TypedProperty};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::{EditedNode, set_mixin_property, set_primary_type_of};

use super::opv::{EffectiveTypes, lookup_failure};
use super::storage::VersionWrites;
use super::view::{properties_of, types_of};
use super::{
    BASE_VERSION, FROZEN_NODE, IS_CHECKED_OUT, PREDECESSORS, VERSION_HISTORY, VersionEventKind,
    boolean, child_path, inconsistent, reference, references, string, texts,
};

/// The properties a restore never copies from a frozen node.
const IDENTITY: [&str; 6] = [
    "jcr:primaryType",
    "jcr:uuid",
    "jcr:mixinTypes",
    "jcr:frozenUuid",
    "jcr:frozenPrimaryType",
    "jcr:frozenMixinTypes",
];

/// One property of the restored node the frozen node lacks, with what its
/// definition says to do with it (step 1).
struct Absent {
    name: String,
    action: OnParentVersion,
    defaults: Option<PropertyState>,
    multiple: bool,
}

impl VersionWrites<'_, '_> {
    /// `restore(versionable, id, null)`: the versionable at `versionable`
    /// restored to the version of its history identified by `identifier`.
    pub(crate) fn restore(
        &mut self,
        versionable: &ContentPath,
        identifier: &str,
    ) -> EditResult<()> {
        let history = self.existing_history(versionable)?.ok_or_else(|| {
            inconsistent(
                versionable,
                "a restored versionable without a version history",
            )
        })?;
        let name = self
            .version_named_by(&history.path, identifier)?
            .ok_or_else(|| {
                EditError::rule(
                    "OakVersion0002",
                    history.path.as_str(),
                    format!(
                        "{} does not have a Version with UUID {identifier}",
                        history.path
                    ),
                )
            })?;
        let frozen = child_path(&child_path(&history.path, &name), FROZEN_NODE);
        self.restore_frozen(&frozen, versionable)?;
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(false)))?;
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(&history.identifier)),
        )?;
        self.set(versionable, BASE_VERSION, Some(reference(identifier)))?;
        self.set(versionable, PREDECESSORS, Some(references(&[])))?;
        self.event(VersionEventKind::Restore, versionable, Some(name));
        Ok(())
    }

    /// The effective type of the node at `path` as the overlay holds it.
    fn effective_at(&self, path: &ContentPath) -> EditResult<EffectiveTypes<'_>> {
        let view = self
            .view(path)?
            .ok_or_else(|| inconsistent(path, "a restored node is missing"))?;
        let (primary, mixins) = types_of(self.provider(), &view)?;
        EffectiveTypes::of(&self.registry, primary.as_deref(), &mixins)
    }

    /// The properties of the node at `path`, empty when it is missing.
    fn properties_at(&self, path: &ContentPath) -> EditResult<Vec<(String, TypedProperty)>> {
        Ok(match self.view(path)? {
            Some(view) => properties_of(self.provider(), &view)?,
            None => Vec::new(),
        })
    }

    /// `restoreFrozen(frozen, dest)` (§3.9 steps 1–5).
    fn restore_frozen(&mut self, frozen: &ContentPath, dest: &ContentPath) -> EditResult<()> {
        let frozen_properties = self.properties_at(frozen)?;
        let absent = {
            let current = self.effective_at(dest)?;
            let mut absent = Vec::new();
            for (name, value) in self.properties_at(dest)? {
                if IDENTITY[..3].contains(&name.as_str())
                    || frozen_properties.iter().any(|(other, _)| *other == name)
                {
                    continue;
                }
                let multiple = value.is_multiple();
                let (action, defaults) = if name.starts_with(':') {
                    (OnParentVersion::Copy, None)
                } else {
                    current
                        .property_definition(dest.as_str(), &name, multiple)?
                        .ok_or_else(|| no_property_definition(dest, &name))?
                };
                absent.push(Absent {
                    name,
                    action,
                    defaults,
                    multiple,
                });
            }
            absent
        };
        self.restore_identity(frozen, dest, &frozen_properties)?;
        let restored = {
            let restored = self.effective_at(dest)?;
            let mut copied = Vec::new();
            for (name, value) in &frozen_properties {
                if IDENTITY.contains(&name.as_str()) {
                    continue;
                }
                let action = if name.starts_with(':') {
                    OnParentVersion::Copy
                } else {
                    restored
                        .property_action(dest.as_str(), name, value.is_multiple())?
                        .ok_or_else(|| no_property_definition(dest, name))?
                };
                if matches!(action, OnParentVersion::Copy | OnParentVersion::Version) {
                    copied.push((name.clone(), value.clone()));
                }
            }
            copied
        };
        for (name, value) in restored {
            self.set(dest, &name, Some(value))?;
        }
        for property in absent {
            match property.action {
                OnParentVersion::Copy | OnParentVersion::Version | OnParentVersion::Abort => {
                    self.set(dest, &property.name, None)?;
                }
                OnParentVersion::Initialize => {
                    if let Some(value) = initial_value(property.defaults, property.multiple) {
                        self.set(dest, &property.name, Some(value))?;
                    }
                }
                OnParentVersion::Ignore | OnParentVersion::Compute => {}
            }
        }
        self.restore_children(frozen, dest)
    }

    /// Step 2: the restored node's primary type, identifier (unless the
    /// frozen one is path-derived) and mixins (only when recorded).
    fn restore_identity(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        frozen_properties: &[(String, TypedProperty)],
    ) -> EditResult<()> {
        let find = |name: &str| {
            frozen_properties
                .iter()
                .find(|(other, _)| other == name)
                .map(|(_, value)| value.clone())
        };
        let primary = find("jcr:frozenPrimaryType")
            .and_then(|value| super::single_text(&value))
            .ok_or_else(|| inconsistent(frozen, "a frozen node without jcr:frozenPrimaryType"))?;
        let provider = self.provider();
        let node = self
            .node_mut(dest, false)?
            .ok_or_else(|| inconsistent(dest, "a restored node is missing"))?;
        set_primary_type_of(provider, node, &primary)?;
        if let Some(mixins) = find("jcr:frozenMixinTypes") {
            set_mixin_property(provider, node, Some(texts(&mixins)))?;
        }
        if let Some(identifier) =
            find("jcr:frozenUuid").and_then(|value| super::single_text(&value))
            && !identifier.contains('/')
        {
            self.set(dest, "jcr:uuid", Some(string(&identifier)))?;
        }
        Ok(())
    }

    /// `restoreChildren(frozen, dest)` (§3.9 step 5).
    fn restore_children(&mut self, frozen: &ContentPath, dest: &ContentPath) -> EditResult<()> {
        let frozen_children: Vec<String> = self
            .child_names(frozen)?
            .into_iter()
            .filter(|name| !name.starts_with(':'))
            .collect();
        for name in &frozen_children {
            let frozen_child = child_path(frozen, name);
            let dest_child = child_path(dest, name);
            let (child_type, translated) = {
                let view = self
                    .view(&frozen_child)?
                    .ok_or_else(|| inconsistent(&frozen_child, "a frozen child is missing"))?;
                let (primary, _) = types_of(self.provider(), &view)?;
                let translated = self.text(&frozen_child, "jcr:frozenPrimaryType")?;
                (primary, translated)
            };
            let action = {
                let names = EffectiveTypes::of(&self.registry, translated.as_deref(), &[])?.names();
                self.effective_at(dest)?
                    .child_action(dest.as_str(), name, &names)?
                    .ok_or_else(|| no_child_definition(dest, name))?
            };
            match (action, child_type.as_deref()) {
                (OnParentVersion::Version, Some("nt:frozenNode")) => {
                    self.place(
                        dest,
                        name,
                        EditedNode {
                            placed: true,
                            ..EditedNode::default()
                        },
                    )?;
                    self.restore_frozen(&frozen_child, &dest_child)?;
                }
                (OnParentVersion::Version, Some("nt:versionedChild")) => {
                    if self.view(&dest_child)?.is_none() {
                        return Err(EditError::rule(
                            "R-version-restore",
                            dest_child.as_str(),
                            "the restore needs a chained restore of a versioned child whose \
                             node is gone",
                        ));
                    }
                }
                (OnParentVersion::Version | OnParentVersion::Copy, _) => {
                    self.restore_copied(&frozen_child, dest, name)?;
                }
                _ => {}
            }
        }
        let remaining: Vec<String> = self.child_names(dest)?;
        for name in remaining {
            if name.starts_with(':') || frozen_children.contains(&name) {
                continue;
            }
            let dest_child = child_path(dest, &name);
            let action = {
                let view = self
                    .view(&dest_child)?
                    .ok_or_else(|| inconsistent(&dest_child, "a child is missing"))?;
                let (primary, mixins) = types_of(self.provider(), &view)?;
                let names =
                    EffectiveTypes::of(&self.registry, primary.as_deref(), &mixins)?.names();
                self.effective_at(dest)?
                    .child_action(dest.as_str(), &name, &names)?
                    .ok_or_else(|| no_child_definition(dest, &name))?
            };
            if matches!(
                action,
                OnParentVersion::Copy | OnParentVersion::Version | OnParentVersion::Abort
            ) {
                self.remove(&dest_child)?;
            }
        }
        Ok(())
    }

    /// `restoreCopiedNode`: a fresh `dest/name` with the frozen node's
    /// identity and properties, its children restored in turn.
    fn restore_copied(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        name: &str,
    ) -> EditResult<()> {
        let target = child_path(dest, name);
        self.place(
            dest,
            name,
            EditedNode {
                placed: true,
                ..EditedNode::default()
            },
        )?;
        let properties = self.properties_at(frozen)?;
        self.restore_identity(frozen, &target, &properties)?;
        for (property, value) in properties {
            let hidden = property.starts_with(':') && property != ":childOrder";
            if IDENTITY.contains(&property.as_str()) || hidden {
                continue;
            }
            self.set(&target, &property, Some(value))?;
        }
        self.restore_children(frozen, &target)
    }
}

/// `INITIALIZE`'s reset: the definition's default values — all of them
/// for a multi-valued property, the first for a single one.
fn initial_value(defaults: Option<PropertyState>, multiple: bool) -> Option<TypedProperty> {
    let defaults = defaults?;
    if multiple {
        let values = match defaults.values {
            PropertyValues::Multiple(values) => values,
            PropertyValues::Single(value) => vec![value],
        };
        return Some(typed_property(PropertyState {
            values: PropertyValues::Multiple(values),
            ..defaults
        }));
    }
    let first = match defaults.values {
        PropertyValues::Single(value) => value,
        PropertyValues::Multiple(values) => values.into_iter().next()?,
    };
    Some(typed_property(PropertyState {
        values: PropertyValues::Single(first),
        ..defaults
    }))
}

fn no_property_definition(path: &ContentPath, name: &str) -> EditError {
    lookup_failure(
        path.as_str(),
        format!("No matching property definition found for {name}"),
    )
}

fn no_child_definition(path: &ContentPath, name: &str) -> EditError {
    lookup_failure(
        path.as_str(),
        format!("No matching node definition found for {name}"),
    )
}
