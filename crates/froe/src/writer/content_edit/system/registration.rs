//! The registration operations as the commits they stand for
//! (`write-registration-and-blobs.md` §5): each call writes through a
//! fresh root and commits on its own, a CND import being first one
//! namespace commit per declaration, then one type commit.
//!
//! [`steps`] cuts an operation into its commits; [`write_step`] performs
//! one commit's API writes over the head the previous commit left, which
//! the pipeline then checks and completes with the commit hooks like any
//! other commit.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{NodeTypeSource, NodeTypeTemplate, Operation};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::tree::{EditTree, detach_child};

use super::cnd::{ParsedCnd, parse, templates_to_register};
use super::memory::{MemoryNode, lay_over};
use super::names::NamespaceMappings;
use super::privileges::{self, PRIVILEGES_PATH, Registration};
use super::templates::{resolve, write_type};
use super::{content_root, namespaces, system_node};

/// The path of the node type registry.
const NODE_TYPES_PATH: &str = "/jcr:system/jcr:nodeTypes";

/// One commit of a registration operation.
pub(crate) enum Step {
    /// `registerNamespace`; a CND declaration's failure is ignored.
    RegisterNamespace {
        prefix: String,
        uri: String,
        from_cnd: bool,
    },
    /// `unregisterNamespace`.
    UnregisterNamespace { prefix: String },
    /// `registerNodeTypes(templates, allowUpdate)`.
    RegisterTemplates {
        templates: Vec<NodeTypeTemplate>,
        allow_update: bool,
    },
    /// The type commit of a CND import.
    RegisterCnd {
        parsed: ParsedCnd,
        reregister_existing: bool,
    },
    /// `unregisterNodeTypes(names)`.
    UnregisterTypes { names: Vec<String> },
    /// `registerPrivilege(name, isAbstract, aggregates)`.
    RegisterPrivilege {
        name: String,
        is_abstract: bool,
        aggregates: Vec<String>,
    },
}

impl Step {
    /// Whether `error`, failing this commit, is ignored rather than
    /// failing the batch: `TemplateBuilderFactory.setNamespace` swallows
    /// every `RepositoryException`, so a CND namespace declaration Oak
    /// refuses is skipped. froe's own refusals (`R-…`) and store failures
    /// are never ignored.
    pub(crate) fn ignores(&self, error: &EditError) -> bool {
        matches!(self, Step::RegisterNamespace { from_cnd: true, .. })
            && matches!(
                error,
                EditError::Refused {
                    problem: EditProblem::Refused { rule, .. },
                    ..
                } if !rule.starts_with("R-")
            )
    }
}

/// The commits `operation` stands for; empty for an operation that is not
/// a registration.
pub(crate) fn steps(operation: &Operation) -> EditResult<Vec<Step>> {
    Ok(match operation {
        Operation::RegisterNamespace { prefix, uri } => vec![Step::RegisterNamespace {
            prefix: prefix.clone(),
            uri: uri.clone(),
            from_cnd: false,
        }],
        Operation::UnregisterNamespace { prefix } => vec![Step::UnregisterNamespace {
            prefix: prefix.clone(),
        }],
        Operation::RegisterNodeTypes {
            source:
                NodeTypeSource::Cnd {
                    text,
                    reregister_existing,
                },
        } => {
            let parsed = parse(text)?;
            let mut steps: Vec<Step> = parsed
                .namespaces
                .iter()
                .map(|(prefix, uri)| Step::RegisterNamespace {
                    prefix: prefix.clone(),
                    uri: uri.clone(),
                    from_cnd: true,
                })
                .collect();
            steps.push(Step::RegisterCnd {
                parsed,
                reregister_existing: *reregister_existing,
            });
            steps
        }
        Operation::RegisterNodeTypes {
            source:
                NodeTypeSource::Templates {
                    types,
                    allow_update,
                },
        } => vec![Step::RegisterTemplates {
            templates: types.clone(),
            allow_update: *allow_update,
        }],
        Operation::UnregisterNodeTypes { names } => vec![Step::UnregisterTypes {
            names: names.clone(),
        }],
        Operation::RegisterPrivilege {
            name,
            is_abstract,
            aggregates,
        } => vec![Step::RegisterPrivilege {
            name: name.clone(),
            is_abstract: *is_abstract,
            aggregates: aggregates.clone(),
        }],
        _ => Vec::new(),
    })
}

