//! The commit hooks Oak runs on a save, judged over a written batch
//! (specification §3, §5.1–§5.3).
//!
//! Each hook is either reproduced as a check — `TypeEditor`,
//! `NameValidator`, `ConflictValidator` — or stood in for by a refusal
//! predicate of §3.12 when froe would have to write what the hook writes
//! (the authorizable caches) or cannot evaluate what it evaluates.
//! Access-control content is the access-control code's: its validators and
//! `PermissionHook` run in the pipeline (`write-access-control.md`). A refusal names its rule and the
//! path; every predicate may refuse more than Oak would reject, never
//! less (invariant 1).
//!
//! The checks run over the written records, before anything is published:
//! every node an operation touches, every node of an added, removed,
//! moved or copied subtree (invariant 2), and every ancestor the diff
//! passes through on the way.

mod name_validator;
mod type_editor;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::{ContentPath, Operation};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{ChangeScope, ContentChange};

use name_validator::NameValidator;
pub(crate) use type_editor::{EffectiveType, TypeEditor, is_valid_uuid};

/// The names of access-control policy nodes, whose content and whose
/// access-controlled node the access-control code owns
/// (`write-access-control.md` §5.2).
const ACCESS_CONTROL_NAMES: [&str; 3] = ["rep:policy", "rep:repoPolicy", "rep:principalPolicy"];

/// The mixins that declare a policy child.
const ACCESS_CONTROL_MIXINS: [&str; 3] = [
    "rep:AccessControllable",
    "rep:RepoAccessControllable",
    "rep:PrincipalBasedMixin",
];

/// Properties the token and external-identity validators own.
const TOKEN_PROPERTIES: [&str; 2] = ["rep:token.key", "rep:token.exp"];
const EXTERNAL_IDENTITY_PROPERTIES: [&str; 2] = ["rep:externalId", "rep:externalPrincipalNames"];

/// The refusals an operation earns by what it names, before it is applied.
pub(crate) fn check_operation(operation: &Operation) -> EditResult<()> {
    crate::writer::content_edit::system::check_operation_paths(operation)?;
    match operation {
        Operation::Set { path, name, .. } | Operation::RemoveProperty { path, name } => {
            check_property_name(path, name)
        }
        Operation::AddNode { path, node } => check_spec_names(path, node),
        _ => Ok(()),
    }
}

fn check_spec_names(
    path: &ContentPath,
    spec: &crate::writer::content_edit::model::NodeSpec,
) -> EditResult<()> {
    for (name, _) in &spec.properties {
        check_property_name(path, name)?;
    }
    for (name, child) in &spec.children {
        check_spec_names(&path.stored_child(name), child)?;
    }
    Ok(())
}

/// The property names an operation may not set or remove. `jcr:uuid`,
/// the lock properties and the other protected items are judged by the
/// session's protection rule (`write-session-semantics.md` §10.1), which
/// refuses them where their definition is protected and accepts them as
/// ordinary properties elsewhere.
fn check_property_name(path: &ContentPath, name: &str) -> EditResult<()> {
    let rule = if TOKEN_PROPERTIES.contains(&name) {
        Some((
            "R-authorizable",
            "token properties are owned by TokenValidator",
        ))
    } else if EXTERNAL_IDENTITY_PROPERTIES.contains(&name) {
        Some((
            "R-external-identity",
            "external identity properties are owned by ExternalIdentityValidator",
        ))
    } else {
        None
    };
    match rule {
        Some((rule, details)) => Err(EditError::rule(
            rule,
            path.as_str(),
            format!("{name}: {details}"),
        )),
        None => Ok(()),
    }
}

/// The state the hooks run against.
pub(crate) struct Hooks<'provider> {
    provider: &'provider dyn SegmentProvider,
    registry: NodeTypeRegistry<'provider>,
    after_root: NodeState<'provider>,
    names: NameValidator,
    registration: bool,
}

