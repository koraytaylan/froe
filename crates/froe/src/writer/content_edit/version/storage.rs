//! The version-storage layout (`write-versioning.md` §2): the history of a
//! versionable node at a path derived from its identifier, created with
//! its root version and labels node the first time the node is versionable
//! in a commit (`getOrCreateVersionHistory`, §2.1–§2.3); the history's
//! `rep:VersionablePaths` entry `VersionablePathHook` keeps (§2.4); and the
//! removal of an empty history whose versionable is gone (§4.3).
//!
//! Every write goes into one overlay over the commit's after state, read
//! back through it, as Oak's hooks read their builder.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::tree::internal::remove_child_at;
use crate::writer::content_edit::tree::{
    ContentChange, EditTree, EditedChild, EditedNode, NodeView, mixin_property_of, primary_type_of,
    set_mixin_property, set_primary_type_of, set_property,
};

use super::view::{children_of, is_versionable_state, property_of, types_of};
use super::{
    BASE_VERSION, FROZEN_NODE, ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, IS_CHECKED_OUT,
    PREDECESSORS, ROOT_VERSION, SUCCESSORS, VERSION_HISTORY, VERSION_LABELS, VERSION_STORAGE,
    VersionClock, VersionEvent, VersionEventKind, WORKSPACE_NAME, boolean, child_path,
    internal_failure, name, not_referenceable, oak_runtime_failure, reference, references,
    single_text, string,
};

/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS_EXCEPTION: &str = "StringIndexOutOfBoundsException";

/// What a hook writes into, and reads back from.
pub(crate) struct VersionWrites<'run, 'provider> {
    pub(crate) tree: EditTree<'provider>,
    pub(crate) registry: NodeTypeRegistry<'provider>,
    pub(crate) values: &'run mut SessionValues,
    pub(crate) clock: &'run VersionClock,
    pub(crate) events: &'run mut Vec<VersionEvent>,
    /// §2.3: whether frozen nodes get a `jcr:uuid`.
    pub(crate) frozen_referenceable: bool,
}

/// A history `getOrCreateVersionHistory` returned.
pub(crate) struct History {
    pub(crate) path: ContentPath,
    /// Its `jcr:uuid`: an existing history may lack one, which fails Oak's
    /// commit only where `uuidFromNode(history)` reads it.
    pub(crate) identifier: Option<String>,
}

impl History {
    /// `uuidFromNode(history)`.
    pub(crate) fn required_identifier(&self) -> EditResult<&str> {
        self.identifier
            .as_deref()
            .ok_or_else(|| not_referenceable(&self.path))
    }
}

impl<'run, 'provider> VersionWrites<'run, 'provider> {
    /// An overlay over the content root `root` of the super-root `head`,
    /// with the registry it holds.
    pub(crate) fn new(
        provider: &'provider dyn SegmentProvider,
        head: RecordIdentifier,
        root: RecordIdentifier,
        values: &'run mut SessionValues,
        clock: &'run VersionClock,
        events: &'run mut Vec<VersionEvent>,
    ) -> Result<Self> {
        let registry = NodeTypeRegistry::new(&NodeState::new(provider, root))?;
        let frozen_referenceable = is_frozen_node_referenceable(&registry)?;
        Ok(Self {
            tree: EditTree::over_root(provider, head, root)?,
            registry,
            values,
            clock,
            events,
            frozen_referenceable,
        })
    }

