//! The store as the evaluation reads it: its binaries' content and the
//! administrative session's name mapping.

use crate::content::value::{BinaryValue, read_binary_content};
use crate::content::{NodeState, SegmentProvider};
use crate::index::lucene::directory::QUERY_EXTERNAL_BLOB_RULE;
use crate::query::QueryError;
use crate::query::indexes::property::unreadable;
use crate::query::model::values::conversion::{BinaryContent, OakPathMapper};
use crate::writer::content_edit::{SessionNamespaces, SessionPath};

/// The store's binaries as the value conversions read them: an inline
/// binary's bytes, which `SegmentReader.readString` decodes as UTF-8 with
/// replacement (the default [`BinaryContent::text`]).
///
/// **Open (probe follow-up 2; handed on by 1365):** a binary held in an external blob store is refused
/// (`R-query-external-blob`); what `readString` makes of an external
/// record, and reading a `FileDataStore` record through `--data-store`,
/// are not settled.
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
            BinaryValue::External { blob_identifier } => Err(QueryError::refused(
                QUERY_EXTERNAL_BLOB_RULE,
                format!(
                    "the binary {blob_identifier} is held in an external blob store, whose \
                     content a query value does not read"
                ),
            )),
        }
    }
}

/// The administrative session's `NamePathMapper.getOakPath` over the
/// store's namespace registry (QL §11.1): `{uri}local` and remapped
/// prefixes mapped, `.`/`..`/`[1]` normalised, `None` for a path that does
/// not parse.
///
/// **Open (probe follow-up 2; handed on by 1365):** an identifier path `[id]` is resolved by Oak through
/// `IdentifierManager.getPath`; froe answers `None` (as for an unknown
/// identifier) without looking the identifier up.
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
