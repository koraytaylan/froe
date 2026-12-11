//! The query validator (QL §13.3): the patterns stored under
//! `/oak:index/queryValidator`, which `QueryValidator.init` loads when the
//! repository starts, and `checkStatement`, which refuses a statement
//! that matches a `failQuery` pattern.
//!
//! Ports `oak-core` `query/QueryValidator.java` of Apache Jackrabbit Oak
//! 1.90.0 (read at the tag). The patterns are `java.util.regex` patterns,
//! matched by froe's clean-room [`crate::regex`] under its bounds: a
//! match whose outcome in Java depends on its thread stack is refused as
//! `R-query-stack-depth`.
//!
//! **Open (1318):** a pattern node without `comment` or `failQuery`, or
//! whose pattern does not compile, makes `QueryValidator.init` throw while
//! the repository starts (`Oak.createContentRepository`), so the image
//! would not start at all. froe answers the statement with the exception
//! `init` throws; the helpful-NPE text of a missing property is not
//! probed.

use crate::content::NodeState;
use crate::query::QueryError;
use crate::query::engine::selection::row::stored_value;
use crate::query::indexes::property::unreadable;
use crate::query::language::sql2::PARSE_EXCEPTION;
use crate::query::model::values::conversion::{NO_STORE, NULL_POINTER, Origin, ValueError};
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::regex::{Pattern, RegexError};

/// `IndexConstants.INDEX_DEFINITIONS_NAME`.
const INDEX_DEFINITIONS_NAME: &str = "oak:index";
/// `QueryValidator.QUERY_VALIDATOR`.
const QUERY_VALIDATOR: &str = "queryValidator";
/// The refusal of a match whose outcome in Java depends on its stack.
const STACK_DEPTH_RULE: &str = "R-query-stack-depth";
/// The helpful `NullPointerException` of
/// `n.getProperty(name).getValue(type)` on a missing property (unprobed).
const MISSING_PROPERTY: &str = "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyState.\
     getValue(org.apache.jackrabbit.oak.api.Type)\" because the return value of \
     \"org.apache.jackrabbit.oak.spi.state.NodeState.getProperty(String)\" is null";

/// One `ProblematicQueryPattern`.
struct Problematic {
    /// `pattern`, as `getJson` and the exception print it.
    pattern: String,
    /// `compiledPattern`.
    compiled: Pattern,
    /// `failQuery`.
    fail_query: bool,
}

/// The validator: its patterns in key order (`ConcurrentSkipListMap`).
pub(super) struct QueryValidator {
    patterns: Vec<(String, Problematic)>,
}

impl QueryValidator {
    /// `QueryValidator.init(store)` over the content root.
    ///
    /// # Errors
    ///
    /// What `init` throws (module docs, *Open*), or a store read error.
    pub(super) fn load(root: &NodeState<'_>) -> Result<Self, QueryError> {
        let mut validator = Self {
            patterns: Vec::new(),
        };
        let read = |error: crate::error::Error| unreadable(&error);
        let Some(definitions) = root.child_node(INDEX_DEFINITIONS_NAME).map_err(read)? else {
            return Ok(validator);
        };
        let Some(node) = definitions.child_node(QUERY_VALIDATOR).map_err(read)? else {
            return Ok(validator);
        };
        for (key, entry) in node.child_node_entries().map_err(read)? {
            let Some(pattern) = entry.property("pattern").map_err(read)? else {
                continue;
            };
            let pattern = stored_value(&pattern)?;
            let pattern = if pattern.is_array {
                let mut buffer = String::new();
                for value in &pattern.values {
                    if !buffer.is_empty() {
                        buffer.push_str(".*");
                    }
                    buffer.push_str(&quote(&element_string(&pattern, value)?));
                }
                buffer
            } else {
                single(&pattern, PropertyType::String)?
            };
            let comment = entry.property("comment").map_err(read)?;
            let fail_query = entry.property("failQuery").map_err(read)?;
            let (Some(_comment), Some(fail_query)) = (comment, fail_query) else {
                return Err(QueryError::new(NULL_POINTER, MISSING_PROPERTY));
            };
            let fail_query = match single(&stored_value(&fail_query)?, PropertyType::Boolean) {
                Ok(text) => text == "true",
                Err(error) => return Err(error),
            };
            validator.set_pattern(key, pattern, fail_query)?;
        }
        Ok(validator)
    }

    /// `setPattern(key, pattern, comment, failQuery)`: an empty pattern
    /// removes the key.
    fn set_pattern(
        &mut self,
        key: String,
        pattern: String,
        fail_query: bool,
    ) -> Result<(), QueryError> {
        let position = self
            .patterns
            .binary_search_by(|(known, _)| known.encode_utf16().cmp(key.encode_utf16()));
        if pattern.is_empty() {
            if let Ok(at) = position {
                self.patterns.remove(at);
            }
            return Ok(());
        }
        let compiled = Pattern::compile(&pattern).map_err(|error| regex_error(&error))?;
        let entry = Problematic {
            pattern,
            compiled,
            fail_query,
        };
        match position {
            Ok(at) => self.patterns[at] = (key, entry),
            Err(at) => self.patterns.insert(at, (key, entry)),
        }
        Ok(())
    }