    pub(crate) fn provider(&self) -> &'provider dyn SegmentProvider {
        self.tree.provider()
    }

    /// The node at `path` as the overlay holds it.
    pub(crate) fn view(&self, path: &ContentPath) -> Result<Option<NodeView<'_, 'provider>>> {
        self.tree.view(path)
    }

    /// A property of the node at `path`; `None` when either is absent.
    pub(crate) fn property(&self, path: &ContentPath, name: &str) -> Result<Option<TypedProperty>> {
        match self.view(path)? {
            Some(view) => property_of(self.provider(), &view, name),
            None => Ok(None),
        }
    }

    /// The single-valued text of a property, as `getValue(STRING)`.
    pub(crate) fn text(&self, path: &ContentPath, name: &str) -> Result<Option<String>> {
        Ok(self
            .property(path, name)?
            .and_then(|property| single_text(&property)))
    }

    /// The overlay node at `path`, created (without a type) along the way
    /// when `create` is set.
    pub(crate) fn node_mut(
        &mut self,
        path: &ContentPath,
        create: bool,
    ) -> Result<Option<&mut EditedNode>> {
        let segments: Vec<&str> = path.segments().collect();
        self.tree.node_at_segments(&segments, create)
    }

    /// Sets (`Some`) or removes (`None`) a property of the existing node at
    /// `path`. Every caller writes a node it has just read or written; a
    /// missing one (Oak's `IllegalStateException("This builder does not
    /// exist")`) is froe's own fault.
    pub(crate) fn set(
        &mut self,
        path: &ContentPath,
        property: &str,
        value: Option<TypedProperty>,
    ) -> EditResult<()> {
        let provider = self.provider();
        let node = self
            .node_mut(path, false)?
            .ok_or_else(|| internal_failure(path, "the node the version code writes is missing"))?;
        set_property(provider, node, property, value)?;
        Ok(())
    }

    /// Puts the new node `node` at `parent/name`.
    pub(crate) fn place(
        &mut self,
        parent: &ContentPath,
        child: &str,
        node: EditedNode,
    ) -> EditResult<()> {
        let parent_node = self
            .node_mut(parent, false)?
            .ok_or_else(|| internal_failure(parent, "the parent of a version node is missing"))?;
        parent_node
            .children
            .insert(child.to_owned(), EditedChild::Present(Box::new(node)));
        Ok(())
    }

    /// Removes the node at `path`.
    pub(crate) fn remove(&mut self, path: &ContentPath) -> Result<()> {
        let (Some(parent), Some(child)) = (path.parent(), path.name()) else {
            return Ok(());
        };
        let segments: Vec<String> = parent.segments().map(str::to_owned).collect();
        remove_child_at(&mut self.tree, &segments, child)
    }

    /// The child names of the node at `path`, in stored order.
    pub(crate) fn child_names(&self, path: &ContentPath) -> Result<Vec<String>> {
        match self.view(path)? {
            Some(view) => Ok(children_of(self.provider(), &view)?
                .into_iter()
                .map(|(child, _)| child)
                .collect()),
            None => Ok(Vec::new()),
        }
    }

    /// A random identifier for `property` of `path`, logged.
    pub(crate) fn identifier(&mut self, path: &ContentPath, property: &str) -> Result<String> {
        self.values.identifier(path, property)
    }

    /// A `DATE` for `property` of `path` at `milliseconds`, logged.
    pub(crate) fn date(
        &mut self,
        path: &ContentPath,
        property: &str,
        milliseconds: i64,
    ) -> EditResult<TypedProperty> {
        let offset = self.clock.offset_minutes();
        // `ISO8601.format(Calendar.getInstance())` throws for a year past
        // 9999 (Jackrabbit's `IllegalArgumentException`).
        let text = self
            .values
            .clock_time(path, property, milliseconds, offset)
            .ok_or_else(|| {
                oak_runtime_failure(
                    path,
                    ILLEGAL_ARGUMENT_EXCEPTION,
                    format!(
                        "Calendar has more than four year digits, cannot be formatted as \
                         ISO8601 (epoch milliseconds {milliseconds})"
                    ),
                )
            })?;
        Ok(TypedProperty::single(TypedValue::Date(text)))
    }

    /// Records what versioning did.
    pub(crate) fn event(
        &mut self,
        kind: VersionEventKind,
        path: &ContentPath,
        detail: Option<String>,
    ) {
        self.events.push(VersionEvent {
            kind,
            path: path.as_str().to_owned(),
            detail,
        });
    }

    /// The versionable's `jcr:uuid` (`Utils.uuidFromNode`); a versionable
    /// without one fails Oak's commit.
    pub(crate) fn versionable_identifier(&self, versionable: &ContentPath) -> EditResult<String> {
        self.text(versionable, "jcr:uuid")?
            .ok_or_else(|| not_referenceable(versionable))
    }

    /// `getOrCreateVersionHistory(versionable, info)` (§2.1), `copied_from`
    /// being the commit info's `jcr:copiedFrom`.
    pub(crate) fn get_or_create_history(
        &mut self,
        versionable: &ContentPath,
        copied_from: Option<&str>,
    ) -> EditResult<History> {
        let identifier = self.versionable_identifier(versionable)?;
        let path = history_path(&identifier, versionable)?;
        // `VersionHook` only runs where version storage exists (its editor
        // providers return none otherwise); `VersionablePathHook` enters
        // `jcr:system/jcr:versionStorage` with `child`, creating both
        // untyped when they are missing, as this walk does.
        let provider = self.provider();
        let mut current = storage_root();
        let last = path.segments().count() - 1;
        for (index, segment) in path.segments().enumerate().skip(2) {
            current = child_path(&current, segment);
            let node = self.node_mut(&current, true)?.ok_or_else(|| {
                internal_failure(&current, "version storage could not be entered")
            })?;
            if primary_type_of(provider, node)?.is_none() {
                let primary = if index == last {
                    "nt:versionHistory"
                } else {
                    "rep:versionStorage"
                };
                set_primary_type_of(provider, node, primary)?;
            }
        }
        if let Some(copied_from) = copied_from {
            self.set(
                &path,
                "jcr:copiedFrom",
                Some(TypedProperty::single(TypedValue::WeakReference(
                    copied_from.to_owned(),
                ))),
            )?;
        }
        let root_version = child_path(&path, ROOT_VERSION);
        let history_identifier = if self.tree.exists(&root_version)? {
            let history_identifier = self.text(&path, "jcr:uuid")?;
            if self.property(versionable, VERSION_HISTORY)?.is_none() {
                // `connectHistory(…, uuidFromNode(node), versionable)`.
                let connected = history_identifier
                    .clone()
                    .ok_or_else(|| not_referenceable(&path))?;
                self.connect_history(versionable, &path, &connected)?;
            }
            history_identifier
        } else {
            self.set(&path, "jcr:versionableUuid", Some(string(&identifier)))?;
            let history_identifier = self.identifier(&path, "jcr:uuid")?;
            self.set(&path, "jcr:uuid", Some(string(&history_identifier)))?;
            let labels = EditedNode {
                placed: true,
                primary_type: Some("nt:versionLabels".to_owned()),
                ..EditedNode::default()
            };
            self.place(&path, VERSION_LABELS, labels)?;
            self.create_root_version(&path, &history_identifier, versionable, &identifier)?;
            self.event(VersionEventKind::HistoryCreated, versionable, None);
            Some(history_identifier)
        };
        Ok(History {
            path,
            identifier: history_identifier,
        })
    }

    /// `createRootVersion` (§2.2): the root version, its incomplete frozen
    /// node, and the versionable's version properties.
    fn create_root_version(
        &mut self,
        history: &ContentPath,
        history_identifier: &str,
        versionable: &ContentPath,
        versionable_identifier: &str,
    ) -> EditResult<()> {
        let path = child_path(history, ROOT_VERSION);
        let version_identifier = self.identifier(&path, "jcr:uuid")?;
        let created = self.date(&path, "jcr:created", self.clock.root_version_time())?;
        let mut version = new_node("nt:version");
        version
            .properties
            .insert("jcr:uuid".to_owned(), Some(string(&version_identifier)));
        version
            .properties
            .insert("jcr:created".to_owned(), Some(created));
        version
            .properties
            .insert(PREDECESSORS.to_owned(), Some(references(&[])));
        version
            .properties
            .insert(SUCCESSORS.to_owned(), Some(references(&[])));
        let frozen_path = child_path(&path, FROZEN_NODE);
        let frozen = self.frozen_identity(&frozen_path, versionable, versionable_identifier)?;
        version.children.insert(
            FROZEN_NODE.to_owned(),
            EditedChild::Present(Box::new(frozen)),
        );
        self.place(history, ROOT_VERSION, version)?;
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(true)))?;
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(history_identifier)),
        )?;
        self.set(
            versionable,
            BASE_VERSION,
            Some(reference(&version_identifier)),
        )?;
        self.set(
            versionable,
            PREDECESSORS,
            Some(references(&[version_identifier])),
        )?;
        Ok(())
    }

    /// `initFrozen` (§3.4 step 1): a frozen node's identity — its own
    /// `jcr:uuid` when frozen nodes are referenceable, the source's
    /// identifier, primary type and mixins.
    pub(crate) fn frozen_identity(
        &mut self,
        frozen_path: &ContentPath,
        source: &ContentPath,
        source_identifier: &str,
    ) -> EditResult<EditedNode> {
        let view = self
            .view(source)?
            .ok_or_else(|| internal_failure(source, "the node to freeze is missing"))?;
        let (primary, mixins) = types_of(self.provider(), &view)?;
        self.frozen_identity_of(frozen_path, source, source_identifier, primary, &mixins)
    }

    /// [`Self::frozen_identity`] from the source's types.
    pub(crate) fn frozen_identity_of(
        &mut self,
        frozen_path: &ContentPath,
        source: &ContentPath,
        source_identifier: &str,
        primary: Option<String>,
        mixins: &[String],
    ) -> EditResult<EditedNode> {
        let primary = primary.ok_or_else(|| no_primary_type(source))?;
        let mut frozen = new_node("nt:frozenNode");
        if self.frozen_referenceable {
            let identifier = self.identifier(frozen_path, "jcr:uuid")?;
            frozen
                .properties
                .insert("jcr:uuid".to_owned(), Some(string(&identifier)));
        }
        frozen
            .properties
            .insert("jcr:frozenUuid".to_owned(), Some(string(source_identifier)));
        frozen
            .properties
            .insert("jcr:frozenPrimaryType".to_owned(), Some(name(&primary)));
        if !mixins.is_empty() {
            frozen.properties.insert(
                "jcr:frozenMixinTypes".to_owned(),
                Some(crate::writer::content_edit::tree::names_property(
                    mixins.to_vec(),
                )),
            );
        }
        Ok(frozen)
    }

    /// `connectHistory` (§2.1 step 6): a versionable without
    /// `jcr:versionHistory` whose history exists is attached to its root
    /// version, checked out.
    fn connect_history(
        &mut self,
        versionable: &ContentPath,
        history: &ContentPath,
        history_identifier: &str,
    ) -> EditResult<()> {
        let root_version = child_path(history, ROOT_VERSION);
        let root_identifier = self
            .text(&root_version, "jcr:uuid")?
            .ok_or_else(|| not_referenceable(&root_version))?;
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(true)))?;
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(history_identifier)),
        )?;
        self.set(versionable, BASE_VERSION, Some(reference(&root_identifier)))?;
        self.set(
            versionable,
            PREDECESSORS,
            Some(references(&[root_identifier])),
        )?;
        Ok(())
    }

    /// `removeEmptyHistory` (§4.3) for a versionable whose identifier was
    /// `identifier`: a history with no version but the root and no label
    /// is removed; the intermediates stay. `getVersionHistory` fails the
    /// commit when the history is missing.
    pub(crate) fn remove_empty_history(
        &mut self,
        versionable: &ContentPath,
        identifier: &str,
    ) -> EditResult<()> {
        let history = history_path(identifier, versionable)?;
        if !self.tree.exists(&history)? {
            return Err(oak_runtime_failure(
                versionable,
                ILLEGAL_ARGUMENT_EXCEPTION,
                "No version history for this node",
            ));
        }
        for child in self.child_names(&history)? {
            if child == ROOT_VERSION {
                continue;
            }
            let child_path = child_path(&history, &child);
            let Some(view) = self.view(&child_path)? else {
                continue;
            };
            let (primary, mixins) = types_of(self.provider(), &view)?;
            if self.is_type(primary.as_deref(), &mixins, "nt:version")? {
                return Ok(());
            }
        }
        let labels = child_path(&history, VERSION_LABELS);
        if let Some(view) = self.view(&labels)? {
            let provider = self.provider();
            for (_, property) in super::view::properties_of(provider, &view)? {
                if property.property_type() == crate::content::property::PropertyType::Reference {
                    return Ok(());
                }
            }
        }
        self.remove(&history)?;
        self.event(VersionEventKind::HistoryRemoved, &history, None);
        Ok(())
    }

    /// `TypePredicate`: the primary type or a mixin is, or has as a
    /// supertype, `wanted`.
    pub(crate) fn is_type(
        &self,
        primary: Option<&str>,
        mixins: &[String],
        wanted: &str,
    ) -> Result<bool> {
        for type_name in primary.into_iter().chain(mixins.iter().map(String::as_str)) {
            if type_name == wanted {
                return Ok(true);
            }
            if let Some(node_type) = self.registry.get(type_name)?
                && node_type.is_node_type(wanted)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `VersionablePathHook` for one versionable node at `path` whose
    /// `jcr:versionHistory` the commit added or changed (§2.4).
    fn record_versionable_path(&mut self, path: &ContentPath) -> EditResult<()> {
        let history = self.get_or_create_history(path, None)?;
        let provider = self.provider();
        let node = self
            .node_mut(&history.path, false)?
            .ok_or_else(|| internal_failure(&history.path, "the version history is missing"))?;
        if mixin_property_of(provider, node)?.is_none() {
            set_mixin_property(
                provider,
                node,
                Some(vec!["rep:VersionablePaths".to_owned()]),
            )?;
        }
        set_property(
            provider,
            node,
            WORKSPACE_NAME,
            Some(TypedProperty::single(TypedValue::Path(
                path.as_str().to_owned(),
            ))),
        )?;
        Ok(())
    }
}

/// A node the version code creates, of `primary`.
pub(crate) fn new_node(primary: &str) -> EditedNode {
    EditedNode {
        placed: true,
        primary_type: Some(primary.to_owned()),
        ..EditedNode::default()
    }
}

/// `/jcr:system/jcr:versionStorage`.
pub(crate) fn storage_root() -> ContentPath {
    ContentPath::parse(VERSION_STORAGE).unwrap_or_else(|_| unreachable!("a valid path"))
}

/// `Utils.primaryTypeOf` on a node without a `NAME` `jcr:primaryType`.
pub(crate) fn no_primary_type(path: &ContentPath) -> EditError {
    oak_runtime_failure(
        path,
        ILLEGAL_STATE_EXCEPTION,
        "Node does not have a jcr:primaryType",
    )
}

/// The history of the versionable at `versionable` identified by
/// `identifier`, as `getOrCreateVersionHistory` and `getVersionHistory`
/// walk it (§2.1): `getVersionHistoryPath` — the first three pairs of
/// UTF-16 units of the identifier, then the identifier, joined by
/// `PathUtils.concat` — entered element by element below version storage.
/// An identifier shorter than six units fails `String.substring`; a `/`
/// in it nests the history deeper, as Oak's walk does, an absolute part
/// failing `concat` and an empty element failing the builder's name check.
pub(crate) fn history_path(identifier: &str, versionable: &ContentPath) -> EditResult<ContentPath> {
    const SLASH: u16 = b'/' as u16;
    let units: Vec<u16> = identifier.encode_utf16().collect();
    let mut relative: Vec<u16> = Vec::new();
    for index in 0..3 {
        let (begin, end) = (index * 2, index * 2 + 2);
        let Some(pair) = units.get(begin..end) else {
            return Err(oak_runtime_failure(
                versionable,
                STRING_INDEX_OUT_OF_BOUNDS_EXCEPTION,
                format!("begin {begin}, end {end}, length {}", units.len()),
            ));
        };
        relative = java_concat(versionable, &relative, pair)?;
    }
    relative = java_concat(versionable, &relative, &units)?;
    let mut path = storage_root();
    // A pair splitting a surrogate pair leaves a lone surrogate in an
    // element: a name only Java holds, stored as `?` under the hash of
    // the Java string ([`crate::java_name`]).
    let start = usize::from(relative.first() == Some(&SLASH));
    let mut elements: Vec<&[u16]> = relative[start..].split(|unit| *unit == SLASH).collect();
    if relative.len() > start && relative.last() == Some(&SLASH) {
        elements.pop();
    }
    if relative.len() == start {
        elements.clear();
    }
    for element in elements {
        if element.is_empty() {
            return Err(oak_runtime_failure(
                versionable,
                ILLEGAL_ARGUMENT_EXCEPTION,
                "Invalid name: ",
            ));
        }
        path = child_path(&path, &crate::java_name::name_of_units(element));
    }
    Ok(path)
}

/// `PathUtils.concat(parent, sub)`, over UTF-16 units.
fn java_concat(versionable: &ContentPath, parent: &[u16], sub: &[u16]) -> EditResult<Vec<u16>> {
    const SLASH: u16 = b'/' as u16;
    if parent.is_empty() {
        return Ok(sub.to_vec());
    }
    if sub.is_empty() {
        return Ok(parent.to_vec());
    }
    if sub[0] == SLASH {
        return Err(oak_runtime_failure(
            versionable,
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!(
                "Cannot append absolute path {}",
                crate::java_name::units_stored_form(sub)
            ),
        ));
    }
    let mut joined = parent.to_vec();
    if parent != [SLASH] {
        joined.push(SLASH);
    }
    joined.extend_from_slice(sub);
    Ok(joined)
}

/// `Utils.isFrozenNodeReferenceable` (§2.3): a supertype of
/// `nt:frozenNode` is, or has as a supertype, `mix:referenceable`.
fn is_frozen_node_referenceable(registry: &NodeTypeRegistry<'_>) -> Result<bool> {
    let Some(frozen) = registry.get("nt:frozenNode")? else {
        return Ok(false);
    };
    for supertype in &frozen.supertypes {
        if supertype == "mix:referenceable" {
            return Ok(true);
        }
        if let Some(node_type) = registry.get(supertype)?
            && node_type.is_node_type("mix:referenceable")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `VersionablePathHook.processCommit` (§2.4) over a commit's `changes`
/// from `before` to the content root `root` of `head`, which `IndexUpdate`
/// has already indexed: every node versionable after the commit whose
/// `jcr:versionHistory` the commit added or changed gets its path on its
/// history. `None` when nothing is written.
pub(crate) fn versionable_paths<'provider>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    root: RecordIdentifier,
    changes: &[ContentChange],
    values: &mut SessionValues,
    clock: &VersionClock,
    events: &mut Vec<VersionEvent>,
) -> EditResult<Option<EditTree<'provider>>> {
    let registry = NodeTypeRegistry::new(&NodeState::new(provider, root))?;
    let mut found: Vec<ContentPath> = Vec::new();
    for_each_node_change(
        provider,
        changes,
        |change: NodeChange<'_>| -> EditResult<()> {
            if change.is_hidden() {
                return Ok(());
            }
            let Some(after) = &change.after else {
                return Ok(());
            };
            let Some(history) = after.property(VERSION_HISTORY)? else {
                return Ok(());
            };
            let before = match &change.before {
                Some(before) => before.property(VERSION_HISTORY)?,
                None => None,
            };
            if before.as_ref() != Some(&history) && is_versionable_state(&registry, after)? {
                found.push(change.path.clone());
            }
            Ok(())
        },
    )?;
    if found.is_empty() {
        return Ok(None);
    }
    let mut writes = VersionWrites::new(provider, head, root, values, clock, events)?;
    for path in &found {
        writes.record_versionable_path(path)?;
    }
    Ok(Some(writes.tree))
}

