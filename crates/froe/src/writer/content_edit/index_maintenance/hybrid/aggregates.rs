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

use std::rc::Rc;

use crate::content::node::NodeState;
use crate::index::IndexResult;
use crate::index::lucene::documents::aggregate::{self, Included};
use crate::index::lucene::documents::relative_includes::RelativeInclude;
use crate::index::lucene::documents::rules::{AppliedRule, IndexingRules};
use crate::writer::content_edit::problem::EditResult;

use super::super::providers::index_failure;

/// What one editor of the walk holds.
#[derive(Debug)]
pub(super) struct Level<'rules> {
    /// The matchers whose include ends at this node.
    pub(super) matched: Vec<Matcher<'rules>>,
    /// What this node's children step: the inherited matchers, then the
    /// ones its own rule created.
    passed_down: Vec<Matcher<'rules>>,
    /// The rule `enter` found, when the path filter includes the node.
    pub(super) rule: Option<AppliedRule<'rules>>,
}

impl<'rules> Level<'rules> {
    /// The root editor: no matchers inherited.
    pub(super) fn root(rule: Option<AppliedRule<'rules>>, relative: &str) -> Self {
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
    pub(super) fn child(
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

/// One step of the walk into a child.
#[derive(Clone, Copy)]
pub(super) struct Step<'name, 'node> {
    /// The child's name.
    pub(super) name: &'name str,
    /// Its owner-relative path.
    pub(super) relative: &'name str,
    /// Its state: `after`, or `before` for a removed child.
    pub(super) node: &'node NodeState<'node>,
    /// Whether it was removed.
    pub(super) removed: bool,
    /// Whether the path filter answers `INCLUDE` for it.
    pub(super) included: bool,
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
pub(super) struct Matcher<'rules> {
    /// The owner-relative path of the node whose rule created the root
    /// matcher: `getRootPath`.
    pub(super) root: Rc<str>,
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
    pub(super) fn path(&self) -> Option<&str> {
        self.core.matched_path()
    }

    /// The include, when it is a `PropertyInclude` that ended here.
    pub(super) fn property_include(&self) -> Option<&'rules RelativeInclude> {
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
