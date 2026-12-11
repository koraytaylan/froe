//! SQL (JCR 1.0), QL §6: Oak reads it with the SQL-2 parser in its SQL-1
//! mode (`setSupportSQL1(true)`), whose branches sit inside the SQL-2
//! grammar; froe's parser carries them the same way
//! ([`super::Dialect::Sql1`]):
//!
//! - a name token continues over `:` (`nt:base`, `jcr:path`);
//! - a `"…"` token is an identifier, not a literal;
//! - `jcr:path` and `jcr:score` columns are added when not selected;
//! - `CONTAINS(., …)` searches the only selector;
//! - `'v' IN prop` is `prop = 'v'`;
//! - `LIKE … ESCAPE '\'` accepts only a backslash;
//! - `TIMESTAMP literal` is the literal converted to a date.
//!
//! This module holds the language's known answers: every statement of
//! Oak's `sql1.txt` and the vectors Oak's own parser produced for those
//! branches in the pinned image (`sql1-parse-vectors.txt`).

#[cfg(test)]
mod tests {
    use super::super::tests::{describe, exception_text, parse_in, records};

    /// Oak's `sql1.txt` (`oak-core` test resources, 1.90.0).
    const SQL1_TXT: &str = include_str!("../../../../tests/fixtures/query/sql1.txt");

    /// Oak's SQL-1 vectors (`Sql2ParseVectors.java`, modes `sql1` and
    /// `sql1nolit`, with a few `sql2` counterparts).
    const VECTORS: &str = include_str!("../../../../tests/fixtures/query/sql1-parse-vectors.txt");

    /// Every vector: Oak's statement text and flags, or Oak's exception
    /// text; none is refused or skipped.
    #[test]
    fn every_sql1_vector_parses_to_oak_s_text() {
        let vectors = records(VECTORS);
        assert_eq!(vectors.len(), 137);
        let mut failures = Vec::new();
        for vector in &vectors {
            let input = String::from_utf16_lossy(&vector.statement);
            let (outcome, flags) = match parse_in(&vector.mode, &vector.statement) {
                Ok(statement) => (statement.to_string(), Some(describe(&statement, &input))),
                Err(error) if error.refusal.is_some() => (format!("refused: {error}"), None),
                Err(error) => (exception_text(&error), None),
            };
            if outcome != vector.outcome || flags != vector.flags {
                failures.push(format!(
                    "{} {input:?}\n  oak:  {}\n  froe: {outcome}\n  oak:  {:?}\n  froe: {flags:?}",
                    vector.mode, vector.outcome, vector.flags
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} vectors differ:\n{}",
            failures.len(),
            vectors.len(),
            failures.join("\n")
        );
    }

    /// `sql1.txt`'s `sql1` statements, read as Oak's `ContinueLineReader`
    /// reads them (a line starting with a space continues the previous
    /// one).
    fn sql1_txt() -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for line in SQL1_TXT.lines() {
            match lines.last_mut() {
                Some(last) if line.starts_with(' ') && !last.trim().is_empty() => {
                    *last = format!("{}\n{line}", last.trim()).trim().to_owned();
                }
                _ => lines.push(line.to_owned()),
            }
        }
        lines
            .into_iter()
            .filter_map(|line| line.strip_prefix("sql1 ").map(str::to_owned))
            .collect()
    }

    /// Every statement of `sql1.txt` is a vector above, and parses: Oak's
    /// test expects each to run without error (and, on its empty
    /// repository, without rows).
    #[test]
    fn every_sql1_txt_statement_is_an_oak_vector() {
        let statements = sql1_txt();
        assert_eq!(statements.len(), 8);
        let vectors = records(VECTORS);
        for statement in &statements {
            let units: Vec<u16> = statement.encode_utf16().collect();
            let vector = vectors
                .iter()
                .find(|vector| vector.mode == "sql1" && vector.statement == units)
                .unwrap_or_else(|| panic!("{statement} is not a vector"));
            assert!(vector.flags.is_some(), "Oak rejects {statement}");
            let parsed = parse_in("sql1", &units).expect(statement);
            assert_eq!(parsed.to_string(), vector.outcome);
        }
    }
}
