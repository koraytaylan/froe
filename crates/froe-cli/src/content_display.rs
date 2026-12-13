//! Content commands: showing single nodes and trees.

use froe::content::PropertyValues;
use froe::content::node::NodeState;
use froe::content::path::normalized_path;
use froe::content::property::PropertyValue;
use froe::journal::parse_record_identifier_text;
use froe::store::Repository;
use froe::writer::content_edit::{
    ContentPath, node_at, node_spec, print_node_spec, print_property, typed_property,
};
use froe_export::json::append_json_values;
use std::process::ExitCode;

use crate::output::sanitize_terminal_text;

/// `froe node`: one node's properties and child names.
pub(crate) fn print_node(repository: &Repository, path: &str) -> froe::Result<bool> {
    let Some(node) = repository.node_at_path(path)? else {
        return Ok(false);
    };
    println!(
        "path              {}",
        sanitize_terminal_text(&normalized_path(path))
    );
    println!("record            {}", node.record_identifier());
    println!("stable identifier {}", node.stable_identifier()?);
    for property in node.properties()? {
        println!(
            "property          {} <{}{}> = {}",
            sanitize_terminal_text(&property.name),
            property.property_type.jcr_name(),
            if matches!(property.values, PropertyValues::Multiple(_)) {
                "[]"
            } else {
                ""
            },
            render_values(&property.values),
        );
    }
    for (name, child) in node.child_node_entries()? {
        println!(
            "child             {}  {}",
            sanitize_terminal_text(&name),
            child.record_identifier()
        );
    }
    Ok(true)
}

/// `froe tree`: the tree under a path, one indented line per node.
/// Iterative traversal with active-ancestor cycle detection, so a large
/// `--depth` over a deep tree cannot overflow the stack and a corrupt
/// cyclic pointer returns `Error::InvalidFormat` instead of looping,
/// while legitimate shared subtrees (DAGs) still render normally.
pub(crate) fn print_tree(repository: &Repository, path: &str, depth: usize) -> froe::Result<bool> {
    enum TreeStep<'provider> {
        Visit {
            node: NodeState<'provider>,
            name: String,
            level: usize,
        },
        Leave {
            record: froe::segment::record::RecordIdentifier,
        },
    }

    let Some(root) = repository.node_at_path(path)? else {
        return Ok(false);
    };

    let mut stack = vec![TreeStep::Visit {
        node: root,
        name: normalized_path(path),
        level: 0,
    }];
    let mut ancestors = std::collections::HashSet::new();
    while let Some(step) = stack.pop() {
        match step {
            TreeStep::Leave { record } => {
                ancestors.remove(&record);
            }
            TreeStep::Visit { node, name, level } => {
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
                stack.push(TreeStep::Leave { record });

                let primary_type =
                    node.property("jcr:primaryType")?
                        .and_then(|property| match property.values {
                            PropertyValues::Single(PropertyValue::Name(name)) => Some(name),
                            _ => None,
                        });
                let indentation = level * 2;
                let display_name = sanitize_terminal_text(&name);
                match primary_type {
                    Some(primary_type) => println!(
                        "{:indentation$}{display_name}  [{}]",
                        "",
                        sanitize_terminal_text(&primary_type)
                    ),
                    None => println!("{:indentation$}{display_name}", ""),
                }
                if level < depth {
                    for (child_name, child) in node.child_node_entries()?.into_iter().rev() {
                        stack.push(TreeStep::Visit {
                            node: child,
                            name: child_name,
                            level: level + 1,
                        });
                    }
                }
            }
        }
    }
    Ok(true)
}

/// Renders property values for terminal display, JSON-style.
fn render_values(values: &PropertyValues) -> String {
    let mut buffer = String::new();
    append_json_values(&mut buffer, values);
    buffer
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

/// Splits `PATH/@NAME` into the node path and the property name.
fn split_property(path: &str) -> (&str, Option<&str>) {
    match path.rfind("/@") {
        Some(at) => {
            let node = if at == 0 { "/" } else { &path[..at] };
            (node, Some(&path[at + 2..]))
        }
        None => (path, None),
    }
}

fn refuse(message: &str) -> ExitCode {
    eprintln!("froe: {}", sanitize_terminal_text(message));
    ExitCode::FAILURE
}

/// `froe get`: one node or property in the edit format, on one line.
pub(crate) fn print_get(
    repository: &Repository,
    path: &str,
    depth: usize,
    source: &ReadSource,
) -> froe::Result<ExitCode> {
    let (node_path, property_name) = split_property(path);
    let node_path = match ContentPath::parse(node_path) {
        Ok(parsed) => parsed,
        Err(problem) => return Ok(refuse(&format!("{node_path}: {problem}"))),
    };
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
    let Some(node) = node_at(root, &node_path)? else {
        return Ok(refuse(&format!("no node at {node_path}")));
    };
    match property_name {
        None => println!("{}", print_node_spec(&node_spec(&node, depth)?)),
        Some(name) => match node.property(name)? {
            Some(property) if !name.starts_with(':') => {
                println!("{}", print_property(&typed_property(property)));
            }
            _ => return Ok(refuse(&format!("no property {name} at {node_path}"))),
        },
    }
    Ok(ExitCode::SUCCESS)
}
