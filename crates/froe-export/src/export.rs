//! The export driver: one traversal feeding any sink.
//!
//! [`export_subtree`] owns the walk — document order, depth limiting,
//! and the core traversal's cycle and node-budget hardening — while an
//! [`ExportSink`] owns the output format. Built-in sinks decode properties
//! one at a time, even when many slots share a large value record.

use froe::content::node::{NodeState, PropertyState};
use froe::content::{DepthFirstTraversal, VisitedNode};
use froe::store::Repository;

/// One node as handed to an export sink, valid for the duration of the
/// [`ExportSink::write_node`] call.
pub struct ExportedNode<'export> {
    /// The node's content path.
    pub path: &'export str,
    /// How many levels below the export root the node sits.
    pub depth: usize,
    /// The node's properties, in template order, with `jcr:primaryType`
    /// and `jcr:mixinTypes` synthesized first — the same view
    /// [`froe::content::node::NodeState::properties`] presents.
    pub properties: &'export [PropertyState],
}

/// Both the public slice-based sink API and the traversal feed the same
/// encoders. Only the former requires all properties to be resident.
pub(crate) enum Properties<'a> {
    Decoded(&'a [PropertyState]),
    Stored(NodeState<'a>),
}

impl Properties<'_> {
    pub(crate) fn visit(
        &self,
        mut visit: impl FnMut(&PropertyState) -> froe::Result<()>,
    ) -> froe::Result<()> {
        match self {
            Self::Decoded(properties) => properties.iter().try_for_each(visit),
            Self::Stored(node) => node.visit_properties(|property| visit(&property)),
        }
    }

    #[cfg(any(feature = "parquet", feature = "sqlite"))]
    pub(crate) fn primary_type(&self) -> froe::Result<Option<String>> {
        use froe::content::{PropertyType, PropertyValue, PropertyValues};

        if let Self::Stored(node) = self {
            let template = node.template()?;
            // Oak stores a scalar NAME primary type in the template head
            // (node-layer.md §1.4). Only a noncanonical template with a
            // stored scalar NAME needs a scan to preserve first-match order.
            if template.primary_type.is_some()
                || !template.properties.iter().any(|property| {
                    property.name == "jcr:primaryType"
                        && property.property_type == PropertyType::Name
                        && !property.is_multiple
                })
            {
                return Ok(template.primary_type.clone());
            }
        }
        let mut primary_type = None;
        self.visit(|property| {
            if primary_type.is_none()
                && property.name == "jcr:primaryType"
                && let PropertyValues::Single(PropertyValue::Name(name)) = &property.values
            {
                primary_type = Some(name.clone());
            }
            Ok(())
        })?;
        Ok(primary_type)
    }
}

/// A destination for exported nodes.
pub trait ExportSink {
    /// Writes one node. Nodes arrive in document order: each node before
    /// its children, children in storage order.
    fn write_node(&mut self, node: &ExportedNode<'_>) -> froe::Result<()>;

    /// Writes a traversal result. Override this to stream properties with
    /// [`NodeState::visit_properties`]. The default collects the entire node
    /// for sinks implementing only [`Self::write_node`]. Wrappers should
    /// forward this method so the inner sink can stream.
    fn write_visited(&mut self, visited: &VisitedNode<'_, '_>) -> froe::Result<()> {
        self.write_node(&ExportedNode {
            path: visited.path,
            depth: visited.depth,
            properties: &visited.node.properties()?,
        })
    }

    /// Completes the export: flushes buffers and writes any trailer the
    /// format requires. Called exactly once, after the last node.
    fn finish(&mut self) -> froe::Result<()>;
}

/// Streams the subtree at `path` into `sink`. A depth of `Some(limit)`
/// exports nodes at most `limit` levels below the starting node; `None`
/// exports the whole subtree. Returns the number of nodes written, or
/// `Ok(None)` when the path does not exist (the sink is then untouched).
pub fn export_subtree(
    repository: &Repository,
    path: &str,
    depth: Option<usize>,
    sink: &mut dyn ExportSink,
) -> froe::Result<Option<u64>> {
    let Some(root) = repository.node_at_path(path)? else {
        return Ok(None);
    };
    export_node(root, path, depth, sink).map(Some)
}

/// Streams the subtree rooted at `root` into `sink`, addressing nodes by
/// `path` exactly as [`export_subtree`] does. Taking the node directly —
/// rather than resolving it from the repository head — lets a caller pin
/// the export to a specific revision of the store.
pub fn export_node(
    root: NodeState<'_>,
    path: &str,
    depth: Option<usize>,
    sink: &mut dyn ExportSink,
) -> froe::Result<u64> {
    let mut traversal = DepthFirstTraversal::new(root, path, depth);
    let mut written = 0u64;
    while let Some(visited) = traversal.next_node()? {
        sink.write_visited(&visited)?;
        written += 1;
    }
    sink.finish()?;
    Ok(written)
}

/// Many slots share one large string. The last slot has a different type
/// and cannot decode, exposing any sink that collected the node up front.
#[cfg(all(test, any(feature = "sqlite", feature = "parquet")))]
pub(crate) fn node_with_invalid_last_property(
    store: &froe::writer::WritableRepository,
) -> NodeState<'_> {
    use froe::content::PropertyType;
    use froe::writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    let mut writer = store.record_writer(store.writing_generation().expect("generation"));
    let shared = writer
        .write_string(&"x".repeat(8192))
        .expect("shared value");
    let mut properties: Vec<_> = (0..256)
        .map(|index| PropertyToWrite {
            name: format!("p{index:03}"),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(shared),
        })
        .collect();
    properties.push(PropertyToWrite {
        name: "p256".to_owned(),
        property_type: PropertyType::Long,
        values: PropertyValuesToWrite::Single(writer.write_string("invalid").expect("bad long")),
    });
    let record = writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &properties)
        .expect("write node");
    writer.finish().expect("finish");
    NodeState::new(store, record)
}
