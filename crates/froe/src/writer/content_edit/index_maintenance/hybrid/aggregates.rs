//! `FulltextIndexEditor`'s aggregate matchers, as far as
//! `PropertyIndexUpdateCallback` sees them (`oak-search` 1.90.0,
//! `Aggregate.Matcher` and `FulltextIndexEditor.getMatcherState`).
//!
//! At a node the path filter includes and a rule applies to, `enter`
//! creates one matcher per include of the rule's combined aggregate — its
//! relative property definitions first, in tree order, then the node
//! aggregate declared under the type the rule applied through — rooted at
//! that node. Each
//! child editor steps its parent's inherited and current matchers by the
//! child's name: a step that ends an include is `MATCH_FOUND` there; one
//! that does not is inherited one element deeper; a node include that ends
//! hands down the matched node's **own type's** aggregate, up to the root
//! aggregate's recursion limit of five. A removed child gets an editor only
//! while some matcher survives the step, and so does every node below it.
//!
//! At a node, `propertyUpdated` hands the callback each `MATCH_FOUND`
//! matcher whose include is a `PropertyInclude` (or `FunctionInclude`) and
//! aggregates the property: the node path is the matcher's root, the
//! property path the matched path joined with the property's name.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::content::node::NodeState;
use crate::index::IndexResult;
use crate::index::lucene::documents::aggregate::{self, Included};
use crate::index::lucene::documents::relative_includes::RelativeInclude;
use crate::index::lucene::documents::rules::{AppliedRule, IndexingRules};
use crate::index::path_filter::{PathFilter, PathVerdict};
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::node_at;

use super::super::providers::index_failure;

/// What one editor of the walk holds.
#[derive(Debug)]
pub(in crate::writer::content_edit::index_maintenance) struct Level<'rules> {
    /// The matchers whose include ends at this node.
    pub(in crate::writer::content_edit::index_maintenance) matched: Vec<Matcher<'rules>>,
    /// What this node's children step: the inherited matchers, then the
    /// ones its own rule created.
    passed_down: Vec<Matcher<'rules>>,
    /// The rule `enter` found, when the path filter includes the node.
    pub(in crate::writer::content_edit::index_maintenance) rule: Option<AppliedRule<'rules>>,
}

impl<'rules> Level<'rules> {
    /// The root editor: no matchers inherited.
    pub(in crate::writer::content_edit::index_maintenance) fn root(
        rule: Option<AppliedRule<'rules>>,
        relative: &str,
    ) -> Self {
        Self {
            matched: Vec::new(),
            passed_down: rule
                .as_ref()
                .map_or_else(Vec::new, |rule| created(rule, relative)),
            rule,
        }
    }

    /// `getMatcherState(name, current)` stepped from `parent`, and — when
    /// the editor exists — what its own rule adds. `None` is a removed
    /// node no matcher survives into, which gets no editor.
    pub(in crate::writer::content_edit::index_maintenance) fn child(
        parent: &Self,
        rules: &'rules IndexingRules,
        index_path: &str,
        step: Step<'_, '_>,
        rule_of: impl FnOnce() -> IndexResult<Option<AppliedRule<'rules>>>,
    ) -> EditResult<Option<Self>> {
        let mut matched = Vec::new();
        let mut inherited = Vec::new();
        for matcher in &parent.passed_down {
            let Some(result) = matcher.step(step.name, step.node, index_path)? else {
                continue;
            };
            if result.core.is_found() {
                matched.push(result.clone());
            }
            result.next_set(rules, step.node, index_path, &mut inherited)?;
        }
        if step.removed && matched.is_empty() && inherited.is_empty() {
            return Ok(None);
        }
        let rule = if step.included {
            rule_of().map_err(|error| index_failure(index_path, &error))?
        } else {
            None
        };
        if let Some(rule) = &rule {
            inherited.extend(created(rule, step.relative));
        }
        Ok(Some(Self {
            matched,
            passed_down: inherited,
            rule,
        }))
    }
}

/// The editors of one definition's walk below its owner, by owner-relative
/// path, built on demand parents first; `None` where Oak creates none.
pub(in crate::writer::content_edit::index_maintenance) struct Walk<'rules> {
    rules: &'rules IndexingRules,
    path_filter: &'rules PathFilter,
    index_path: String,
    owner: ContentPath,
    levels: BTreeMap<String, Option<Rc<Level<'rules>>>>,
}

impl<'rules> Walk<'rules> {
    /// The walk of the definition at `index_path` below `owner`.
    pub(in crate::writer::content_edit::index_maintenance) fn new(
        rules: &'rules IndexingRules,
        path_filter: &'rules PathFilter,
        index_path: &str,
        owner: &ContentPath,
    ) -> Self {
        Self {
            rules,
            path_filter,
            index_path: index_path.to_owned(),
            owner: owner.clone(),
            levels: BTreeMap::new(),
        }
    }

