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
    rewrite_descendants_iteratively(provider, writer, base, &entries)
}

type ReplacementEntry<'entries> = (&'entries [&'entries str], RecordIdentifier);
type PendingChild<'entries> = (&'entries str, Vec<ReplacementEntry<'entries>>);

/// Groups `entries` by their child segment at `depth` in reverse `BTreeMap`
/// order so popping from the returned vector visits children alphabetically.
fn group_pending_children<'entries>(
    entries: &[ReplacementEntry<'entries>],
    depth: usize,
) -> Vec<PendingChild<'entries>> {
    let mut by_child: BTreeMap<&'entries str, Vec<ReplacementEntry<'entries>>> = BTreeMap::new();
    for &(segments, record) in entries {
        by_child
            .entry(segments[depth])
            .or_default()
            .push((segments, record));
    }
    let mut pending: Vec<_> = by_child.into_iter().collect();
    pending.reverse();
    pending
}

/// Iterative implementation of descendant rewriting so arbitrarily deep
/// replacement paths never overflow the call stack.
fn rewrite_descendants_iteratively<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    base: RecordIdentifier,
    entries: &[(Vec<&str>, RecordIdentifier)],
) -> Result<RecordIdentifier> {
    struct Frame<'entries> {
        base: RecordIdentifier,
        at: String,
        depth: usize,
        edits: ChildEdits,
        pending: Vec<PendingChild<'entries>>,
        parent_child_name: Option<String>,
    }

    let root_entries: Vec<ReplacementEntry<'_>> = entries
        .iter()
        .map(|(segments, record)| (segments.as_slice(), *record))
        .collect();
    let mut stack = vec![Frame {
        base,
        at: String::new(),
        depth: 0,
        edits: ChildEdits::new(),
        pending: group_pending_children(&root_entries, 0),
        parent_child_name: None,
    }];

    loop {
        let next_child = {
            let frame = stack.last_mut().expect("stack is non-empty until return");
            frame
                .pending
                .pop()
                .map(|child| (frame.base, frame.depth, child))
        };
        if let Some((frame_base, depth, (name, below))) = next_child {
            let child_path = format!("{}/{name}", stack.last().expect("frame").at);
            if let Some((_, record)) = below
                .iter()
                .find(|(segments, _)| segments.len() == depth + 1)
            {
                if below.len() > 1 {
                    return Err(Error::InvalidFormat {
                        details: format!(
                            "{child_path} is replaced while a node below it is replaced too, and \
                             one rewrite cannot honour both"
                        ),
                    });
                }
                stack
                    .last_mut()
                    .expect("frame")
                    .edits
                    .insert(name.to_owned(), Some(*record));
                continue;
            }
            let node = crate::content::node::NodeState::new(provider, frame_base);
            let child = node.child_node(name)?.ok_or_else(|| Error::InvalidFormat {
                details: format!(
                    "{child_path} does not exist, so nothing below it can be replaced"
                ),
            })?;
            let child_pending = group_pending_children(&below, depth + 1);
            stack.push(Frame {
                base: child.record_identifier(),
                at: child_path,
                depth: depth + 1,
                edits: ChildEdits::new(),
                pending: child_pending,
                parent_child_name: Some(name.to_owned()),
            });
            continue;
        }
        let finished = stack.pop().expect("frame");
        let rewritten =
            rewrite_node_with_child_edits(provider, writer, Some(finished.base), &finished.edits)?;
        if let Some(parent_name) = finished.parent_child_name {
            stack
                .last_mut()
                .expect("parent frame")
                .edits
                .insert(parent_name, Some(rewritten));
        } else {
            return Ok(rewritten);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::rewrite_descendants;
    use crate::content::node::NodeState;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::record_writer::test_support::new_writer;
    use std::collections::BTreeMap;

    #[test]
    fn rewrite_descendants_handles_deep_paths_without_stack_overflow() {
        const DEPTH: usize = 5_000;
        let mut writer = new_writer();
        let mut current = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("leaf");
        for level in (0..DEPTH).rev() {
            current = writer
                .write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::One {
                        name: format!("n{level}"),
                        node: current,
                    },
                    &[],
                )
                .expect("chain node");
        }
        let replacement = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("replacement");
        let initial_store = writer.finish().expect("finish initial");

        let mut deep_path = String::new();
        for level in 0..DEPTH {
            use std::fmt::Write as _;
            let _ = write!(deep_path, "/n{level}");
        }
        let mut replacements = BTreeMap::new();
        replacements.insert(deep_path, replacement);

        let mut writer = new_writer();
        let rewritten_root =
            rewrite_descendants(&initial_store, &mut writer, current, &replacements)
                .expect("deep rewrite_descendants must succeed without overflowing stack");
        let updated_store = writer.finish().expect("finish updated");

        // Verify the rewritten spine iteratively using an explicit depth loop.
        let mut node = NodeState::new(&updated_store, rewritten_root);
        for level in 0..DEPTH {
            node = node
                .child_node(&format!("n{level}"))
                .expect("read child")
                .expect("child present");
        }
        assert_eq!(node.record_identifier(), replacement);
    }
}
