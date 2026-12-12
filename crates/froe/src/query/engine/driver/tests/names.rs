//! Names as written: the tree and its text keep them, and each is put in
//! its Oak form only where Oak's node uses it (`normalizePropertyName`,
//! `normalizePath`), so an invalid one throws there — while preparing for
//! a restriction or an ordering, at a row for a column or a condition
//! read — or never.

use super::{request, run, run_with, s1};
use crate::query::ErrorPhase;
use crate::query::model::settings::Settings;

/// `{}title`, the expanded form of `title` (the empty namespace).
const EXPANDED: &str = "[{}title]";

/// An expanded name whose URI holds `/`: `normalizePropertyName` cuts it
/// there as a relative path (`PathUtils.getParentPath`), and the parent
/// `{http:` is no JCR path.
const CUT: &str = "[{http://www.jcp.org/jcr/1.0}primaryType]";

/// A name whose namespace the store does not know.
const UNKNOWN: &str = "[{urn:froe:none}x]";

const INVALID: &str = "Invalid path or namespace prefix: {urn:froe:none}x";

// An expanded name selects as its Oak form does, and the statement's text
// keeps it: `UnionQueryImpl.toString()` of a union whose right side fails
// to bind prints the left side as written (simplified, not normalised).
#[test]
fn an_expanded_name_reads_as_its_oak_form_and_prints_as_written() {
    let folders = run(&format!(
        "SELECT [jcr:path] FROM [nt:base] WHERE {EXPANDED} = 'Hello World'"
    ));
    assert_eq!(folders.paths(), ["/content/t/c"]);
    let union = run(&format!(
        "SELECT [jcr:path] FROM [nt:base] AS a WHERE a.{EXPANDED} = 'Hello World' \
         UNION SELECT b.[jcr:path] FROM [nt:base] AS b \
         INNER JOIN [nt:base] AS b ON ISCHILDNODE(b, b)"
    ));
    let error = union.error();
    assert_eq!(error.java_class, "java.text.ParseException");
    assert_eq!(
        error.message,
        "select [a].[jcr:path] as [jcr:path] from [nt:base] as [a] \
         where [a].[{}title] = 'Hello World' union select [b].[jcr:path] as [b.jcr:path] \
         from [nt:base] as [b] inner join [nt:base] as [b] on ischildnode([b], [b]): \
         Two selectors with the same name: b"
    );
}

// A name used only in a column throws at the first row that reads it,
// never when no row is read.
#[test]
fn an_invalid_column_name_throws_at_the_first_row() {
    let read = run(&format!(
        "SELECT [jcr:path], {UNKNOWN} FROM [nt:unstructured]"
    ));
    let error = read.error();
    assert_eq!(error.phase, ErrorPhase::WhileIterating);
    assert_eq!(error.message, INVALID);
    assert!(read.collected.columns.is_some());
    let unread = run(&format!(
        "SELECT [jcr:path], {UNKNOWN} FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/nowhere')"
    ));
    assert_eq!(unread.ok(), 0);
    let cut = run(&format!("SELECT [jcr:path], {CUT} FROM [nt:base]"));
    assert_eq!(cut.error().phase, ErrorPhase::WhileIterating);
    assert_eq!(cut.error().message, "Invalid path: {http://www.jcp.org/jcr");
}

// A restriction (`PropertyValueImpl.restrict`) and an ordering
// (`getOrderEntry`) normalise while the query is prepared: before rows.
#[test]
fn an_invalid_name_in_a_restriction_or_an_ordering_throws_before_the_rows() {
    for statement in [
        format!("SELECT [jcr:path] FROM [nt:unstructured] WHERE {UNKNOWN} = 1"),
        format!("SELECT [jcr:path] FROM [nt:unstructured] WHERE {UNKNOWN} IS NOT NULL"),
        format!("SELECT [jcr:path] FROM [nt:unstructured] ORDER BY {UNKNOWN}"),
        "SELECT [jcr:path] FROM [nt:unstructured] WHERE ISCHILDNODE([/{urn:froe:none}x])"
            .to_owned(),
    ] {
        let run = run_with(s1(), &request(&statement), &Settings::IMAGE);
        let error = run.error();
        assert_eq!(error.phase, ErrorPhase::BeforeRows, "{statement}");
        assert!(
            error.message.lossy().starts_with("Invalid path"),
            "{statement}: {error}"
        );
    }
}

// Under `NOT` nothing restricts: the name is read, and throws, only when a
// row is evaluated — never for a selector with no rows.
#[test]
fn an_invalid_name_under_not_throws_only_when_evaluated() {
    let evaluated = run(&format!(
        "SELECT [jcr:path] FROM [nt:unstructured] WHERE NOT {UNKNOWN} = 1"
    ));
    assert_eq!(evaluated.error().phase, ErrorPhase::WhileIterating);
    assert_eq!(evaluated.error().message, INVALID);
    let empty = run(&format!(
        "SELECT [jcr:path] FROM [nt:unstructured] \
         WHERE ISDESCENDANTNODE('/nowhere') AND NOT {UNKNOWN} = 1"
    ));
    assert_eq!(empty.ok(), 0);
}
