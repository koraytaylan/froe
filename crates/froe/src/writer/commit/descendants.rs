//! Installing replaced nodes at their own paths below a node, with the
//! spine above each rewritten once.

use std::collections::BTreeMap;

use crate::content::provider::SegmentProvider;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::{ChildEdits, rewrite_node_with_child_edits};

/// Rewrites `base` so that each path of `replacements` resolves to its
/// record, rewriting the spine above every replaced node and preserving
/// every other record by identifier.
///
/// The paths are written with a leading `/` and are relative to `base`:
/// `/oak:index/lucene` or `/content/site/oak:index/lucene` below the
/// content root. Every replaced node is installed **at its own path** —
/// nothing is inferred from its last name — and every node above it must
/// already exist: a missing ancestor, an empty path and one replaced path
/// lying below another are refused rather than created or merged.
///
/// # Errors
///
/// Those three refusals, and a record that cannot be read or written.
pub fn rewrite_descendants<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    base: RecordIdentifier,
    replacements: &BTreeMap<String, RecordIdentifier>,
) -> Result<RecordIdentifier> {
    let mut entries: Vec<(Vec<&str>, RecordIdentifier)> = Vec::with_capacity(replacements.len());
    for (path, record) in replacements {
        let segments: Vec<&str> = path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() {
            return Err(Error::InvalidFormat {
                details: format!("{path:?} names the node being rewritten, not a descendant"),
            });
        }
        entries.push((segments, *record));
    }
    rewrite_descendants_at(provider, writer, base, "", &entries, 0)
}

/// One level of [`rewrite_descendants`]: `entries` all lie below `base`,
/// whose own path is `at`, and their segments from `depth` on are below it.
fn rewrite_descendants_at<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    base: RecordIdentifier,
    at: &str,
    entries: &[(Vec<&str>, RecordIdentifier)],
    depth: usize,
) -> Result<RecordIdentifier> {
    let mut by_child: BTreeMap<&str, Vec<(Vec<&str>, RecordIdentifier)>> = BTreeMap::new();
    for (segments, record) in entries {
        by_child
            .entry(segments[depth])
            .or_default()
            .push((segments.clone(), *record));
    }
    let node = crate::content::node::NodeState::new(provider, base);
    let mut edits = ChildEdits::new();
    for (name, below) in by_child {
        let child_path = format!("{at}/{name}");
        let leaf = below
            .iter()
            .find(|(segments, _)| segments.len() == depth + 1);
        if let Some((_, record)) = leaf {
            if below.len() > 1 {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "{child_path} is replaced while a node below it is replaced too, and \
                         one rewrite cannot honour both"
                    ),
                });
            }
            edits.insert(name.to_owned(), Some(*record));
            continue;
        }
        let child = node.child_node(name)?.ok_or_else(|| Error::InvalidFormat {
            details: format!("{child_path} does not exist, so nothing below it can be replaced"),
        })?;
        let rewritten = rewrite_descendants_at(
            provider,
            writer,
            child.record_identifier(),
            &child_path,
            &below,
            depth + 1,
        )?;
        edits.insert(name.to_owned(), Some(rewritten));
    }
    rewrite_node_with_child_edits(provider, writer, Some(base), &edits)
}