#[cfg(test)]
mod tests {
    use super::history_path;
    use crate::writer::content_edit::model::ContentPath;
    use crate::writer::content_edit::problem::{EditError, EditProblem};

    fn placed(identifier: &str) -> Result<String, (String, String)> {
        let versionable = ContentPath::parse("/content/v").unwrap();
        match history_path(identifier, &versionable) {
            Ok(path) => Ok(path.as_str().to_owned()),
            Err(EditError::Refused {
                problem: EditProblem::Refused { rule, details, .. },
                ..
            }) => Err((rule.to_owned(), details)),
            Err(other) => panic!("{other}"),
        }
    }

    #[test]
    fn a_history_is_placed_by_the_identifiers_first_three_pairs() {
        assert_eq!(
            placed("0f1e2d3c-4b5a-4697-8877-665544332211").unwrap(),
            "/jcr:system/jcr:versionStorage/0f/1e/2d/0f1e2d3c-4b5a-4697-8877-665544332211"
        );
    }

    #[test]
    fn a_short_identifier_fails_substring_as_java_does() {
        assert_eq!(
            placed("abcde"),
            Err((
                "StringIndexOutOfBoundsException".to_owned(),
                "begin 4, end 6, length 5".to_owned()
            ))
        );
        assert_eq!(
            placed("a"),
            Err((
                "StringIndexOutOfBoundsException".to_owned(),
                "begin 0, end 2, length 1".to_owned()
            ))
        );
    }

