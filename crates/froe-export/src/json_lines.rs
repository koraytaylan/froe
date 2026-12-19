//! The JSON lines sink: one JSON object per node.
//!
//! Each node becomes one line:
//!
//! ```json
//! {"path":"/content","properties":{"jcr:primaryType":"nt:unstructured","title":"Hello"}}
//! ```
//!
//! Inline binaries appear as `{"binary_length":N}` and external binaries
//! as `{"binary_reference":"..."}` — binary *content* is never embedded,
//! which keeps the export fast and the output line-oriented.

use std::io::Write;

use froe::content::VisitedNode;

use crate::export::{ExportSink, ExportedNode, Properties};
use crate::json::{JsonString, JsonValues};

/// An [`ExportSink`] writing one JSON object per node to a writer.
/// A failed read or write can leave a partial line in the writer.
pub struct JsonLinesSink<W: Write> {
    writer: W,
}

impl<W: Write> JsonLinesSink<W> {
    /// Creates a sink writing to `writer`. Wrap files in a
    /// [`std::io::BufWriter`] to combine the writes within each line.
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    fn write_line(&mut self, path: &str, properties: &Properties<'_>) -> froe::Result<()> {
        write!(
            self.writer,
            "{{\"path\":{},\"properties\":{{",
            JsonString(path)
        )?;
        let mut separator = "";
        properties.visit(|property| {
            write!(
                self.writer,
                "{separator}{}:{}",
                JsonString(&property.name),
                JsonValues(&property.values)
            )?;
            separator = ",";
            Ok(())
        })?;
        self.writer.write_all(b"}}\n")?;
        Ok(())
    }
}

impl<W: Write> ExportSink for JsonLinesSink<W> {
    fn write_node(&mut self, node: &ExportedNode<'_>) -> froe::Result<()> {
        self.write_line(node.path, &Properties::Decoded(node.properties))
    }

    fn write_visited(&mut self, visited: &VisitedNode<'_, '_>) -> froe::Result<()> {
        self.write_line(visited.path, &Properties::Stored(visited.node))
    }

    fn finish(&mut self) -> froe::Result<()> {
        self.writer.flush()?;
        Ok(())
    }
}