    /// `checkStatement(statement)`: each pattern in key order, matched
    /// against the whole statement; a matching `failQuery` one throws.
    ///
    /// # Errors
    ///
    /// `ParseException("Query is blacklisted: statement=… pattern=…")`, or
    /// a refusal where the match is too complex to answer.
    pub(super) fn check_statement(&self, statement: &str) -> Result<(), QueryError> {
        for (_, pattern) in &self.patterns {
            let matches = pattern
                .compiled
                .matches(statement)
                .map_err(|error| regex_error(&error))?;
            if matches && pattern.fail_query {
                return Err(QueryError::new(
                    PARSE_EXCEPTION,
                    format!(
                        "Query is blacklisted: statement={statement} pattern={}",
                        pattern.pattern
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// A regular expression's failure: froe's bound as the stack-depth
/// refusal, Java's own exception otherwise.
fn regex_error(error: &RegexError) -> QueryError {
    match error {
        RegexError::TooComplex(_) => QueryError::refused(STACK_DEPTH_RULE, error.to_string()),
        RegexError::Syntax(_) => {
            QueryError::new("java.util.regex.PatternSyntaxException", error.to_string())
        }
        RegexError::IndexOutOfBounds(read) => QueryError::new(
            "java.lang.StringIndexOutOfBoundsException",
            read.string_message(),
        ),
        RegexError::Exception(exception) => {
            QueryError::new(exception.class_name(), exception.message())
        }
    }
}

/// `getValue(type)` of a single stored value, as text.
fn single(value: &PropertyValue, target: PropertyType) -> Result<String, QueryError> {
    let converted = value
        .value_as(target, Origin::Segment, NO_STORE)
        .map_err(ValueError::into_query_error)?;
    Ok(match converted {
        Value::String(text) => text,
        Value::Boolean(flag) => flag.to_string(),
        other => format!("{other:?}"),
    })
}

/// `getValue(Type.STRING, i)` of one element of an array.
fn element_string(array: &PropertyValue, value: &Value) -> Result<String, QueryError> {
    let element = PropertyValue::single(array.property_type, value.clone());
    single(&element, PropertyType::String)
}

/// `Pattern.quote(text)`: `\Q…\E`, each `\E` inside closed and reopened.
fn quote(text: &str) -> String {
    if !text.contains("\\E") {
        return format!("\\Q{text}\\E");
    }
    let mut out = String::from("\\Q");
    let mut rest = text;
    while let Some(at) = rest.find("\\E") {
        out.push_str(&rest[..at]);
        out.push_str("\\E\\\\E\\Q");
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out.push_str("\\E");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::indexes::property::test_support::with_root;
    use crate::writer::content_edit::fixture::Node;

    fn validator_root(patterns: &[(&str, Node)]) -> Node {
        let mut validator = Node::typed("nt:unstructured");
        for (key, node) in patterns {
            validator = validator.child(key, node.clone());
        }
        Node::typed("rep:root").child(
            "oak:index",
            Node::typed("nt:unstructured").child("queryValidator", validator),
        )
    }

    fn pattern(pattern: &str, fail: bool) -> Node {
        Node::typed("nt:unstructured")
            .string("pattern", pattern)
            .string("comment", "c")
            .boolean("failQuery", fail)
    }

    // QL §13.3: a failQuery pattern that matches the whole statement
    // throws Oak's ParseException; one that does not, or that only logs,
    // lets the statement through.
    #[test]
    fn a_failing_pattern_blacklists_the_statement() {
        let root = validator_root(&[
            ("a", pattern("select .* from \\[nt:base\\]", true)),
            ("b", pattern(".*", false)),
        ]);
        with_root(&root, |root| {
            let validator = QueryValidator::load(root).expect("loads");
            let error = validator
                .check_statement("select * from [nt:base]")
                .expect_err("blacklisted");
            assert_eq!(
                error.to_string(),
                "javax.jcr.query.InvalidQueryException: java.text.ParseException: \
                 Query is blacklisted: statement=select * from [nt:base] \
                 pattern=select .* from \\[nt:base\\]"
            );
            validator
                .check_statement("select * from [nt:file]")
                .expect("not blacklisted");
        });
    }

    // `Pattern.quote` of each array element, joined with `.*`.
    #[test]
    fn an_array_pattern_quotes_its_parts() {
        assert_eq!(quote("a.b"), "\\Qa.b\\E");
        assert_eq!(quote("x\\Ey"), "\\Qx\\E\\\\E\\Qy\\E");
        let root = validator_root(&[(
            "k",
            Node::typed("nt:unstructured")
                .multiple("pattern", PropertyType::String, &["[nt:", "] where"])
                .string("comment", "c")
                .boolean("failQuery", true),
        )]);
        with_root(&root, |root| {
            let validator = QueryValidator::load(root).expect("loads");
            assert!(validator.check_statement("[nt:base] where").is_err());
            assert!(validator.check_statement("[nt:base] where a=1").is_ok());
        });
    }

    // QL §13.3, §13.5: a pattern whose match in Java depends on its stack
    // is refused by name, not answered.
    #[test]
    fn a_runaway_pattern_is_bounded() {
        let root = validator_root(&[("r", pattern("(a|b)*c", true))]);
        with_root(&root, |root| {
            let validator = QueryValidator::load(root).expect("loads");
            let statement = "ab".repeat(200_000);
            let error = validator
                .check_statement(&statement)
                .expect_err("refused, not answered");
            assert_eq!(error.refusal, Some(STACK_DEPTH_RULE));
        });
    }
}