/// An overlay over `head` carrying `step`'s API writes.
pub(crate) fn write_step<'provider>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    step: &Step,
) -> EditResult<EditTree<'provider>> {
    let root = content_root(provider, head)?;
    let mut tree = EditTree::new(provider, head)?;
    match step {
        Step::RegisterNamespace { prefix, uri, .. } => {
            let stored = system_node(&root, "rep:namespaces")?
                .ok_or_else(|| missing(namespaces::NAMESPACES_PATH))?;
            let node = tree
                .node_at_segments(&["jcr:system", "rep:namespaces"], false)?
                .ok_or_else(|| missing(namespaces::NAMESPACES_PATH))?;
            namespaces::register(provider, &stored, node, prefix, uri)?;
        }
        Step::UnregisterNamespace { prefix } => {
            let stored = system_node(&root, "rep:namespaces")?
                .ok_or_else(|| missing(namespaces::NAMESPACES_PATH))?;
            let node = tree
                .node_at_segments(&["jcr:system", "rep:namespaces"], false)?
                .ok_or_else(|| missing(namespaces::NAMESPACES_PATH))?;
            namespaces::unregister(provider, &stored, node, prefix)?;
        }
        Step::RegisterTemplates {
            templates,
            allow_update,
        } => {
            let mappings = NamespaceMappings::read(&root)?;
            let resolved = templates
                .iter()
                .map(|template| resolve(template, &mappings))
                .collect::<EditResult<Vec<_>>>()?;
            write_types(&root, &mut tree, &resolved, *allow_update)?;
        }
        Step::RegisterCnd {
            parsed,
            reregister_existing,
        } => {
            let mappings = NamespaceMappings::read(&root)?;
            let types = system_node(&root, "jcr:nodeTypes")?;
            let registered = |name: &str| -> EditResult<Option<bool>> {
                Ok(match &types {
                    Some(types) => types
                        .child_node(name)?
                        .map(|node| MemoryNode::read(&node).map(|node| node.boolean("jcr:isMixin")))
                        .transpose()?,
                    None => None,
                })
            };
            let templates =
                templates_to_register(parsed, &mappings, &registered, *reregister_existing)?;
            write_types(&root, &mut tree, &templates, true)?;
        }
        Step::UnregisterTypes { names } => unregister_types(&root, &mut tree, names)?,
        Step::RegisterPrivilege {
            name,
            is_abstract,
            aggregates,
        } => register_privilege(&root, &mut tree, name, *is_abstract, aggregates)?,
    }
    Ok(tree)
}

fn missing(path: &str) -> EditError {
    EditError::rule(
        "R-system-missing",
        path,
        "the registry node the call writes is missing",
    )
}

/// `ReadWriteNodeTypeManager.registerNodeTypes`: every template written
/// over its type node, in order.
fn write_types(
    root: &NodeState<'_>,
    tree: &mut EditTree<'_>,
    templates: &[NodeTypeTemplate],
    allow_update: bool,
) -> EditResult<()> {
    let provider = tree.provider();
    let stored_types =
        system_node(root, "jcr:nodeTypes")?.ok_or_else(|| missing(NODE_TYPES_PATH))?;
    let mut written: Vec<(String, MemoryNode)> = Vec::new();
    for template in templates {
        let existing = match written.iter().find(|(name, _)| *name == template.name) {
            Some((_, node)) => Some(node.clone()),
            None => stored_types
                .child_node(&template.name)?
                .map(|node| MemoryNode::read(&node))
                .transpose()?,
        };
        let node = write_type(existing.as_ref(), template, allow_update)?;
        match written.iter_mut().find(|(name, _)| *name == template.name) {
            Some(entry) => entry.1 = node,
            None => written.push((template.name.clone(), node)),
        }
    }
    for (name, node) in written {
        let target = tree
            .node_at_segments(&["jcr:system", "jcr:nodeTypes", &name], true)?
            .ok_or_else(|| missing(NODE_TYPES_PATH))?;
        lay_over(provider, target, &node)?;
    }
    Ok(())
}

/// `ReadWriteNodeTypeManager.unregisterNodeTypes`.
fn unregister_types(
    root: &NodeState<'_>,
    tree: &mut EditTree<'_>,
    names: &[String],
) -> EditResult<()> {
    let provider = tree.provider();
    let mappings = NamespaceMappings::read(root)?;
    let types = tree
        .node_at_segments(&["jcr:system", "jcr:nodeTypes"], false)?
        .ok_or_else(|| missing(NODE_TYPES_PATH))?;
    for name in names {
        let oak_name = mappings
            .oak_name(name)
            .ok_or_else(|| super::templates::invalid_name(name))?;
        if detach_child(provider, types, &oak_name)?.is_none() {
            return Err(EditError::rule(
                "NodeTypeManager",
                NODE_TYPES_PATH,
                format!("NoSuchNodeTypeException: {name}"),
            ));
        }
    }
    Ok(())
}

/// `PrivilegeManagerImpl.registerPrivilege`.
fn register_privilege(
    root: &NodeState<'_>,
    tree: &mut EditTree<'_>,
    name: &str,
    is_abstract: bool,
    aggregates: &[String],
) -> EditResult<()> {
    let repository_exception = |details: String| {
        EditError::rule(
            "PrivilegeManager",
            PRIVILEGES_PATH,
            format!("RepositoryException: {details}"),
        )
    };
    if name.is_empty() {
        return Err(repository_exception(
            "Invalid privilege name: empty".to_owned(),
        ));
    }
    let mappings = NamespaceMappings::read(root)?;
    let oak_name = |jcr: &str| {
        mappings.oak_name(jcr).ok_or_else(|| {
            EditError::rule(
                "PrivilegeManager",
                PRIVILEGES_PATH,
                format!("AccessControlException: Invalid privilege name {jcr}"),
            )
        })
    };
    let name = oak_name(name)?;
    let mut declared: Vec<String> = Vec::new();
    for aggregate in aggregates {
        let aggregate = oak_name(aggregate)?;
        if !declared.contains(&aggregate) {
            declared.push(aggregate);
        }
    }
    let stored = system_node(root, "rep:privileges")?
        .ok_or_else(|| repository_exception("Privilege store does not exist.".to_owned()))?;
    let mut store = MemoryNode::read(&stored)?;
    privileges::register(
        &mut store,
        &Registration {
            name: &name,
            is_abstract,
            aggregates: declared,
        },
    )?;
    let provider = tree.provider();
    let target = tree
        .node_at_segments(&["jcr:system", "rep:privileges"], false)?
        .ok_or_else(|| missing(PRIVILEGES_PATH))?;
    lay_over(provider, target, &store)?;
    Ok(())
}
