//! QL §14 #24 and #26 end to end over S1: the error texts the JCR caller
//! prints, settled from `SQL2Parser` (1.90.0) where QL §5 shows the shape
//! but not the text, and the full-text expression errors raised when the
//! filter is built.

use crate::query::ErrorPhase;

use super::run;

/// The text the JCR caller prints for `statement`'s error, which Oak
/// raises before any row.
fn refused(statement: &str) -> String {
    let run = run(statement);
    let error = run.error();
    assert_eq!(error.phase, ErrorPhase::BeforeRows, "{statement}");
    assert_eq!(run.collected.rows, Vec::new());
    error.to_string()
}

fn parse_error(text: &str) -> String {
    format!("javax.jcr.query.InvalidQueryException: java.text.ParseException: Query: {text}")
}

// QL §14 #24, §5.1: `=>` is one token (`=` and `>` are both
// `CHAR_SPECIAL_2`), so `parseCondition` fails with every operator it
// tested since `name` was read, after the `(` and `.` of the identifier
// branch.
#[test]
fn an_unknown_operator_lists_the_expected_tokens() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] WHERE name =>'Hello'"),
        parse_error(
            "SELECT * FROM [nt:base] WHERE name =>(*)'Hello'; expected: (, ., =, <>, <, >, \
             <=, >=, LIKE, IN, IS, NOT"
        )
    );
}

// QL §14 #24, §5.1: at the end the marker lands before the last unit.
#[test]
fn a_truncated_statement_marks_its_last_unit() {
    assert_eq!(
        refused("select * fro"),
        parse_error("select * fr(*)o; expected: FROM")
    );
}

// QL §14 #24: `parseSelector` checks the type once the name (and the
// end token after it) is read.
#[test]
fn an_unknown_node_type_is_a_syntax_error() {
    assert_eq!(
        refused("SELECT * FROM [nt:nope]"),
        parse_error("SELECT * FROM [nt:nope(*)]; expected: unknown node type")
    );
}

// QL §14 #24, §4.9: `+` before a string, with the value's raw text.
#[test]
fn a_plus_before_a_string_is_an_illegal_operation() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] WHERE [x] = +'a'"),
        parse_error(
            "SELECT * FROM [nt:base] WHERE [x] = +'a(*)'; expected: Illegal operation: + a"
        )
    );
}

// QL §14 #24: `readLabel` refuses a tag outside `[a-zA-Z0-9_]*` after
// reading the `)` behind it.
#[test]
fn an_index_tag_outside_the_label_alphabet_is_refused() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] OPTION(INDEX TAG [a-b])"),
        parse_error(
            "SELECT * FROM [nt:base] OPTION(INDEX TAG [a-b](*)); expected: a-z, A-Z, 0-9, _"
        )
    );
}

// QL §14 #24, §4.10: `Traversal.valueOf` throws, unwrapped by the parser.
#[test]
fn an_unknown_traversal_option_is_an_enum_error() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] OPTION(TRAVERSAL MAYBE)"),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.MAYBE"
    );
}

// QL §14 #24: `CONTAINS(., …)` is SQL-1 only; the error follows the `,`
// read after the `.`.
#[test]
fn contains_of_dot_is_sql1_only() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] WHERE CONTAINS(., 'x')"),
        parse_error(
            "SELECT * FROM [nt:base] WHERE CONTAINS(.,(*)'x'); expected: selector name, \
             property name, or *"
        )
    );
}

// QL §14 #24, §5.1: `checkRunOver` marks the opening unit, before
// `parse` allocates the expected list.
#[test]
fn an_unterminated_literal_or_name_marks_its_opening() {
    assert_eq!(
        refused("SELECT * FROM [nt:base] WHERE [x] = 'abc"),
        parse_error("SELECT * FROM [nt:base] WHERE [x] = (*)'abc")
    );
    assert_eq!(
        refused("SELECT * FROM [abc"),
        parse_error("SELECT * FROM (*)[abc")
    );
}

// QL §14 #26, §8.1–§8.2: an unterminated phrase fails when the filter is
// built, wrapped as `Invalid expression` with the operand as written
// (`FullTextSearchImpl.getFullTextConstraint` prints the static operand,
// a literal in quotes). `'a OR'` is no error: the text
// is trimmed and `OR` separates only when a space follows it
// (`FullTextParser.parseOr`), so the final `OR` is a word and the query,
// answered without a full-text index, returns no rows (§8.6).
#[test]
fn full_text_syntax_errors_surface_at_execution() {
    let error = run("SELECT [jcr:path] FROM [nt:unstructured] WHERE CONTAINS(*, '\"abc')");
    let error = error.error();
    assert_eq!(error.phase, ErrorPhase::BeforeRows);
    assert_eq!(
        error.to_string(),
        "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
         Invalid expression: '\"abc'"
    );
    assert_eq!(
        error.cause.as_ref().map(|cause| cause.message.lossy()),
        Some("FullText expression: \"ab(*)c; expected: double quote")
    );
    let words = run("SELECT [jcr:path] FROM [nt:unstructured] WHERE CONTAINS(*, 'a OR')");
    assert_eq!(words.ok(), 0);
}