    /// The editor Oak's walk has at `relative`, with its matchers: the
    /// root's rule from `after`, a child's stepped from its parent's with
    /// its state `after`, or `before` for a removed child.
    pub(in crate::writer::content_edit::index_maintenance) fn level(
        &mut self,
        before_root: NodeState<'_>,
        after_root: NodeState<'_>,
        relative: &str,
    ) -> EditResult<Option<Rc<Level<'rules>>>> {
        if let Some(level) = self.levels.get(relative) {
            return Ok(level.clone());
        }
        let rules = self.rules;
        let index_path = self.index_path.clone();
        let verdict = self.path_filter.filter(relative);
        let path = relative
            .split('/')
            .filter(|segment| !segment.is_empty())
            .fold(self.owner.clone(), |path, segment| {
                path.stored_child(segment)
            });
        let after = node_at(after_root, &path)?;
        let before = node_at(before_root, &path)?;
        let level = match relative.rfind('/') {
            _ if relative == "/" => {
                let rule = match (&after, verdict) {
                    (Some(node), PathVerdict::Include) => rules
                        .applicable_rule(node)
                        .map_err(|error| index_failure(&index_path, &error))?,
                    _ => None,
                };
                Some(Rc::new(Level::root(rule, relative)))
            }
            Some(at) => {
                let parent_relative = if at == 0 { "/" } else { &relative[..at] };
                let parent = self.level(before_root, after_root, parent_relative)?;
                match (parent, after.as_ref().or(before.as_ref())) {
                    (Some(parent), Some(node)) if verdict != PathVerdict::Exclude => {
                        let step = Step {
                            name: &relative[at + 1..],
                            relative,
                            node,
                            removed: after.is_none(),
                            included: verdict == PathVerdict::Include,
                        };
                        Level::child(&parent, rules, &index_path, step, || {
                            rules.applicable_rule(node)
                        })?
                        .map(Rc::new)
                    }
                    _ => None,
                }
            }
            None => None,
        };
        self.levels.insert(relative.to_owned(), level.clone());
        Ok(level)
    }
}

/// One step of the walk into a child.
#[derive(Clone, Copy)]
pub(in crate::writer::content_edit::index_maintenance) struct Step<'name, 'node> {
    /// The child's name.
    pub(in crate::writer::content_edit::index_maintenance) name: &'name str,
    /// Its owner-relative path.
    pub(in crate::writer::content_edit::index_maintenance) relative: &'name str,
    /// Its state: `after`, or `before` for a removed child.
    pub(in crate::writer::content_edit::index_maintenance) node: &'node NodeState<'node>,
    /// Whether it was removed.
    pub(in crate::writer::content_edit::index_maintenance) removed: bool,
    /// Whether the path filter answers `INCLUDE` for it.
    pub(in crate::writer::content_edit::index_maintenance) included: bool,
}

/// `indexingRule.getAggregate().createMatchers(this)`: the applied
/// rule's relative property includes, then the node includes declared
/// under the type it applied through.
fn created<'rules>(rule: &AppliedRule<'rules>, relative: &str) -> Vec<Matcher<'rules>> {
    let root: Rc<str> = Rc::from(relative);
    rule.rule()
        .relative_includes
        .iter()
        .map(Included::Property)
        .chain(rule.aggregate.includes.iter().map(Included::Node))
        .map(|include| Matcher {
            root: Rc::clone(&root),
            core: aggregate::Matcher::new(include),
        })
        .collect()
}

/// One `Aggregate.Matcher` with the root it reports to.
#[derive(Clone, Debug)]
pub(in crate::writer::content_edit::index_maintenance) struct Matcher<'rules> {
    /// The owner-relative path of the node whose rule created the root
    /// matcher: `getRootPath`.
    pub(in crate::writer::content_edit::index_maintenance) root: Rc<str>,
    core: aggregate::Matcher<'rules>,
}

impl<'rules> Matcher<'rules> {
    /// `Matcher.match(name, nodeState)`; `None` for `FAIL`.
    fn step(&self, name: &str, node: &NodeState<'_>, index_path: &str) -> EditResult<Option<Self>> {
        let stepped = self
            .core
            .step(name, node, index_path)
            .map_err(|error| failure(index_path, &error))?;
        Ok(stepped.map(|core| Self {
            root: Rc::clone(&self.root),
            core,
        }))
    }

    /// `Matcher.nextSet`.
    fn next_set(
        &self,
        rules: &'rules IndexingRules,
        node: &NodeState<'_>,
        index_path: &str,
        destination: &mut Vec<Self>,
    ) -> EditResult<()> {
        let mut next = Vec::new();
        self.core
            .next_set(rules, node, &mut next)
            .map_err(|error| failure(index_path, &error))?;
        destination.extend(next.into_iter().map(|core| Self {
            root: Rc::clone(&self.root),
            core,
        }));
        Ok(())
    }

    /// `currentPath`, relative to the root.
    pub(in crate::writer::content_edit::index_maintenance) fn path(&self) -> Option<&str> {
        self.core.matched_path()
    }

    /// `Matcher.aggregatesProperty` at a node where the include ended: a
    /// `NodeInclude` aggregates every property, a `PropertyInclude` its
    /// own name or pattern.
    pub(in crate::writer::content_edit::index_maintenance) fn aggregates_property(
        &self,
        name: &str,
        index_path: &str,
    ) -> EditResult<bool> {
        match self.core.include() {
            Included::Node(_) => Ok(true),
            Included::Property(include) => include
                .aggregates_property(name)
                .map_err(|error| index_failure(index_path, &error)),
        }
    }

    /// The include, when it is a `PropertyInclude` that ended here.
    pub(in crate::writer::content_edit::index_maintenance) fn property_include(
        &self,
    ) -> Option<&'rules RelativeInclude> {
        match self.core.include() {
            Included::Property(include) if self.core.is_found() => Some(include),
            _ => None,
        }
    }
}

/// An exception Oak's matcher raises — `ArrayIndexOutOfBoundsException`
/// for an include with no element — fails the commit as Oak's does.
fn failure(
    index_path: &str,
    error: &crate::index::IndexError,
) -> crate::writer::content_edit::problem::EditError {
    match error {
        crate::index::IndexError::DefinitionRejected {
            exception, details, ..
        } => super::super::oak_failure(index_path, exception, details),
        other => index_failure(index_path, other),
    }
}
