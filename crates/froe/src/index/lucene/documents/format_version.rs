//! The index format version a Lucene definition is read and written
//! with (`IndexDefinition.determineIndexFormatVersion` and
//! `determineVersionForFreshIndex`).

use crate::content::node::NodeState;
use crate::index::IndexResult;

use super::config_util::Reader;
use super::rules::DEFAULT_FORMAT_VERSION;

/// `IndexDefinition.determineIndexFormatVersion`, which is the version an
/// editor that is not reindexing works with: `compatVersion`, else
/// `:version`, else — with no `:data` — `determineVersionForFreshIndex`,
/// else `fulltextEnabled ? V1 : V2`.
///
/// # Errors
///
/// [`IndexError::DefinitionRejected`](crate::index::IndexError::DefinitionRejected) where Oak's own reads throw;
/// [`definition_settings::check`](super::definition_settings::check) has already rejected a version other
/// than 1 or 2.
pub fn format_version(definition: &NodeState<'_>, definition_path: &str) -> IndexResult<i64> {
    let reader = Reader::outside(definition_path);
    for name in ["compatVersion", ":version"] {
        if let Some(property) = definition.property(name)? {
            return Ok(i64::from(reader.direct_int(definition, &property)?));
        }
    }
    if definition
        .child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)?
        .is_none()
    {
        return Ok(DEFAULT_FORMAT_VERSION);
    }
    Ok(if reader.boolean(definition, "fulltextEnabled", true)? {
        1
    } else {
        DEFAULT_FORMAT_VERSION
    })
}

/// `IndexDefinition.determineVersionForFreshIndex`, which
/// `ReindexOperations.apply` writes as `:version` and rebuilds the
/// definition with: `compatVersion` when present, else the default V2 —
/// raised to an existing `:version` that is higher, which none is.
///
/// # Errors
///
/// [`IndexError::DefinitionRejected`](crate::index::IndexError::DefinitionRejected) where Oak's direct read throws.
pub fn fresh_format_version(definition: &NodeState<'_>, definition_path: &str) -> IndexResult<i64> {
    match definition.property("compatVersion")? {
        Some(property) => Ok(i64::from(
            Reader::outside(definition_path).direct_int(definition, &property)?,
        )),
        None => Ok(DEFAULT_FORMAT_VERSION),
    }
}