    #[test]
    fn a_slash_nests_the_history_as_oaks_walk_does() {
        assert_eq!(
            placed("abcdef/x").unwrap(),
            "/jcr:system/jcr:versionStorage/ab/cd/ef/abcdef/x"
        );
        assert_eq!(
            placed("abcdefgh/i/j").unwrap(),
            "/jcr:system/jcr:versionStorage/ab/cd/ef/abcdefgh/i/j"
        );
    }

    #[test]
    fn a_pair_splitting_a_character_names_a_node_only_java_holds() {
        // "a\u{1F600}bcdefgh": the pairs "a\uD83D" and "\uDE00b" keep lone
        // surrogates, stored as `?` under the hashes of the Java strings.
        let path = placed("a\u{1F600}bcdefgh").unwrap();
        assert_eq!(
            crate::java_name::scrub(&path),
            "/jcr:system/jcr:versionStorage/a?/?b/cd/a\u{1F600}bcdefgh"
        );
        let elements: Vec<&str> = path.split('/').collect();
        assert_eq!(
            crate::java_name::java_units(elements[3]),
            [u16::from(b'a'), 0xD83D]
        );
        assert_eq!(
            crate::java_name::java_units(elements[4]),
            [0xDE00, u16::from(b'b')]
        );
        assert_eq!(elements[5], "cd");
    }

    #[test]
    fn an_absolute_part_or_an_empty_name_fails_as_oak_does() {
        assert_eq!(
            placed("ab/def"),
            Err((
                "IllegalArgumentException".to_owned(),
                "Cannot append absolute path /d".to_owned()
            ))
        );
        assert_eq!(
            placed("a/cdef"),
            Err((
                "IllegalArgumentException".to_owned(),
                "Invalid name: ".to_owned()
            ))
        );
    }
}