impl<'provider> Hooks<'provider> {
    /// Hooks over the commit that wrote `after_root`. The registry is read
    /// from `registry_root` — the after state with the registry compiled
    /// (`write-registration-and-blobs.md` §3.3), the after state itself when
    /// no type changed — and the namespaces from the after state, as Oak's
    /// hooks read them. A `registration` commit is a registry call's own
    /// write, which the session's protection rules do not judge (§1.4).
    pub(crate) fn new(
        provider: &'provider dyn SegmentProvider,
        registry_root: RecordIdentifier,
        after_root: RecordIdentifier,
        registration: bool,
    ) -> Result<Self> {
        let after_root = NodeState::new(provider, after_root);
        Ok(Self {
            provider,
            registry: NodeTypeRegistry::new(&NodeState::new(provider, registry_root))?,
            names: NameValidator::new(&after_root)?,
            after_root,
            registration,
        })
    }

    /// Runs every check over `changes`, and returns the default primary
    /// types `TypeEditor` writes for the reported nodes without one, by path
    /// (`write-session-semantics.md` §8.2).
    pub(crate) fn check(&self, changes: &[ContentChange]) -> EditResult<BTreeMap<String, String>> {
        let mut ancestors = BTreeSet::new();
        let mut owned_ancestors = BTreeSet::new();
        for change in changes {
            let access_control = is_access_control_content(&change.path);
            let mut parent = change.path.parent();
            while let Some(path) = parent {
                parent = path.parent();
                if !access_control {
                    owned_ancestors.insert(path.as_str().to_owned());
                }
                ancestors.insert(path.as_str().to_owned());
            }
            if change.scope == ChangeScope::Subtree
                && change.before.is_some()
                && change.after.is_none()
            {
                self.check_removed_child(&change.path)?;
            }
        }
        let defaults = self.default_primary_types(changes, &ancestors)?;
        let type_editor = TypeEditor::new(&self.registry, &defaults);
        for_each_node_change(self.provider, changes, |change: NodeChange<'_>| {
            self.check_node(&change)?;
            if !change.is_hidden() {
                type_editor.check(&change, self.after_parent(&change.path)?.as_ref())?;
            }
            self.names.check(&change)
        })?;
        for ancestor in ancestors {
            let path = ContentPath::parse(&ancestor).unwrap_or_else(|_| ContentPath::root());
            if defaults.contains_key(path.as_str())
                && let Some(node) = self.after_node(&path)?
            {
                // A defaulted ancestor's primary type changed: `TypeEditor`
                // validates it fully, as against a before state without one.
                type_editor.check(
                    &NodeChange {
                        path: path.clone(),
                        before: Some(node),
                        after: Some(node),
                    },
                    self.after_parent(&path)?.as_ref(),
                )?;
            }
            self.check_ancestor(&path, &defaults, owned_ancestors.contains(path.as_str()))?;
        }
        Ok(defaults)
    }

    /// `TypeEditor.childNodeChanged`'s default (§8.2): every reported node
    /// — an ancestor of a change, or a visible node of a change — without a
    /// `NAME` `jcr:primaryType` gets its parent's default child type,
    /// parents first; none available fails the commit with constraint 4.
    fn default_primary_types(
        &self,
        changes: &[ContentChange],
        ancestors: &BTreeSet<String>,
    ) -> EditResult<BTreeMap<String, String>> {
        let mut reported = ancestors.clone();
        for_each_node_change(
            self.provider,
            changes,
            |change: NodeChange<'_>| -> EditResult<()> {
                if change.after.is_some() && !change.is_hidden() {
                    reported.insert(change.path.as_str().to_owned());
                }
                Ok(())
            },
        )?;
        let mut defaults: BTreeMap<String, String> = BTreeMap::new();
        for path in reported {
            let path = ContentPath::parse(&path).unwrap_or_else(|_| ContentPath::root());
            let Some(node) = self.after_node(&path)? else {
                continue;
            };
            if node.template()?.primary_type.is_some() {
                continue;
            }
            let no_default = || {
                EditError::rule(
                    "TypeEditor",
                    path.as_str(),
                    "constraint 4: no default primary type available",
                )
            };
            let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
                return Err(no_default());
            };
            let Some(parent) = self.after_node(&parent_path)? else {
                return Err(no_default());
            };
            let effective = self.effective(&parent, &parent_path, &defaults)?;
            let default = effective.default_type(name)?.ok_or_else(no_default)?;
            defaults.insert(path.as_str().to_owned(), default);
        }
        Ok(defaults)
    }

    fn after_node(&self, path: &ContentPath) -> Result<Option<NodeState<'provider>>> {
        crate::writer::content_edit::snapshot::node_at(self.after_root, path)
    }

    fn after_parent(&self, path: &ContentPath) -> Result<Option<NodeState<'provider>>> {
        match path.parent() {
            Some(parent) => self.after_node(&parent),
            None => Ok(None),
        }
    }

    fn effective(
        &self,
        node: &NodeState<'_>,
        path: &ContentPath,
        defaults: &BTreeMap<String, String>,
    ) -> EditResult<EffectiveType<'provider>> {
        let template = node.template()?;
        EffectiveType::of(
            &self.registry,
            path,
            template
                .primary_type
                .as_deref()
                .or_else(|| defaults.get(path.as_str()).map(String::as_str)),
            &template.mixin_types,
        )
    }

    /// `childNodeDeleted`: a mandatory child cannot be removed.
    fn check_removed_child(&self, path: &ContentPath) -> EditResult<()> {
        let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
            return Ok(());
        };
        let Some(parent) = self.after_node(&parent_path)? else {
            return Ok(());
        };
        if parent.child_node(name)?.is_some() {
            return Ok(());
        }
        let effective = self.effective(&parent, &parent_path, &BTreeMap::new())?;
        if effective
            .mandatory_child_nodes()
            .iter()
            .any(|mandatory| mandatory == name)
        {
            return Err(EditError::rule(
                "TypeEditor",
                parent_path.as_str(),
                format!("constraint 26: mandatory child node {name} can not be removed"),
            ));
        }
        Ok(())
    }

    /// The §3.12 predicates for one reported node.
    fn check_node(&self, change: &NodeChange<'provider>) -> EditResult<()> {
        let path = &change.path;
        crate::writer::content_edit::system::check_changed_node(
            path,
            change.before.is_some(),
            self.registration,
        )?;
        if change.is_hidden() {
            return Ok(());
        }
        let name = path.name().unwrap_or("");
        let access_control_only = match (&change.before, &change.after) {
            (Some(before), Some(after)) => changes_only_access_control(before, after)?,
            _ => false,
        };
        for state in [&change.before, &change.after].into_iter().flatten() {
            if !access_control_only {
                self.check_state(path, name, state)?;
            }
            if change.before.is_none() || change.after.is_none() {
                // Every node of an arrived or departed subtree.
                for property in state.stored_properties()? {
                    if EXTERNAL_IDENTITY_PROPERTIES.contains(&property.name.as_str()) {
                        return Err(EditError::rule(
                            "R-external-identity",
                            path.as_str(),
                            format!("a subtree operation over a node carrying {}", property.name),
                        ));
                    }
                }
            }
        }
        if let Some(after) = &change.after {
            let template = after.template()?;
            if template
                .mixin_types
                .iter()
                .any(|mixin| mixin == "rep:MergeConflict")
            {
                return Err(EditError::rule(
                    "R-merge-conflict",
                    path.as_str(),
                    "ConflictValidator fails a commit carrying rep:MergeConflict",
                ));
            }
        }
        if let (Some(before), Some(after)) = (&change.before, &change.after) {
            for property in changed_properties(before, after)? {
                if TOKEN_PROPERTIES.contains(&property.as_str()) {
                    return Err(EditError::rule("R-authorizable", path.as_str(), property));
                }
                if EXTERNAL_IDENTITY_PROPERTIES.contains(&property.as_str()) {
                    return Err(EditError::rule(
                        "R-external-identity",
                        path.as_str(),
                        property,
                    ));
                }
            }
        }
        Ok(())
    }

    /// The type- and name-based predicates for one state of a reported
    /// node: R-authorizable. A node without a primary type is judged by
    /// its mixins (`TypeEditor` defaults it).
    fn check_state(
        &self,
        path: &ContentPath,
        name: &str,
        state: &NodeState<'provider>,
    ) -> EditResult<()> {
        let template = state.template()?;
        let primary = template.primary_type.as_deref().unwrap_or("nt:base");
        let is_type = |type_name: &str| -> EditResult<bool> {
            for direct in
                std::iter::once(primary).chain(template.mixin_types.iter().map(String::as_str))
            {
                if let Some(node_type) = self.registry.get(direct)?
                    && node_type.is_node_type(type_name)
                {
                    return Ok(true);
                }
                if direct == type_name {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        Self::check_authorizable(path, name, &is_type)
    }

    fn check_authorizable(
        path: &ContentPath,
        name: &str,
        is_type: &dyn Fn(&str) -> EditResult<bool>,
    ) -> EditResult<()> {
        if name == "rep:cache" || name == ".tokens" {
            return Err(EditError::rule(
                "R-authorizable",
                path.as_str(),
                format!("a {name} node"),
            ));
        }
        for authorizable in [
            "rep:Authorizable",
            "rep:AuthorizableFolder",
            "rep:Cache",
            "rep:Token",
        ] {
            if is_type(authorizable)? {
                return Err(EditError::rule(
                    "R-authorizable",
                    path.as_str(),
                    format!("a node of type {authorizable}; the user validators own it"),
                ));
            }
        }
        Ok(())
    }

    /// The predicates the diff applies to the nodes it passes through: a
    /// valid effective type (`TypeEditor` computes one for every changed
    /// node), no authorizable ancestor — unless only access-control content
    /// changed below it (`write-access-control.md` §5.2). A checked-in
    /// versionable ancestor is `VersionEditor`'s (`write-versioning.md`
    /// §4.1).
    fn check_ancestor(
        &self,
        path: &ContentPath,
        defaults: &BTreeMap<String, String>,
        owned: bool,
    ) -> EditResult<()> {
        let Some(node) = self.after_node(path)? else {
            return Ok(());
        };
        let effective = self.effective(&node, path, defaults)?;
        let template = node.template()?;
        let primary = template.primary_type.clone().unwrap_or_default();
        let is_type = |type_name: &str| -> EditResult<bool> {
            Ok(effective.is_node_type(type_name)
                || primary == type_name
                || template.mixin_types.iter().any(|mixin| mixin == type_name))
        };
        if owned {
            Self::check_authorizable(path, path.name().unwrap_or(""), &is_type)?;
        }
        Ok(())
    }
}

/// Whether `path` is at or below a policy node: content the
/// access-control code writes and validates itself.
fn is_access_control_content(path: &ContentPath) -> bool {
    path.segments()
        .any(|segment| ACCESS_CONTROL_NAMES.contains(&segment))
}

/// Whether a node's only changes are a policy-declaring mixin added or
/// removed (and its `:childOrder`): the change `setPolicy` or a principal
/// policy makes on the access-controlled node, which no authorizable rule
/// judges (`write-access-control.md` §4.5, §5.2).
fn changes_only_access_control(before: &NodeState<'_>, after: &NodeState<'_>) -> Result<bool> {
    for property in changed_properties(before, after)? {
        if property != "jcr:mixinTypes" && property != ":childOrder" {
            return Ok(false);
        }
    }
    let before_mixins = before.template()?.mixin_types.clone();
    let after_mixins = after.template()?.mixin_types.clone();
    Ok(before_mixins
        .iter()
        .filter(|mixin| !after_mixins.contains(mixin))
        .chain(
            after_mixins
                .iter()
                .filter(|mixin| !before_mixins.contains(mixin)),
        )
        .all(|mixin| ACCESS_CONTROL_MIXINS.contains(&mixin.as_str())))
}

/// The names of the properties added, changed or removed between two
/// states of a node.
pub(crate) fn changed_properties(
    before: &NodeState<'_>,
    after: &NodeState<'_>,
) -> Result<Vec<String>> {
    let before = before.properties()?;
    let after = after.properties()?;
    let mut names = Vec::new();
    for property in &after {
        if !before.iter().any(|old| old == property) {
            names.push(property.name.clone());
        }
    }
    for property in &before {
        if !after.iter().any(|new| new.name == property.name) {
            names.push(property.name.clone());
        }
    }
    Ok(names)
}
