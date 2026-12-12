//! The store as the evaluation reads it: its binaries' content and the
//! administrative session's name mapping.

use crate::content::value::{BinaryValue, read_binary_content};
use crate::content::{NodeState, SegmentProvider};
use crate::query::QueryError;
use crate::query::blob_store;
use crate::query::indexes::property::unreadable;
use crate::query::model::values::conversion::{BinaryContent, OakPathMapper, java_utf8};
use crate::writer::content_edit::{SessionNamespaces, SessionPath};

/// The store's binaries as the value conversions read them, through the
/// `FileDataStore` the provider names ([`SegmentProvider::data_store`];
/// probe follow-up 2 of plan 0013, `crate::query::blob_store` has the
/// probe):
///
/// * an inline binary's bytes, which `SegmentReader.readString` decodes as
///   UTF-8 with replacement;
/// * an external binary's content from the data store
///   ([`blob_store::content`]), its length from its identifier
///   ([`blob_store::length`]), and as a string the
///   `IllegalStateException` `readString` throws over its record
///   ([`blob_store::read_string_error`]), data store or not.
pub(crate) struct StoreBinaries<'a> {
    /// The store.
    pub(crate) provider: &'a dyn SegmentProvider,
}

impl BinaryContent for StoreBinaries<'_> {
    fn bytes(&self, binary: &BinaryValue) -> Result<Vec<u8>, QueryError> {
        match binary {
            BinaryValue::Inline {
                record_identifier, ..
            } => read_binary_content(self.provider, *record_identifier)
                .map_err(|error| unreadable(&error)),
            BinaryValue::External { blob_identifier } => {
                blob_store::content(self.provider.data_store(), blob_identifier)
            }
        }
    }

    fn text(&self, binary: &BinaryValue) -> Result<String, QueryError> {
        match binary {
            BinaryValue::Inline { .. } => Ok(java_utf8(&self.bytes(binary)?)),
            BinaryValue::External { blob_identifier } => {
                Err(blob_store::read_string_error(blob_identifier))
            }
        }
    }

    fn length(&self, binary: &BinaryValue) -> Result<u64, QueryError> {
        match binary {
            BinaryValue::Inline { length, .. } => Ok(*length),
            BinaryValue::External { blob_identifier } => {
                blob_store::length(self.provider.data_store(), blob_identifier)
            }
        }
    }
}

/// The query's `NamePathMapper.getOakPath` over the store's namespace
/// registry (QL §11.1): `{uri}local` and remapped prefixes mapped,
/// `.`/`..`/`[1]` normalised, `None` for a path that does not parse.
///
/// An identifier path `[id]` is `None` whether or not a node has the
/// identifier: the mapper `QueryEngineImpl.parseQuery` gives the query is
/// `new NamePathMapperImpl(new LocalNameMapper(…))`, with no
/// `IdentifierManager`, so `getOakPath` returns `null` for it ("could not
/// resolve identifier"). Probed in the pinned image (the `id` lines of
/// `tests/fixtures/query-probe-follow-up-2/out/out.tsv`, probe follow-up 2 of
/// plan 0013) over nodes with `jcr:uuid`: `[uuid]` of an existing node
/// cast or compared as a PATH or NAME matches nothing, and `NAME(s) =
/// '[uuid]'` fails as for any invalid name.
pub(crate) struct StoreMapper {
    /// The registry, read once (as a session holds it).
    namespaces: SessionNamespaces,
}

impl StoreMapper {
    /// The mapper of the content root `root`.
    ///
    /// # Errors
    ///
    /// The namespace registry cannot be read. It is read here once and
    /// kept, so that no NAME conversion reads it again.
    pub(crate) fn new(root: NodeState<'_>) -> Result<Self, QueryError> {
        let namespaces = SessionNamespaces::read(&root).map_err(|error| unreadable(&error))?;
        Ok(Self { namespaces })
    }
}

impl OakPathMapper for StoreMapper {
    fn oak_path(&self, jcr_path: &str) -> Option<String> {
        match self.namespaces.oak_path(jcr_path) {
            SessionPath::Oak(path) => Some(path),
            // See the type's docs for the identifier case.
            SessionPath::Identifier(_) | SessionPath::Null => None,
        }
    }
}
