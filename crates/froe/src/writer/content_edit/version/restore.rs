//! Single-version restore (`write-versioning.md` §3.9, commit side):
//! `VersionEditor` sees `jcr:baseVersion` changed to `restore-<id>` and
//! `ReadWriteVersionManager.restore` replaces the versionable's state with
//! the version's frozen node — `VersionableState.restoreFrozen`, with its
//! property, child and copied-node rules — then leaves the node checked in
//! with that version as its base.
//!
//! A versioned child whose node is gone is restored by a chained restore
//! of its own history, the version chosen by Oak's `DateVersionSelector`
//! with the outer version's `jcr:created`.

use std::collections::HashSet;

use crate::content::node::{PropertyState, PropertyValues};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::TypedValue;
use crate::writer::content_edit::model::{ContentPath, OnParentVersion, TypedProperty};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::{
    EditedNode, NodeView, set_mixin_property, set_primary_type_of,
};

use super::opv::{EffectiveTypes, lookup_failure};
use super::storage::{VersionWrites, storage_root};
use super::view::{properties_of, types_of};
use super::{
    BASE_VERSION, FROZEN_NODE, ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, IS_CHECKED_OUT,
    PREDECESSORS, ROOT_VERSION, VERSION_HISTORY, VERSION_LABELS, VersionEventKind, boolean,
    child_path, internal_failure, not_referenceable, null_pointer, oak_runtime_failure, reference,
    references, string, texts,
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

const MAX_RESTORE_DEPTH: usize = 256;

#[derive(Default)]
struct RestoreGuard {
    active_histories: HashSet<String>,
    active_frozen_records: HashSet<RecordIdentifier>,
    depth: usize,
}

impl VersionWrites<'_, '_> {
    /// `restore(versionable, id, null)`: the versionable at `versionable`
    /// restored to the version of its history identified by `identifier`
    /// — a `jcr:uuid`, or the path-derived identifier the session gives a
    /// version without one.
    pub(crate) fn restore(
        &mut self,
        versionable: &ContentPath,
        identifier: &str,
    ) -> EditResult<()> {
        let mut guard = RestoreGuard::default();
        self.restore_selected(versionable, identifier, None, &mut guard)
    }

    /// `ReadWriteVersionManager.restore(versionable, id, selector)`, the
    /// selector being the `DateVersionSelector`'s time in epoch
    /// milliseconds; `None` for the restore `VersionEditor` starts, which
    /// takes the version's own `jcr:created`.
    fn restore_selected(
        &mut self,
        versionable: &ContentPath,
        identifier: &str,
        selector: Option<i64>,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        if guard.depth >= MAX_RESTORE_DEPTH {
            return Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!(
                    "version restore at {versionable} exceeds maximum depth of {MAX_RESTORE_DEPTH}"
                ),
            }));
        }
        // `getOrCreateVersionHistory` (which creates a missing history, in
        // which the version then is not), and the child of that history
        // named as `getIdentifierManager().getPath(versionUUID)`.
        let history = self.get_or_create_history(versionable, None)?;
        let history_key = history.path.as_str().to_owned();
        if !guard.active_histories.insert(history_key.clone()) {
            return Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!("cyclic version history restore at {}", history.path),
            }));
        }
        guard.depth += 1;
        let result =
            self.restore_selected_in_history(versionable, identifier, selector, &history, guard);
        guard.depth -= 1;
        guard.active_histories.remove(&history_key);
        result
    }

    fn restore_selected_in_history(
        &mut self,
        versionable: &ContentPath,
        identifier: &str,
        selector: Option<i64>,
        history: &super::storage::History,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        let version_path = self.path_of(&history.path, identifier)?;
        let name = version_path
            .and_then(|path| path.name().map(str::to_owned))
            .filter(|name| !name.is_empty())
            .map(|name| {
                Ok::<_, EditError>(
                    self.view(&child_path(&history.path, &name))?
                        .is_some()
                        .then_some(name),
                )
            })
            .transpose()?
            .flatten();
        let Some(name) = name else {
            let versionable_identifier = self.versionable_identifier(versionable)?;
            return Err(EditError::rule(
                "OakVersion0002",
                history.path.as_str(),
                format!(
                    "The VersionHistory with UUID: {versionable_identifier} does not have a \
                     Version with UUID: {identifier}"
                ),
            ));
        };
        let version = child_path(&history.path, &name);
        // `VersionableState.restore` with no selector reads the version's
        // `jcr:created` for a `DateVersionSelector`.
        let selector = match selector {
            Some(selector) => selector,
            None => self.created_of(&version)?,
        };
        let frozen = child_path(&version, FROZEN_NODE);
        self.restore_frozen(&frozen, versionable, selector, guard)?;
        // `restoreVersionable`: `uuidFromNode(history)`, then
        // `uuidFromNode(version)`.
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(false)))?;
        let history_identifier = history.required_identifier()?.to_owned();
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(&history_identifier)),
        )?;
        let version_identifier = self
            .text(&version, "jcr:uuid")?
            .ok_or_else(|| not_referenceable(&version))?;
        self.set(
            versionable,
            BASE_VERSION,
            Some(reference(&version_identifier)),
        )?;
        self.set(versionable, PREDECESSORS, Some(references(&[])))?;
        self.event(VersionEventKind::Restore, versionable, Some(name));
        Ok(())
    }

    /// The effective type of the node at `path` as the overlay holds it:
    /// the restored node, or one the restore just placed.
    fn effective_at(&self, path: &ContentPath) -> EditResult<EffectiveTypes<'_>> {
        let view = self
            .view(path)?
            .ok_or_else(|| internal_failure(path, "a restored node is missing"))?;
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

    /// A version's `jcr:created` in epoch milliseconds:
    /// `ISO8601.parse(getProperty(JCR_CREATED).getValue(DATE))
    /// .getTimeInMillis()`, a missing or unparsable date dereferencing
    /// `null`.
    fn created_of(&self, version: &ContentPath) -> EditResult<i64> {
        let created = self.text(version, "jcr:created")?.ok_or_else(|| {
            null_pointer(
                version,
                "the version has no jcr:created: getProperty(JCR_CREATED).getValue(DATE)",
            )
        })?;
        crate::java::parse_epoch_milliseconds(&created).ok_or_else(|| {
            null_pointer(
                version,
                format!("ISO8601.parse({created}) is null: getTimeInMillis() of null"),
            )
        })
    }

    /// `DateVersionSelector.select(history)`: in the history's child
    /// order, hidden children, the root version and the labels node
    /// skipped, the latest version created at or before `selector`; a
    /// version created at the same time as the one chosen so far fails
    /// with a `RepositoryException`, which `VersionableState.restore`
    /// turns into `OakVersion0000`.
    fn select_version(&self, history: &ContentPath, selector: i64) -> EditResult<Option<String>> {
        let mut latest_date = i64::MIN;
        let mut latest = None;
        for name in self.child_names(history)? {
            if name.starts_with(':') || name == ROOT_VERSION || name == VERSION_LABELS {
                continue;
            }
            let created = self.created_of(&child_path(history, &name))?;
            if created > latest_date && created <= selector {
                latest_date = created;
                latest = Some(name);
            } else if created == latest_date {
                return Err(lookup_failure(
                    history.as_str(),
                    format!(
                        "two versions share the same jcr:created timestamp in history {history}"
                    ),
                ));
            }
        }
        Ok(latest)
    }

    /// `restoreVersionedChild(versionedChild, dest.child(name), selector)`
    /// (§3.9 step 5, chained): the version the selector picks from the
    /// child's history restored into a new `dest/name` carrying the
    /// history's `jcr:versionableUuid`.
    fn restore_versioned_child(
        &mut self,
        versioned_child: &ContentPath,
        dest: &ContentPath,
        name: &str,
        selector: i64,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        let history_identifier = self
            .property(versioned_child, "jcr:childVersionHistory")?
            .ok_or_else(|| {
                lookup_failure(
                    versioned_child.as_str(),
                    "Mandatory property jcr:childVersionHistory is missing.",
                )
            })?;
        // `id.getValue(Type.REFERENCE)`: `SegmentPropertyState.getValue`
        // on a multi-valued property runs `Validate.checkState(type.isArray())`
        // first, whatever its values — an `IllegalStateException` without a
        // message.
        let history_identifier = super::single_text(&history_identifier).ok_or_else(|| {
            oak_runtime_failure(
                versioned_child,
                ILLEGAL_STATE_EXCEPTION,
                "a multi-valued jcr:childVersionHistory read as getValue(REFERENCE): \
                 Validate.checkState(type.isArray())",
            )
        })?;
        self.place(
            dest,
            name,
            EditedNode {
                placed: true,
                ..EditedNode::default()
            },
        )?;
        let target = child_path(dest, name);
        // `restore(historyIdentifier, selector, versionable)`:
        // `getIdentifierManager().getPath`, relativized against version
        // storage (`null` dereferenced, a path elsewhere refused), resolved
        // there, and checked to exist.
        let storage = storage_root();
        let history = self
            .path_of(&storage, &history_identifier)?
            .ok_or_else(|| {
                null_pointer(
                    versioned_child,
                    format!(
                        "the history {history_identifier} resolves to no node: \
                         PathUtils.relativize of null"
                    ),
                )
            })?;
        if history != storage && !history.as_str().starts_with(&format!("{storage}/")) {
            return Err(oak_runtime_failure(
                versioned_child,
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!("Cannot relativize {history} wrt. {storage}"),
            ));
        }
        if self.view(&history)?.is_none() {
            return Err(oak_runtime_failure(
                versioned_child,
                ILLEGAL_STATE_EXCEPTION,
                format!("Version history does not exist: {history}"),
            ));
        }
        if guard.active_histories.contains(history.as_str()) {
            return Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!("cyclic version history restore at {history}"),
            }));
        }
        let Some(version_name) = self.select_version(&history, selector)? else {
            return Err(EditError::rule(
                "OakVersion0004",
                history.as_str(),
                format!("VersionSelector did not select any version from history: {history}"),
            ));
        };
        let versionable_identifier =
            self.text(&history, "jcr:versionableUuid")?.ok_or_else(|| {
                null_pointer(
                    &history,
                    "the history has no jcr:versionableUuid: \
                     getProperty(JCR_VERSIONABLEUUID).getValue(STRING)",
                )
            })?;
        self.set(&target, "jcr:uuid", Some(string(&versionable_identifier)))?;
        let version = child_path(&history, &version_name);
        let version_identifier = self
            .text(&version, "jcr:uuid")?
            .ok_or_else(|| not_referenceable(&version))?;
        self.restore_selected(&target, &version_identifier, Some(selector), guard)
    }

    fn enter_frozen(
        &self,
        frozen: &ContentPath,
        guard: &mut RestoreGuard,
    ) -> EditResult<Option<RecordIdentifier>> {
        if guard.depth >= MAX_RESTORE_DEPTH {
            return Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!(
                    "version restore at {frozen} exceeds maximum depth of {MAX_RESTORE_DEPTH}"
                ),
            }));
        }
        let stored = match self.view(frozen)? {
            Some(NodeView::Stored(node)) => {
                let record = node.record_identifier();
                if !guard.active_frozen_records.insert(record) {
                    return Err(EditError::Store(crate::Error::InvalidFormat {
                        details: format!(
                            "node record {record} is contained in its own subtree; the node \
                             records form a cycle"
                        ),
                    }));
                }
                Some(record)
            }
            _ => None,
        };
        guard.depth += 1;
        Ok(stored)
    }

    fn leave_frozen(guard: &mut RestoreGuard, stored: Option<RecordIdentifier>) {
        guard.depth -= 1;
        if let Some(record) = stored {
            guard.active_frozen_records.remove(&record);
        }
    }

    /// `restoreFrozen(frozen, dest, selector)` (§3.9 steps 1–5).
    fn restore_frozen(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        selector: i64,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        let stored = self.enter_frozen(frozen, guard)?;
        let result = self.restore_frozen_inner(frozen, dest, selector, guard);
        Self::leave_frozen(guard, stored);
        result
    }

    fn restore_frozen_inner(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        selector: i64,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        let frozen_properties = self.properties_at(frozen)?;
        // OAK-9459: a node without a type yet — a chained restore's new
        // child — gets the frozen type first, and its properties' actions
        // come from that type.
        let typeless = {
            let view = self
                .view(dest)?
                .ok_or_else(|| internal_failure(dest, "a restored node is missing"))?;
            types_of(self.provider(), &view)?.0.is_none()
        };
        if typeless {
            self.restore_identity(frozen, dest, &frozen_properties)?;
        }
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
        if !typeless {
            self.restore_identity(frozen, dest, &frozen_properties)?;
        }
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
        self.restore_children(frozen, dest, selector, guard)
    }

    /// Step 2 (`restoreFrozenTypeAndUUID`): the restored node's primary
    /// type, identifier (unless the frozen one is path-derived) and mixins
    /// (only when recorded). A frozen node without a single `NAME`
    /// `jcr:frozenPrimaryType` sets a `null` name, and one without
    /// `jcr:frozenUuid` dereferences `null`: both `NullPointerException`s.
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
            .and_then(|value| match (value.is_multiple(), value.values()) {
                (false, [TypedValue::Name(name)]) => Some(name.clone()),
                _ => None,
            })
            .ok_or_else(|| {
                null_pointer(
                    frozen,
                    "the frozen node has no NAME jcr:frozenPrimaryType: \
                     setProperty(JCR_PRIMARYTYPE, getName(JCR_FROZENPRIMARYTYPE))",
                )
            })?;
        let identifier = find("jcr:frozenUuid")
            .and_then(|value| super::single_text(&value))
            .ok_or_else(|| {
                null_pointer(
                    frozen,
                    "the frozen node has no jcr:frozenUuid: \
                     getProperty(JCR_FROZENUUID).getValue(STRING)",
                )
            })?;
        let provider = self.provider();
        let node = self
            .node_mut(dest, false)?
            .ok_or_else(|| internal_failure(dest, "a restored node is missing"))?;
        set_primary_type_of(provider, node, &primary)?;
        if let Some(mixins) = find("jcr:frozenMixinTypes") {
            set_mixin_property(provider, node, Some(texts(&mixins)))?;
        }
        if !identifier.contains('/') {
            self.set(dest, "jcr:uuid", Some(string(&identifier)))?;
        }
        Ok(())
    }

    /// `restoreChildren(frozen, dest, selector)` (§3.9 step 5).
    fn restore_children(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        selector: i64,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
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
                    .ok_or_else(|| internal_failure(&frozen_child, "a frozen child is missing"))?;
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
                    self.restore_frozen(&frozen_child, &dest_child, selector, guard)?;
                }
                (OnParentVersion::Version, Some("nt:versionedChild")) => {
                    // Only a child that does not exist is restored, by a
                    // chained restore (JCR 15.7.5).
                    if self.view(&dest_child)?.is_none() {
                        self.restore_versioned_child(&frozen_child, dest, name, selector, guard)?;
                    }
                }
                (OnParentVersion::Version | OnParentVersion::Copy, _) => {
                    self.restore_copied(&frozen_child, dest, name, selector, guard)?;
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
                    .ok_or_else(|| internal_failure(&dest_child, "a child is missing"))?;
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
        selector: i64,
        guard: &mut RestoreGuard,
    ) -> EditResult<()> {
        let stored = self.enter_frozen(frozen, guard)?;
        let result = self.restore_copied_inner(frozen, dest, name, selector, guard);
        Self::leave_frozen(guard, stored);
        result
    }

    fn restore_copied_inner(
        &mut self,
        frozen: &ContentPath,
        dest: &ContentPath,
        name: &str,
        selector: i64,
        guard: &mut RestoreGuard,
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
        self.restore_children(frozen, &target, selector, guard)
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
