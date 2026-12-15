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

use std::collections::HashSet;

use crate::content::BinaryValue;
use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::index::lucene::analysis::custom::{
    self, AnalysisError, AnalyzerNode, CustomAnalyzer, PropertyValue as AnalyzerValue,
};
use crate::index::{IndexError, IndexResult};
use crate::segment::record::RecordIdentifier;

/// `FulltextIndexConstants.ANALYZERS`.
pub const ANALYZERS: &str = "analyzers";

/// The deepest `analyzers` subtree [`read_analyzers`] walks.
const MAX_ANALYZER_TREE_DEPTH: usize = 128;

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
    let mut ancestors = HashSet::new();
    analyzer_node(&analyzers, definition_path, 0, &mut ancestors).map(Some)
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
fn analyzer_node(
    node: &NodeState<'_>,
    definition_path: &str,
    depth: usize,
    ancestors: &mut HashSet<RecordIdentifier>,
) -> IndexResult<AnalyzerNode> {
    if depth > MAX_ANALYZER_TREE_DEPTH {
        return Err(IndexError::Record(crate::Error::InvalidFormat {
            details: format!(
                "analyzers subtree at {definition_path} exceeds maximum depth of {MAX_ANALYZER_TREE_DEPTH}"
            ),
        }));
    }
    let record_id = node.record_identifier();
    if !ancestors.insert(record_id) {
        return Err(IndexError::Record(crate::Error::InvalidFormat {
            details: format!(
                "cycle in analyzers subtree at {definition_path} (record {record_id})"
            ),
        }));
    }
    let result = read_analyzer_node_inner(node, definition_path, depth, ancestors);
    ancestors.remove(&record_id);
    result
}

fn read_analyzer_node_inner(
    node: &NodeState<'_>,
    definition_path: &str,
    depth: usize,
    ancestors: &mut HashSet<RecordIdentifier>,
) -> IndexResult<AnalyzerNode> {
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
        children.push((
            name,
            analyzer_node(&child, definition_path, depth + 1, ancestors)?,
        ));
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

#[cfg(test)]
mod tests {
    use super::{MAX_ANALYZER_TREE_DEPTH, read_analyzers};
    use crate::content::node::NodeState;
    use crate::content::provider::tests::MemorySegmentProvider;
    use crate::content::template::tests::{TemplateArity, template_record};
    use crate::index::IndexError;
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;
    use crate::writer::content_edit::fixture::{self, Node};

    fn small_string_record(text: &str) -> Vec<u8> {
        let mut bytes = vec![text.len() as u8];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    }

    fn identifier_bytes(record_number: u32) -> [u8; 6] {
        let mut bytes = [0u8; 6];
        bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
        bytes
    }

    fn node_record(own_record_number: u32, template_record_number: u32, child: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&identifier_bytes(own_record_number));
        bytes.extend_from_slice(&identifier_bytes(template_record_number));
        bytes.extend_from_slice(&identifier_bytes(child));
        bytes
    }

    #[test]
    fn read_analyzers_rejects_cyclic_subtree_with_invalid_format() {
        let segment = data_segment_identifier(1);
        let records = vec![
            (1, 4, small_string_record("analyzers")),
            (2, 4, small_string_record("default")),
            (3, 4, small_string_record("cycle")),
            (
                20,
                6,
                template_record(None, &[], &TemplateArity::One(1), None, &[]),
            ),
            (
                21,
                6,
                template_record(None, &[], &TemplateArity::One(2), None, &[]),
            ),
            (
                22,
                6,
                template_record(None, &[], &TemplateArity::One(3), None, &[]),
            ),
            // definition (30) -> "analyzers" (31) -> "default" (32) -> "cycle" (31)
            (30, 7, node_record(30, 20, 31)),
            (31, 7, node_record(31, 21, 32)),
            (32, 7, node_record(32, 22, 31)),
        ];
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));

        let definition = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
        let err = read_analyzers(&definition, "/oak:index/lucene")
            .expect_err("cyclic analyzers subtree must fail");
        assert!(
            matches!(err, IndexError::Record(crate::Error::InvalidFormat { .. })),
            "expected InvalidFormat, got {err:?}"
        );
    }

    #[test]
    fn read_analyzers_rejects_overly_deep_subtree_with_invalid_format() {
        let mut deepest = Node::default();
        for depth in (0..=MAX_ANALYZER_TREE_DEPTH).rev() {
            deepest = Node::default().child(&format!("n{depth}"), deepest);
        }
        let definition = Node::default().child("analyzers", deepest);
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, &definition);
        let store = writer.finish().expect("segments");
        let root = NodeState::new(&store, record);

        let err = read_analyzers(&root, "/oak:index/lucene")
            .expect_err("overly deep analyzers subtree must fail");
        assert!(
            matches!(err, IndexError::Record(crate::Error::InvalidFormat { .. })),
            "expected InvalidFormat, got {err:?}"
        );
    }

    #[test]
    fn read_analyzers_accepts_subtree_at_depth_limit() {
        let mut node = Node::default();
        for depth in (0..MAX_ANALYZER_TREE_DEPTH).rev() {
            node = Node::default().child(&format!("n{depth}"), node);
        }
        let definition = Node::default().child("analyzers", node);
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, &definition);
        let store = writer.finish().expect("segments");
        let root = NodeState::new(&store, record);

        assert!(
            read_analyzers(&root, "/oak:index/lucene")
                .expect("at-limit analyzers subtree succeeds")
                .is_some()
        );
    }
}
