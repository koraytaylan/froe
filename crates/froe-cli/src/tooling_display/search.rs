//! Streaming the results of a read-only record search.

use std::io::{self, Write as _};
use std::path::Path;

use froe::tooling::search::{SearchQuery, search_nodes_visiting_with_limit};

use crate::progress::Reporter;

/// `froe search-nodes`: print nodes matching the given predicates.
pub(crate) fn print_search(
    repository: &Path,
    has_properties: &[String],
    has_children: &[String],
    property_values: &[(String, String)],
    limit: usize,
    reporter: &Reporter,
) -> froe::Result<()> {
    let query = SearchQuery {
        has_properties: has_properties.to_vec(),
        has_children: has_children.to_vec(),
        property_values: property_values.to_vec(),
    };
    if query.is_empty() {
        // An error, not a quiet return: scripts must see a failure exit
        // code when the search never ran.
        return Err(froe::Error::InvalidFormat {
            details: "search-nodes needs at least one predicate".to_owned(),
        });
    }
    // Streamed, not collected: the scan visits every node record in the
    // store, so a broad predicate would otherwise buffer every match before
    // printing the first. Printing as they are found also means the operator
    // sees results during the scan rather than after it.
    let mut found = 0usize;
    let mut output = io::stdout().lock();
    let mut write_error = None;
    let unreadable_nodes = search_nodes_visiting_with_limit(
        repository,
        &query,
        limit,
        &mut reporter.clone(),
        &mut |node_match| {
            found += 1;
            let result = reporter.while_suspended(|| {
                writeln!(
                    output,
                    "{}  stable {}",
                    node_match.record, node_match.stable_identifier
                )
            });
            if let Err(error) = result {
                write_error = Some(error);
                return std::ops::ControlFlow::Break(());
            }
            std::ops::ControlFlow::Continue(())
        },
    )?;
    reporter.finish();
    if let Some(error) = write_error {
        return Err(error.into());
    }
    writeln!(output, "{found} matching nodes")?;
    output.flush()?;
    if limit != 0 && found >= limit {
        eprintln!(
            "froe: stopped at the --limit of {limit}; raise it or pass --limit 0 for every match"
        );
    }
    if unreadable_nodes > 0 {
        eprintln!(
            "froe: {unreadable_nodes} record table entries could not be read and were skipped"
        );
    }
    Ok(())
}
