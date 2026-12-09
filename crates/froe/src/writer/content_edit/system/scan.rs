//! The repository re-validation a non-trivial node type change triggers
//! (`write-registration-and-blobs.md` §3.4): `TypeEditor` with the
//! modified types to check, run over every visible node as an addition.
//!
//! Every visited node gets its effective type computed — so a missing,
//! mixin or abstract primary type, or a missing, non-mixin or abstract
//! mixin, fails anywhere — and a node whose primary type or one of whose
//! mixins (direct names only) was modified gets the full added-node
//! validation, which fails with code 1 on a child without a primary type
//! (`checkNodeTypeConstraints` reads the children before any default is
//! written). A node without a primary type under an unchecked parent is
//! read as the parent's default child type, which Oak's
//! `childNodeChanged` sets on its own builder — the parent's: the parent
//! takes it and the node stays typeless (`commit_writes`; task 1210). Oak reads the candidate definitions from the registry its
//! `TypeRegistration` has just rebuilt in memory, in that builder's hash
//! order: froe writes the default when the first list of candidates
//! (types in order, named before residual) agrees, and refuses
//! (**R-no-primary**, a decided refusal) when one list holds definitions
//! with different defaults.

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::NodeState;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::hooks::{EffectiveType, TypeEditor};
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};

/// A node waiting to be visited: its path, state, parent, and the
/// parent's default type for its name.
type Pending<'provider> = (
    ContentPath,
    NodeState<'provider>,
    Option<NodeState<'provider>>,
    Option<String>,
);

/// Scans every visible node below `root`; returns the default primary
/// types the scan writes, by path.
pub(super) fn scan<'provider>(
    root: NodeState<'provider>,
    registry: &NodeTypeRegistry<'provider>,
    modified_types: &BTreeSet<String>,
) -> EditResult<BTreeMap<String, String>> {
    let mut defaults = BTreeMap::new();
    let mut pending: Vec<Pending<'provider>> = vec![(ContentPath::root(), root, None, None)];
    while let Some((path, node, parent, default_type)) = pending.pop() {
        let template = node.template()?;
        let primary = template
            .primary_type
            .clone()
            .or_else(|| defaults.get(path.as_str()).cloned());
        let effective = EffectiveType::resolve(
            registry,
            &path,
            primary.as_deref(),
            &template.mixin_types,
            default_type.as_deref(),
        )?;
        let children: Vec<(String, NodeState<'provider>)> = node
            .child_node_entries()?
            .into_iter()
            .filter(|(name, _)| !name.starts_with(':'))
            .collect();
        let checked = primary
            .iter()
            .chain(template.mixin_types.iter())
            .any(|name| modified_types.contains(name));
        if checked {
            TypeEditor::new(registry, &defaults).check(
                &NodeChange {
                    path: path.clone(),
                    before: None,
                    after: Some(node),
                },
                parent.as_ref(),
            )?;
        }
        for (name, child) in &children {
            if child.template()?.primary_type.is_none() {
                let child_path = path.stored_child(name);
                let default = agreed_default(&effective, name, &child_path)?;
                defaults.insert(child_path.as_str().to_owned(), default);
            }
        }
        for (name, child) in children.into_iter().rev() {
            let default_type = effective.default_type(&name)?;
            pending.push((path.stored_child(&name), child, Some(node), default_type));
        }
    }
    Ok(defaults)
}

fn no_default(path: &ContentPath) -> EditError {
    EditError::rule(
        "TypeEditor",
        path.as_str(),
        "constraint 4: no default primary type available",
    )
}

/// The default type the first list of candidate definitions agrees on.
fn agreed_default(
    effective: &EffectiveType<'_>,
    name: &str,
    path: &ContentPath,
) -> EditResult<String> {
    let mut candidates = effective.default_type_candidates(name)?;
    match candidates.len() {
        0 => Err(no_default(path)),
        1 => Ok(candidates.remove(0)),
        _ => Err(EditError::rule(
            "R-no-primary",
            path.as_str(),
            format!(
                "the repository scan meets a node without a primary type whose candidate \
                 defaults disagree ({candidates:?}); Oak picks one in the hash order of the \
                 registry TypeRegistration rebuilds in memory"
            ),
        )),
    }
}
