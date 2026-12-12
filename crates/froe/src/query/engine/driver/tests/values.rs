//! `Row.getValue` of a delivered row through [`crate::query::RowValues`]
//! (QL §12.2): a selected column, an unselected `jcr:path`, the OAK-318
//! excerpt fallback over the row's own query, and an unknown column's
//! `RepositoryException`.

use super::{Collected, request, run_into, s1};
use crate::query::model::settings::Settings;

/// The probed columns of each row of `statement`.
fn probed(statement: &str, columns: &[&str]) -> Vec<Vec<String>> {
    let collected = Collected {
        probe: columns.iter().map(|column| (*column).to_owned()).collect(),
        ..Collected::default()
    };
    let run = run_into(s1(), &request(statement), &Settings::IMAGE, &[], collected);
    run.ok();
    run.collected.probed
}

#[test]
fn get_value_reads_unselected_columns() {
    let rows = probed(
        "SELECT [p] FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') AND [n] = 10",
        &["p", "jcr:path", "missing"],
    );
    assert_eq!(
        rows,
        [[
            "c",
            "/content/t/c",
            "javax.jcr.RepositoryException: java.lang.IllegalArgumentException: \
             Column not found: missing",
        ]]
    );
    // OAK-318: an unselected excerpt is made from the node (no full-text
    // condition to highlight).
    let excerpts = probed(
        "SELECT [p] FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') AND [n] = 10",
        &["rep:excerpt(.)"],
    );
    assert_eq!(excerpts.len(), 1);
    assert_eq!(excerpts[0][0], "<div><span>c Hello World</span></div>");
}
