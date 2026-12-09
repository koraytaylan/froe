//! What `ReadWriteVersionManager` writes when `VersionEditor` sees a
//! versionable's `jcr:isCheckedOut` change (`write-versioning.md` §3.1–
//! §3.6): a new version with its frozen node, its name (§3.2), the
//! predecessors' successors in `HashSet` order (§3.3), and the check-out;
//! and what the history calls of §3.7–§3.8 write — labels and version
//! removal with its relinking.

use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::storage::{History, VersionWrites, history_path, new_node};
use super::{
    BASE_VERSION, FROZEN_NODE, IS_CHECKED_OUT, PREDECESSORS, ROOT_VERSION, SUCCESSORS,
    VERSION_HISTORY, VERSION_LABELS, VersionEventKind, boolean, child_path, inconsistent,
    reference, references, string, texts,
};

/// The largest successor set whose `HashSet` order froe emulates without
/// tree bins (§3.3).
const MAXIMUM_SUCCESSORS: usize = 48;

/// The runtime exception `ReadWriteVersionManager.createVersion` fails a
/// check-in with when the versionable has no predecessors.
const ILLEGAL_STATE_EXCEPTION: &str = "IllegalStateException";

impl VersionWrites<'_, '_> {
    /// The name of the child of `history` whose `jcr:uuid` is
    /// `identifier`: the identifier manager's lookup, which within one
    /// history finds the same node.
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

    /// The text values of a multi-valued property, or the refusal Oak's
    /// `IllegalStateException` on its absence stands for.
    fn required_texts(&self, path: &ContentPath, property: &str) -> EditResult<Vec<String>> {
        self.property(path, property)?
            .map(|property| texts(&property))
            .ok_or_else(|| inconsistent(path, format!("{property} is missing")))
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
        if self.view(&path)?.is_some() {
            return Err(EditError::rule(
                "R-version-name-collision",
                path.as_str(),
                format!("Oak would name the new version {name}, which exists, and overwrite it"),
            ));
        }
        let identifier = self.identifier(&path, "jcr:uuid")?;
        let base_created = self.base_version_created(versionable, &history)?;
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
        for predecessor in &predecessors {
            self.add_successor(&history.path, predecessor, &identifier)?;
        }
        let versionable_identifier = self.versionable_identifier(versionable)?;
        let frozen = self.freeze(
            versionable,
            &versionable_identifier,
            &child_path(&path, FROZEN_NODE),
        )?;
        version.children.insert(
            FROZEN_NODE.to_owned(),
            crate::writer::content_edit::tree::EditedChild::Present(Box::new(frozen)),
        );
        self.place(&history.path, &name, version)?;
        self.set(versionable, IS_CHECKED_OUT, Some(boolean(false)))?;
        self.set(
            versionable,
            VERSION_HISTORY,
            Some(reference(&history.identifier)),
        )?;
        self.set(versionable, BASE_VERSION, Some(reference(&identifier)))?;
        self.set(versionable, PREDECESSORS, Some(references(&[])))?;
        self.event(VersionEventKind::Checkin, versionable, Some(name));
        Ok(())
    }

    /// The `jcr:created` of the versionable's base version, in epoch
    /// milliseconds, which the next check-in's time must pass (OAK-7512).
    fn base_version_created(
        &self,
        versionable: &ContentPath,
        history: &History,
    ) -> EditResult<Option<i64>> {
        let Some(base) = self.text(versionable, BASE_VERSION)? else {
            return Ok(None);
        };
        let Some(name) = self.version_named_by(&history.path, &base)? else {
            return Ok(None);
        };
        Ok(self
            .text(&child_path(&history.path, &name), "jcr:created")?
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
            let name = self
                .version_named_by(history, predecessor)?
                .ok_or_else(|| {
                    inconsistent(
                        history,
                        format!("the predecessor {predecessor} names no version of the history"),
                    )
                })?;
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
                let number = java_parse_int(&best[dot + 1..]).ok_or_else(|| {
                    inconsistent(
                        history,
                        format!("the version name {best} has a suffix Java cannot parse"),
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
                let root = child_path(history, ROOT_VERSION);
                let count = self.required_texts(&root, SUCCESSORS)?.len();
                Ok(format!("{}.0", count + 1))
            }
        }
    }

    /// Adds `successor` to the `jcr:successors` of the version of
    /// `history` identified by `predecessor`: a `HashSet` of the old values
    /// and the new one, written in its iteration order (§3.3).
    fn add_successor(
        &mut self,
        history: &ContentPath,
        predecessor: &str,
        successor: &str,
    ) -> EditResult<()> {
        let name = self
            .version_named_by(history, predecessor)?
            .ok_or_else(|| {
                inconsistent(
                    history,
                    format!("the predecessor {predecessor} names no version of the history"),
                )
            })?;
        let path = child_path(history, &name);
        let old = self.required_texts(&path, SUCCESSORS)?;
        let mut set = JavaHashSet::new();
        for value in old {
            set.insert(value);
        }
        set.insert(successor.to_owned());
        if set.len() > MAXIMUM_SUCCESSORS {
            return Err(EditError::rule(
                "R-version-successor-order",
                path.as_str(),
                format!(
                    "{} successors: their HashSet order would involve tree bins froe does not \
                     emulate",
                    set.len()
                ),
            ));
        }
        let ordered: Vec<String> = set.iter().map(str::to_owned).collect();
        self.set(&path, SUCCESSORS, Some(references(&ordered)))
    }

    /// `checkout` (§3.5, commit side).
    pub(crate) fn checkout(&mut self, versionable: &ContentPath) -> EditResult<()> {
        let base = self.text(versionable, BASE_VERSION)?.ok_or_else(|| {
            inconsistent(
                versionable,
                "a checked-in versionable without jcr:baseVersion",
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
        let identifier = self
            .text(&path, "jcr:uuid")?
            .ok_or_else(|| inconsistent(&path, "a version without jcr:uuid"))?;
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
        let predecessors = self.required_texts(&path, PREDECESSORS)?;
        let successors = self.required_texts(&path, SUCCESSORS)?;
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
    /// a neighbour that is not found is skipped.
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
            let mut values = self.required_texts(&path, property)?;
            if let Some(position) = values.iter().position(|value| value == removed) {
                values.remove(position);
            }
            values.extend(appended.iter().cloned());
            self.set(&path, property, Some(references(&values)))?;
        }
        Ok(())
    }

    /// The history of the versionable at `versionable`, without creating
    /// one: `None` when it has none.
    pub(crate) fn existing_history(
        &self,
        versionable: &ContentPath,
    ) -> EditResult<Option<History>> {
        let identifier = self.versionable_identifier(versionable)?;
        let Some(path) = history_path(&identifier) else {
            return Ok(None);
        };
        Ok(self
            .text(&path, "jcr:uuid")?
            .map(|identifier| History { path, identifier }))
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
