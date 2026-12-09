//! The node types an indexing rule registers under.

use crate::content::node::NodeState;
use crate::index::{IndexResult, strict_names};

/// The node types a rule registers under: its own name, and — when
/// inherited — every subtype the registry records.
///
/// Oak walks every registered node type and keeps the ones
/// `isNodeType(name, ruleType)` accepts. The subtype lists Oak's own
/// `TypePredicate` reads are the same closure from the other side, and
/// reading them is one lookup rather than a walk of the whole registry:
/// `rep:primarySubtypes` holds the primary types below a type and
/// `rep:mixinSubtypes` the mixins, so the primary-and-mixin asymmetry
/// `TypePredicate` documents falls out of the content rather than being
/// imposed here.
pub(crate) fn registered_types(
    content_root: &NodeState<'_>,
    node_type_name: &str,
    inherited: bool,
) -> IndexResult<Vec<String>> {
    let mut names = vec![node_type_name.to_owned()];
    if !inherited {
        return Ok(names);
    }
    let node_type = match content_root.child_node("jcr:system")? {
        None => None,
        Some(system) => match system.child_node("jcr:nodeTypes")? {
            None => None,
            Some(types) => types.child_node(node_type_name)?,
        },
    };
    if let Some(node_type) = node_type {
        for property in ["rep:primarySubtypes", "rep:mixinSubtypes"] {
            names.extend(strict_names(node_type.property(property)?.as_ref()).unwrap_or_default());
        }
    }
    names.sort_unstable();
    names.dedup();
    Ok(names)
}
