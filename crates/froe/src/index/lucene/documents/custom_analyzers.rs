//! A definition's `analyzers` node, read as `NodeStateAnalyzerFactory`
//! reads it, and built as `LuceneIndexDefinition.collectAnalyzers` builds
//! it (`docs/analysis/lucene-custom-analysis.md`).
//!
//! Oak builds **every** child of `analyzers` when it constructs the
//! definition, so one child's failure fails the definition, and indexes
//! with the one named `default` (`createAnalyzer`); `index` and `query`
//! children are built and checked like any other, and used by nothing on
//! the indexing path. The analyzer itself is `crate::index::lucene::
//! analysis::custom`; this module turns the node state into its input.

use crate::content::BinaryValue;
use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::index::lucene::analysis::custom::{
    self, AnalysisError, AnalyzerNode, CustomAnalyzer, PropertyValue as AnalyzerValue,
};
use crate::index::{IndexError, IndexResult};

/// `FulltextIndexConstants.ANALYZERS`.
pub const ANALYZERS: &str = "analyzers";

/// The `analyzers` node of a definition that declares at least one
/// analyzer, read whole; `None` when it has no child.
///
/// # Errors
///
/// A read of the store, or an external binary resource froe cannot read.
pub fn read_analyzers(
    definition: &NodeState<'_>,
    definition_path: &str,
) -> IndexResult<Option<AnalyzerNode>> {
    let Some(analyzers) = definition.child_node(ANALYZERS)? else {
        return Ok(None);
    };
    if analyzers.child_node_entries()?.is_empty() {
        return Ok(None);
    }
    analyzer_node(&analyzers, definition_path).map(Some)
}

/// `collectAnalyzers` over `node`: every child built, the `default` one
/// returned.
///
/// # Errors
///
/// [`IndexError::DefinitionRejected`] with the exception a factory throws,
/// which fails the definition's construction as it fails Oak's;
/// [`IndexError::Refused`] for a construction whose answer depends on the
/// consumer JVM or deployment, under
/// [`crate::index::lucene::analysis::custom::unsupported_rule`].
pub fn build_default(
    node: &AnalyzerNode,
    definition_path: &str,
) -> IndexResult<Option<CustomAnalyzer>> {
    custom::build_default_analyzer(node).map_err(|error| match error {
        AnalysisError::Java(exception) => IndexError::DefinitionRejected {
            definition_path: definition_path.to_owned(),
            exception: exception
                .class_name
                .rsplit('.')
                .next()
                .unwrap_or(&exception.class_name)
                .to_owned(),
            details: exception.to_string(),
        },
        AnalysisError::Unsupported(what) | AnalysisError::Undecidable(_, what) => {
            IndexError::Refused {
                path: definition_path.to_owned(),
                rule: crate::index::lucene::analysis::custom::unsupported_rule(&what),
                reason: format!("its analyzers node builds what froe cannot decide: {what}"),
            }
        }
    })
}

/// One node, properties and children in node-state order.
fn analyzer_node(node: &NodeState<'_>, definition_path: &str) -> IndexResult<AnalyzerNode> {
    let mut properties = Vec::new();
    for property in node.properties()? {
        let value = match &property.values {
            PropertyValues::Single(PropertyValue::Binary(binary)) => {
                AnalyzerValue::Binary(binary_content(node, binary, definition_path)?)
            }
            PropertyValues::Single(PropertyValue::String(text))
                if property.property_type == PropertyType::String =>
            {
                AnalyzerValue::String(text.clone())
            }
            PropertyValues::Single(value) => AnalyzerValue::Other {
                type_name: type_name(property.property_type).to_owned(),
                as_string: value.as_text().unwrap_or_default(),
            },
            PropertyValues::Multiple(values) => AnalyzerValue::Multiple {
                type_name: format!("{}S", type_name(property.property_type)),
                values: values.iter().filter_map(PropertyValue::as_text).collect(),
            },
        };
        properties.push((property.name.clone(), value));
    }
    let mut children = Vec::new();
    for (name, child) in node.child_node_entries()? {
        children.push((name, analyzer_node(&child, definition_path)?));
    }
    Ok(AnalyzerNode {
        properties,
        children,
    })
}

/// A binary resource's bytes: `getValue(Type.BINARY).getNewStream()`.
///
/// An external binary is read as every other binary of the batch is: an
/// in-memory `0x` id carries its bytes, any other id is a record of the
/// data store the batch names ([`with_data_store`]). Without one froe
/// cannot know the deployment's blob store, which is
/// `R-external-blob-store`'s decision.
fn binary_content(
    node: &NodeState<'_>,
    binary: &BinaryValue,
    definition_path: &str,
) -> IndexResult<Vec<u8>> {
    match binary {
        BinaryValue::Inline {
            record_identifier, ..
        } => Ok(crate::content::value::read_binary_content(
            node.provider(),
            *record_identifier,
        )?),
        BinaryValue::External { blob_identifier } => DATA_STORE.with(|data_store| {
            crate::writer::content_edit::external_content(
                data_store.borrow().as_ref(),
                blob_identifier,
            )
            .map_err(|problem| IndexError::Refused {
                path: definition_path.to_owned(),
                rule: "R-external-blob-store",
                reason: format!(
                    "an analyzer resource is the external binary {blob_identifier}, which \
                     froe reads only from the data store the batch names: {problem:?}"
                ),
            })
        }),
    }
}

thread_local! {
    /// The data store the running batch names, for analyzer resources.
    static DATA_STORE: std::cell::RefCell<Option<crate::writer::content_edit::DataStore>> =
        const { std::cell::RefCell::new(None) };
}

/// Restores the data store an outer scope named when dropped.
pub(crate) struct DataStoreScope {
    previous: Option<crate::writer::content_edit::DataStore>,
}

impl Drop for DataStoreScope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        DATA_STORE.with(|data_store| *data_store.borrow_mut() = previous);
    }
}

/// Names the data store analyzer resources are read from on this thread
/// until the returned scope is dropped. The definition reads that build
/// analyzers happen on the thread that stages the batch.
pub(crate) fn with_data_store(
    data_store: Option<&crate::writer::content_edit::DataStore>,
) -> DataStoreScope {
    let previous = DATA_STORE.with(|current| current.replace(data_store.cloned()));
    DataStoreScope { previous }
}

/// Where the external binary `identifier` is, through the data store
/// [`with_data_store`] names on this thread: what the Lucene directory
/// reader opens a file stored outside the segments from.
pub(crate) fn scoped_external_source(
    identifier: &str,
) -> Result<
    crate::writer::content_edit::ExternalSource,
    crate::writer::content_edit::ExternalBlobProblem,
> {
    DATA_STORE.with(|data_store| {
        crate::writer::content_edit::external_source(data_store.borrow().as_ref(), identifier)
    })
}

/// `Type.getName()` of a single-valued type.
const fn type_name(property_type: PropertyType) -> &'static str {
    match property_type {
        PropertyType::String => "STRING",
        PropertyType::Binary => "BINARY",
        PropertyType::Long => "LONG",
        PropertyType::Double => "DOUBLE",
        PropertyType::Date => "DATE",
        PropertyType::Boolean => "BOOLEAN",
        PropertyType::Name => "NAME",
        PropertyType::Path => "PATH",
        PropertyType::Reference => "REFERENCE",
        PropertyType::WeakReference => "WEAKREFERENCE",
        PropertyType::Uri => "URI",
        PropertyType::Decimal => "DECIMAL",
    }
}
