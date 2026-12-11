//! Finding index definitions the way Oak's indexer finds them.
//!
//! Oak has two ways of answering "which definitions does this store hold",
//! and they disagree on exactly the stores froe is most often run on.
//!
//! * The **index path service** (`IndexPathServiceImpl.getIndexPaths`),
//!   which Oak's printer, checker, index-information service and oak-run's
//!   dumper consult, lists a nested definition only through a query on the
//!   `nodetype` index — and only when that index declares
//!   `oak:QueryIndexDefinition`. A default Oak store, and Sling's, does not,
//!   so there it lists `/oak:index`'s own children alone
//!   ([`crate::index::definition::index_paths`]).
//! * The **indexer** (`IndexUpdate.enter` → `collectIndexEditors`) consults
//!   the `oak:index` child of every visible node its diff enters, and takes
//!   each child whose `jcr:primaryType` reads strictly as the `NAME`
//!   `oak:QueryIndexDefinition` (`index-definitions.md` §1.1, §1.3). It never
//!   asks the `nodetype` index anything, so a flagged nested definition is
//!   rebuilt whatever that index declares.
//!
//! Whatever reproduces an Oak printer keeps the first rule. What decides
//! which definitions Oak *maintains* — the reindex's unnamed selection — and
//! froe's own listing take the second, and [`discover_definition_paths`] is
//! it: a depth-first walk of the visible tree that looks under every node's
//! `oak:index` child.
//!
//! # Bounded memory
//!
//! The walk is the one the reindex's own collectors use
//! (`property_collector::walk_visible`): an explicit stack holding one
//! level's pending children per open ancestor, hidden children never entered
//! (an index's own `:index` and `:data` subtrees, which can dwarf the content,
//! are skipped unread), and a node that is its own ancestor refused as
//! corruption. Nothing per visited node is retained; the result is the
//! definition paths alone.

use crate::content::node::NodeState;
use crate::index::{
    INDEX_DEFINITIONS_NAME, INDEX_DEFINITIONS_NODE_TYPE, IndexError, IndexResult, strict_name,
};
use crate::progress::{ProgressObserver, Step, StrideCounter, WorkUnit, observe};

/// The step the walk reports.
const DISCOVERY_STEP: &str = "finding index definitions";

/// How many visited nodes pass between progress reports.
const PROGRESS_STRIDE: u64 = 4096;

/// Every definition path in the visible tree under `content_root`, in the
/// walk's order: an owner before its descendants, siblings by name, each
/// owner's definitions in `oak:index`'s stored child order.
///
/// A definition is a child of a node named `oak:index` whose
/// `jcr:primaryType` reads strictly as the `NAME` `oak:QueryIndexDefinition`
/// — the indexer's own test, and the one `/oak:index`'s children are listed
/// by. Whether it carries a usable `type` is left to the caller's model, as
/// it is for a root definition.
///
/// # Errors
///
/// A record that cannot be read, or a node that is its own ancestor.
pub fn discover_definition_paths(
    content_root: &NodeState<'_>,
    observer: &mut dyn ProgressObserver,
) -> IndexResult<Vec<String>> {
    let step = Step::new(DISCOVERY_STEP, WorkUnit::Nodes);
    observe(observer, &step, |observer| {
        let mut paths = Vec::new();
        let mut visited = StrideCounter::new(PROGRESS_STRIDE);
        let walked =
            crate::writer::index::property_collector::walk_visible(content_root, |node, path| {
                visited.advance(observer);
                let Some(container) = node.child_node(INDEX_DEFINITIONS_NAME)? else {
                    return Ok(());
                };
                for (name, child) in container.child_node_entries()? {
                    if strict_name(child.property("jcr:primaryType")?.as_ref())
                        == Some(INDEX_DEFINITIONS_NODE_TYPE)
                    {
                        paths.push(if path == "/" {
                            format!("/{INDEX_DEFINITIONS_NAME}/{name}")
                        } else {
                            format!("{path}/{INDEX_DEFINITIONS_NAME}/{name}")
                        });
                    }
                }
                Ok(())
            });
        visited.finish(observer);
        walked.map_err(IndexError::Record)?;
        Ok(paths)
    })
}
