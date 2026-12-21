//! Content commands: showing single nodes and trees.

use froe::content::PropertyValues;
use froe::content::path::normalized_path;
use froe::content::property::PropertyValue;
use froe::journal::parse_record_identifier_text;
use froe::store::RepositoryHead;
use froe::writer::content_edit::{
    ContentPath, MAXIMUM_LINE_BYTES, node_at, node_spec, print_node_spec, print_snapshot_property,
};
use froe_export::json::append_json_values;
use std::io::Write as _;
use std::process::ExitCode;

use crate::output::sanitize_terminal_text;

/// `froe node`: one node's properties and child names.
pub(crate) fn print_node(
    repository: &RepositoryHead,
    path: &str,
    limit: Option<usize>,
) -> froe::Result<bool> {
    let Some(node) = repository.node_at_path(path)? else {
        return Ok(false);
    };
    let mut output = crate::output::listing_stdout();
    write_node_header(&mut output, path, node)?;
    let mut values = String::new();
    node.visit_properties(|property| {
        values.clear();
        append_json_values(&mut values, &property.values);
        writeln!(
            output,
            "property          {} <{}{}> = {values}",
            sanitize_terminal_text(&property.name),
            property.property_type.jcr_name(),
            if matches!(property.values, PropertyValues::Multiple(_)) {
                "[]"
            } else {
                ""
            },
        )?;
        Ok(())
    })?;
    if limit == Some(0) {
        output.flush()?;
        return Ok(true);
    }
    for entry in node.children()?.take(limit.unwrap_or(usize::MAX)) {
        let (name, child) = entry?;
        writeln!(
            output,
            "child             {}  {}",
            sanitize_terminal_text(&name),
            child.record_identifier()
        )?;
    }
    output.flush()?;
    Ok(true)
}

fn write_node_header(
    output: &mut impl std::io::Write,
    path: &str,
    node: froe::content::NodeState<'_>,
) -> froe::Result<()> {
    writeln!(
        output,
        "path              {}",
        sanitize_terminal_text(&normalized_path(path))
    )?;
    writeln!(output, "record            {}", node.record_identifier())?;
    writeln!(output, "stable identifier {}", node.stable_identifier()?)?;
    // Make the identity visible to pipes before decoding large properties.
    output.flush()?;
    Ok(())
}

/// `froe tree`: the tree under a path, one indented line per node.
/// Iterative traversal with active-ancestor cycle detection, so a large
/// `--depth` over a deep tree cannot overflow the stack and a corrupt
/// cyclic pointer returns `Error::InvalidFormat` instead of looping,
/// while legitimate shared subtrees (DAGs) still render normally.
pub(crate) fn print_tree(
    repository: &RepositoryHead,
    path: &str,
    depth: usize,
    limit: Option<usize>,
) -> froe::Result<bool> {
    let Some(root) = repository.node_at_path(path)? else {
        return Ok(false);
    };

    let mut output = crate::output::listing_stdout();
    let mut stack = Vec::new();
    let mut ancestors = std::collections::HashSet::new();
    let mut current = (normalized_path(path), root);
    for remaining in (0..limit.unwrap_or(usize::MAX)).rev() {
        let (name, node) = current;
        let record = node.record_identifier();
        if !ancestors.insert(record) {
            return Err(froe::Error::InvalidFormat {
                details: format!(
                    "the node at {} is its own ancestor, so the tree cannot be \
                     rendered; this is corruption, not deep content",
                    sanitize_terminal_text(&name)
                ),
            });
        }
        let level = stack.len();
        let indentation = level * 2;
        let display_name = sanitize_terminal_text(&name);
        match node
            .property("jcr:primaryType")?
            .map(|property| property.values)
        {
            Some(PropertyValues::Single(PropertyValue::Name(primary_type))) => writeln!(
                output,
                "{:indentation$}{display_name}  [{}]",
                "",
                sanitize_terminal_text(&primary_type)
            )?,
            _ => writeln!(output, "{:indentation$}{display_name}", "")?,
        }
        if remaining == 0 {
            break;
        }
        if level < depth {
            stack.push((record, node.children()?));
        } else {
            ancestors.remove(&record);
        }
        // Only ancestors whose children are still being read stay live.
        current = loop {
            let Some((parent, siblings)) = stack.last_mut() else {
                output.flush()?;
                return Ok(true);
            };
            if let Some(child) = siblings.next() {
                break child?;
            }
            ancestors.remove(parent);
            stack.pop();
        };
    }
    output.flush()?;
    Ok(true)
}

/// Which state `froe get` reads.
pub(crate) enum ReadSource {
    /// The repository head.
    Head,
    /// The content a named checkpoint holds.
    Checkpoint(String),
    /// The content under a super-root record.
    Revision(String),
}

fn refuse(message: &str) -> ExitCode {
    eprintln!("froe: {}", sanitize_terminal_text(message));
    ExitCode::FAILURE
}

/// Resolve the snapshot once and emit each requested item in the edit format.
pub(crate) fn print_get<'a>(
    repository: &RepositoryHead,
    targets: impl Iterator<Item = (&'a str, Option<&'a str>)>,
    depth: usize,
    source: &ReadSource,
) -> froe::Result<ExitCode> {
    let root = match source {
        ReadSource::Head => Some(repository.content_root()?),
        ReadSource::Checkpoint(name) => match repository
            .checkpoints()?
            .into_iter()
            .find(|(candidate, _)| candidate == name)
        {
            Some((_, checkpoint)) => checkpoint.child_node("root")?,
            None => return Ok(refuse(&format!("no checkpoint named {name}"))),
        },
        ReadSource::Revision(text) => match parse_record_identifier_text(text) {
            Some(record) => repository.node(record).child_node("root")?,
            None => return Ok(refuse(&format!("{text} is not a record identifier"))),
        },
    };
    let Some(root) = root else {
        return Ok(refuse("that state has no content root"));
    };
    let mut output = std::io::stdout().lock();
    for (node_path, property_name) in targets {
        let node_path = match ContentPath::parse(node_path) {
            Ok(parsed) => parsed,
            Err(problem) => return Ok(refuse(&format!("{node_path}: {problem}"))),
        };
        let Some(node) = node_at(root, &node_path)? else {
            return Ok(refuse(&format!("no node at {node_path}")));
        };
        let line = match property_name {
            None => print_node_spec(&node_spec(&node, depth)?),
            Some(name) => match node.property(name)? {
                Some(property) if !name.starts_with(':') => print_snapshot_property(property)?,
                _ => return Ok(refuse(&format!("no property {name} at {node_path}"))),
            },
        };
        if line.len() > MAXIMUM_LINE_BYTES {
            return Ok(refuse(&format!(
                "snapshot exceeds the edit format limit of {MAXIMUM_LINE_BYTES} bytes per line. Reduce --depth or read individual nodes and properties"
            )));
        }
        writeln!(output, "{line}")?;
    }
    output.flush()?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    #[test]
    fn redirected_node_header_reaches_the_reader_before_properties() {
        let directory = tempfile::tempdir().unwrap();
        let store = froe::writer::store_writer::WritableRepository::open(directory.path()).unwrap();
        let mut output = std::io::BufWriter::new(Vec::new());
        super::write_node_header(&mut output, "/", store.head_node()).unwrap();
        let header = std::str::from_utf8(output.get_ref()).unwrap();
        assert_eq!(header.lines().count(), 3);
        assert!(header.contains("stable identifier "));
        store.close().unwrap();
    }
}
