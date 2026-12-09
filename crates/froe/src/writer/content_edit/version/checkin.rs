//! What `ReadWriteVersionManager` writes when `VersionEditor` sees a
//! versionable's `jcr:isCheckedOut` change (`write-versioning.md` §3.1–
//! §3.6): a new version with its frozen node, its name (§3.2), the
//! predecessors' successors in `HashSet` order (§3.3), and the check-out;
//! and what the history calls of §3.7–§3.8 write — labels and version
//! removal with its relinking.

use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{
    EditedChild, EditedNode, set_primary_type_of, set_property,
};

use super::storage::{VersionWrites, new_node};
use super::{
    BASE_VERSION, FROZEN_NODE, ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, IS_CHECKED_OUT,
    PREDECESSORS, ROOT_VERSION, SUCCESSORS, VERSION_HISTORY, VERSION_LABELS, VersionEventKind,
    boolean, child_path, internal_failure, null_pointer, oak_runtime_failure, reference,
    references, string, texts, value_text,
};

/// `java.lang.NumberFormatException`.
const NUMBER_FORMAT_EXCEPTION: &str = "NumberFormatException";

impl VersionWrites<'_, '_> {
    /// The name of the child of `history` whose `jcr:uuid` is
    /// `identifier`: `getVersionById`'s scan, which `removeVersion` and the
    /// base version's lookup use.
    pub(crate) fn version_named_by(
        &self,
        history: &ContentPath,
        identifier: &str,
    ) -> EditResult<Option<String>> {
        for child in self.child_names(history)? {
            if self
                .text(&child_path(history, &child), "jcr:uuid")?
                .as_deref()
                == Some(identifier)
            {
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    /// `IdentifierManager.getPath(identifier)` over the overlay, which is
    /// the commit's state before `IndexUpdate`: an absolute path is
    /// itself; otherwise the part up to the first `/` must be a UUID
    /// (`IllegalArgumentException` otherwise), resolved through the `uuid`
    /// index — a node no longer carrying it is no result, as the query
    /// re-reads it — and the rest walked as child names. Without a `uuid`
    /// index the query traverses; froe then looks in `history`, the only
    /// place a version lives. `None` when nothing exists there.
    pub(crate) fn path_of(
        &self,
        history: &ContentPath,
        identifier: &str,
    ) -> EditResult<Option<ContentPath>> {
        if identifier.starts_with('/') {
            let Ok(path) = ContentPath::parse(identifier) else {
                return Ok(None);
            };
            return Ok(self.view(&path)?.is_some().then_some(path));
        }
        let (uuid, rest) = match identifier.split_once('/') {
            Some((uuid, rest)) => (uuid, Some(rest)),
            None => (identifier, None),
        };
        if !crate::writer::content_edit::hooks::is_valid_uuid(uuid) {
            return Err(oak_runtime_failure(
                history,
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!("Not a valid identifier '{identifier}'"),
            ));
        }
        let Some(mut path) = self.node_with_uuid(history, uuid)? else {
            return Ok(None);
        };
        for element in rest.into_iter().flat_map(|rest| rest.split('/')) {
            if element.is_empty() {
                continue;
            }
            path = child_path(&path, element);
        }
        Ok(self.view(&path)?.is_some().then_some(path))
    }

    /// The node the `uuid` index lists for `uuid`, when it still carries
    /// it.
    fn node_with_uuid(&self, history: &ContentPath, uuid: &str) -> EditResult<Option<ContentPath>> {
        let index = ContentPath::root()
            .stored_child("oak:index")
            .stored_child("uuid");
        if self.view(&index)?.is_none() {
            return Ok(self
                .version_named_by(history, uuid)?
                .map(|name| child_path(history, &name)));
        }
        let entry = index.stored_child(":index").stored_child(uuid);
        let Some(path) = self
            .property(&entry, "entry")?
            .and_then(|entry| entry.values().first().map(value_text))
            .and_then(|text| ContentPath::parse(&text).ok())
        else {
            return Ok(None);
        };
        Ok((self.text(&path, "jcr:uuid")?.as_deref() == Some(uuid)).then_some(path))
    }

    /// `PathUtils.getName(getIdentifierManager().getPath(identifier))`
    /// (§3.2 step 2): an identifier resolving to nothing is `getName(null)`'s
    /// `NullPointerException`.
    fn predecessor_name(&self, history: &ContentPath, identifier: &str) -> EditResult<String> {
        let path = self.path_of(history, identifier)?.ok_or_else(|| {
            null_pointer(
                history,
                format!(
                    "the predecessor {identifier} resolves to no node: \
                     PathUtils.getName(getIdentifierManager().getPath(id)) of null"
                ),
            )
        })?;
        Ok(path.name().unwrap_or_default().to_owned())
    }

    /// `checkin` (§3.1, commit side): a new version of the versionable at
    /// `versionable`, which ends checked in with it as its base version.
    pub(crate) fn checkin(&mut self, versionable: &ContentPath) -> EditResult<()> {
        let history = self.get_or_create_history(versionable, None)?;
        // `createVersion`'s `Validate.checkState(hasProperty(PREDECESSORS))`
        // and `calculateVersion`'s "is empty" check: both throw an
        // `IllegalStateException` out of the commit. A checked-in node
        // moved over a checked-out one in one save (§4.5, case 19) meets
        // the second, its check-in having cleared the list.
        let Some(predecessors) = self.property(versionable, PREDECESSORS)? else {
            return Err(EditError::rule(
                ILLEGAL_STATE_EXCEPTION,
                versionable.as_str(),
                "IllegalStateException (createVersion: jcr:predecessors is missing)",
            ));
        };
        let predecessors = texts(&predecessors);
        if predecessors.is_empty() {
            let identifier = self.versionable_identifier(versionable)?;
            return Err(EditError::rule(
                ILLEGAL_STATE_EXCEPTION,
                versionable.as_str(),
                format!("Mandatory jcr:predecessors property is empty on node {identifier}"),
            ));
        }
        let name = self.calculate_version(&history.path, &predecessors)?;
        let path = child_path(&history.path, &name);
        // `vHistory.child(name)`: a name §3.2 step 4 gives to an existing
        // version (after a removal lowered the root's successor count)
        // reuses that node — its version properties overwritten, the rest
        // of it kept — and its frozen node is rewritten in place.
        let reused = self.view(&path)?.is_some();
        let identifier = self.identifier(&path, "jcr:uuid")?;
        let base_created = self.base_version_created(versionable, &history.path)?;
        let time = self.clock.check_in_time(base_created);
        let created = self.date(&path, "jcr:created", time)?;
        let mut version = new_node("nt:version");
        version
            .properties
            .insert("jcr:uuid".to_owned(), Some(string(&identifier)));
        version
            .properties
            .insert("jcr:created".to_owned(), Some(created));
        version
            .properties
            .insert(PREDECESSORS.to_owned(), Some(references(&predecessors)));
        version
            .properties
            .insert(SUCCESSORS.to_owned(), Some(references(&[])));
        if reused {
            self.overlay(&path, version)?;
        } else {
            self.place(&history.path, &name, version)?;
        }
        for predecessor in &predecessors {
            self.add_successor(&history.path, predecessor, &identifier)?;
        }
        let versionable_identifier = self.versionable_identifier(versionable)?;
        let frozen_path = child_path(&path, FROZEN_NODE);
        let frozen = self.freeze(versionable, &versionable_identifier, &frozen_path)?;
        if reused {
            self.overlay(&frozen_path, frozen)?;
        } else {
            self.place(&path, FROZEN_NODE, frozen)?;
        }
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(false)))?;
        let history_identifier = history.required_identifier()?.to_owned();
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(&history_identifier)),
        )?;
        self.set(versionable, BASE_VERSION, Some(reference(&identifier)))?;
        self.set(versionable, PREDECESSORS, Some(references(&[])))?;
        self.event(VersionEventKind::Checkin, versionable, Some(name));
        Ok(())
    }

    /// Writes `fresh` over the node at `path` as Oak's builder calls write
    /// over an existing node (§3.2 step 4): the type and every property
    /// `fresh` sets are set, everything else the node holds stays, and
    /// each child is written over the existing one of its name, or added.
    /// `initFrozen` removes `jcr:frozenMixinTypes` from a frozen node
    /// whose source has no mixins.
    fn overlay(&mut self, path: &ContentPath, fresh: EditedNode) -> EditResult<()> {
        let provider = self.provider();
        let node = self
            .node_mut(path, true)?
            .ok_or_else(|| internal_failure(path, "a reused version node could not be entered"))?;
        if let Some(primary) = &fresh.primary_type {
            set_primary_type_of(provider, node, primary)?;
        }
        if fresh.primary_type.as_deref() == Some("nt:frozenNode")
            && !fresh.properties.contains_key("jcr:frozenMixinTypes")
        {
            set_property(provider, node, "jcr:frozenMixinTypes", None)?;
        }
        for (name, value) in fresh.properties {
            set_property(provider, node, &name, value)?;
        }
        for (child, edited) in fresh.children {
            if let EditedChild::Present(child_node) = edited {
                self.overlay(&child_path(path, &child), *child_node)?;
            }
        }
        Ok(())
    }

    /// The `jcr:created` of the versionable's base version, in epoch
    /// milliseconds, which the next check-in's time must pass (OAK-7512).
    fn base_version_created(
        &self,
        versionable: &ContentPath,
        history: &ContentPath,
    ) -> EditResult<Option<i64>> {
        let Some(base) = self.text(versionable, BASE_VERSION)? else {
            return Ok(None);
        };
        let Some(name) = self.version_named_by(history, &base)? else {
            return Ok(None);
        };
        Ok(self
            .text(&child_path(history, &name), "jcr:created")?
            .and_then(|created| crate::java::parse_epoch_milliseconds(&created)))
    }

    /// `calculateVersion` (§3.2).
    fn calculate_version(
        &self,
        history: &ContentPath,
        predecessors: &[String],
    ) -> EditResult<String> {
        let mut best: Option<String> = None;
        for predecessor in predecessors {
            let name = self.predecessor_name(history, predecessor)?;
            let length = |text: &str| text.encode_utf16().count();
            if best
                .as_deref()
                .is_none_or(|current| length(&name) < length(current))
            {
                best = Some(name);
            }
        }
        let best = best.unwrap_or_default();
        match best.rfind('.') {
            Some(dot) if dot > 0 => {
                let suffix = &best[dot + 1..];
                let number = java_parse_int(suffix).ok_or_else(|| {
                    oak_runtime_failure(
                        history,
                        NUMBER_FORMAT_EXCEPTION,
                        format!("For input string: \"{suffix}\""),
                    )
                })?;
                let mut candidate = format!("{}{}", &best[..=dot], number.wrapping_add(1));
                let mut base = best.clone();
                while self.view(&child_path(history, &candidate))?.is_some() {
                    base.push_str(".0");
                    candidate.clone_from(&base);
                }
                Ok(candidate)
            }
            _ => {
                // `Validate.checkState(history.hasChildNode(JCR_ROOTVERSION))`
                // holds: `getOrCreateVersionHistory` made it.
                let root = child_path(history, ROOT_VERSION);
                let count = self
                    .property(&root, SUCCESSORS)?
                    .ok_or_else(|| {
                        null_pointer(
                            &root,
                            "the root version has no jcr:successors: \
                             getProperty(JCR_SUCCESSORS).count()",
                        )
                    })?
                    .values()
                    .len();
                Ok(format!("{}.0", count + 1))
            }
        }
    }

    /// Adds `successor` to the `jcr:successors` of the child of `history`
    /// named as the node `predecessor` resolves to: a `HashSet` of the old
    /// values and the new one, written in its iteration order (§3.3).
    fn add_successor(
        &mut self,
        history: &ContentPath,
        predecessor: &str,
        successor: &str,
    ) -> EditResult<()> {
        let name = self.predecessor_name(history, predecessor)?;
        if name.is_empty() {
            // `vHistory.getChildNode("")`'s name check.
            return Err(oak_runtime_failure(
                history,
                ILLEGAL_ARGUMENT_EXCEPTION,
                "Invalid name: ",
            ));
        }
        let path = child_path(history, &name);
        let old = self.property(&path, SUCCESSORS)?.ok_or_else(|| {
            oak_runtime_failure(
                &path,
                ILLEGAL_STATE_EXCEPTION,
                format!("Missing jcr:successors property on MemoryNodeBuilder[path={path}]"),
            )
        })?;
        let mut set = JavaHashSet::new();
        for value in texts(&old) {
            set.insert(value);
        }
        set.insert(successor.to_owned());
        let ordered: Vec<String> = set.iter().map(str::to_owned).collect();
        self.set(&path, SUCCESSORS, Some(references(&ordered)))
    }

    /// `checkout` (§3.5, commit side).
    pub(crate) fn checkout(&mut self, versionable: &ContentPath) -> EditResult<()> {
        let base = self.text(versionable, BASE_VERSION)?.ok_or_else(|| {
            null_pointer(
                versionable,
                "a checked-in versionable without jcr:baseVersion: \
                 getProperty(JCR_BASEVERSION).getValue(REFERENCE)",
            )
        })?;
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(true)))?;
        self.set(versionable, PREDECESSORS, Some(references(&[base])))?;
        self.event(VersionEventKind::Checkout, versionable, None);
        Ok(())
    }

    /// `ReadWriteVersionManager.removeVersion` (§3.8 steps 2–5) for the
    /// version `name` of the history at `history`, on behalf of the
    /// versionable at `versionable`.
    pub(crate) fn remove_version(
        &mut self,
        versionable: &ContentPath,
        history: &ContentPath,
        name: &str,
    ) -> EditResult<()> {
        let path = child_path(history, name);
        // `versionNode.getProperty(JCR_UUID).getValue(STRING)` — also what
        // a removal of `jcr:versionLabels` meets.
        let identifier = self.text(&path, "jcr:uuid")?.ok_or_else(|| {
            null_pointer(
                &path,
                "the removed node has no jcr:uuid: getProperty(JCR_UUID).getValue(STRING)",
            )
        })?;
        let labels = child_path(history, VERSION_LABELS);
        if let Some(view) = self.view(&labels)? {
            let properties = super::view::properties_of(self.provider(), &view)?;
            let doomed: Vec<String> = properties
                .into_iter()
                .filter(|(_, value)| {
                    value.property_type() == crate::content::property::PropertyType::Reference
                        && !value.is_multiple()
                        && texts(value) == [identifier.clone()]
                })
                .map(|(label, _)| label)
                .collect();
            for label in doomed {
                self.set(&labels, &label, None)?;
            }
        }
        // `successorIds.getValue(…)` and `predecessorIds.getValue(…)`: each
        // is dereferenced whatever the other holds.
        let successors = self.property(&path, SUCCESSORS)?;
        let predecessors = self.property(&path, PREDECESSORS)?;
        let (Some(predecessors), Some(successors)) = (predecessors, successors) else {
            return Err(null_pointer(
                &path,
                "the removed version lacks jcr:predecessors or jcr:successors: \
                 getProperty(…).getValue(REFERENCES)",
            ));
        };
        let (predecessors, successors) = (texts(&predecessors), texts(&successors));
        self.relink(
            history,
            &successors,
            PREDECESSORS,
            &identifier,
            &predecessors,
        )?;
        self.relink(history, &predecessors, SUCCESSORS, &identifier, &successors)?;
        self.remove(&path)?;
        self.event(
            VersionEventKind::VersionRemoved,
            versionable,
            Some(name.to_owned()),
        );
        Ok(())
    }

    /// For each version of `history` identified by one of `neighbours`,
    /// the list `property` loses its first `removed` and gains `appended`;
    /// a neighbour that is not found is skipped, and a neighbour without
    /// the list starts from an empty one (Oak logs both and carries on).
    fn relink(
        &mut self,
        history: &ContentPath,
        neighbours: &[String],
        property: &str,
        removed: &str,
        appended: &[String],
    ) -> EditResult<()> {
        for neighbour in neighbours {
            let Some(name) = self.version_named_by(history, neighbour)? else {
                continue;
            };
            let path = child_path(history, &name);
            let mut values = self
                .property(&path, property)?
                .map(|values| texts(&values))
                .unwrap_or_default();
            if let Some(position) = values.iter().position(|value| value == removed) {
                values.remove(position);
            }
            values.extend(appended.iter().cloned());
            self.set(&path, property, Some(references(&values)))?;
        }
        Ok(())
    }
}

/// `Integer.parseInt` over ASCII digits: an optional sign and at least one
/// digit, within `int`.
fn java_parse_int(text: &str) -> Option<i32> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::java_parse_int;

    #[test]
    fn version_suffixes_parse_as_java_ints() {
        assert_eq!(java_parse_int("0"), Some(0));
        assert_eq!(java_parse_int("+7"), Some(7));
        assert_eq!(java_parse_int("-1"), Some(-1));
        assert_eq!(java_parse_int("2147483647"), Some(i32::MAX));
        assert_eq!(java_parse_int("2147483648"), None);
        assert_eq!(java_parse_int("x"), None);
        assert_eq!(java_parse_int(""), None);
    }
}
