//! Which index definitions Oak's synchronous `IndexUpdate` cycle selects
//! for a commit (specification §3.6.1, steps 1–2).

use crate::content::node::NodeState;
use crate::error::Result;
use crate::index::{converting_strings, strict_name, strict_string};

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

/// Whether the synchronous cycle would act on `definition`: included,
/// with a `type`, and of primary type `oak:QueryIndexDefinition`.
pub(crate) fn is_synchronous(definition: &NodeState<'_>) -> Result<bool> {
    Ok(is_included(definition)?
        && strict_string(definition.property("type")?.as_ref()).is_some()
        && strict_name(definition.property("jcr:primaryType")?.as_ref())
            == Some("oak:QueryIndexDefinition"))
}
