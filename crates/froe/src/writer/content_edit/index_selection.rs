//! Which index definitions Oak's synchronous `IndexUpdate` cycle includes
//! in a commit (specification §3.6.1 step 1; `write-index-lifecycle.md`
//! §2, S1).

use crate::content::node::NodeState;
use crate::error::Result;
use crate::index::converting_strings;

/// `IndexUpdate.isIncluded(null, definition)`: no `async` property, or one
/// whose values — read converting as `STRINGS` — contain `nrt` or `sync`.
pub(crate) fn is_included(definition: &NodeState<'_>) -> Result<bool> {
    match definition.property("async")? {
        None => Ok(true),
        Some(lanes) => Ok(converting_strings(Some(&lanes))
            .iter()
            .any(|lane| lane == "nrt" || lane == "sync")),
    }
}
