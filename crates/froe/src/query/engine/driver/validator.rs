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
//! **At start-up.** A pattern node without `comment` or `failQuery`, with
//! one of them multi-valued, or whose pattern does not compile, makes
//! `QueryValidator.init` throw while the repository starts
//! (`Oak.createNewContentRepository`, `Oak.java:791`), so the image would
//! not start at all. froe answers the statement with the exception `init`
//! throws. Probed in the image (`tests/fixtures/query-engine/`,
//! `validator-*`): a missing property's helpful `NullPointerException`
//! ([`MISSING_PROPERTY`]) escapes `Jcr.createRepository` unwrapped; a
//! multi-valued one throws the segment state's `IllegalStateException`
//! with a `null` message; a `failQuery` of another type converts as `getValue(BOOLEAN)`
//! does (`"TRUE"` is true, `"yes"` and `1` are false) and a `comment` of
//! any single type is read as a string.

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
/// `n.getProperty(name).getValue(type)` on a missing property (probed).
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
            // `n.getProperty("comment").getValue(Type.STRING)`, then
            // `n.getProperty("failQuery").getValue(Type.BOOLEAN)`.
            let missing = || QueryError::new(NULL_POINTER, MISSING_PROPERTY);
            let comment = entry
                .property("comment")
                .map_err(read)?
                .ok_or_else(missing)?;
            single(&stored_value(&comment)?, PropertyType::String)?;
            let fail_query = entry
                .property("failQuery")
                .map_err(read)?
                .ok_or_else(missing)?;
            let fail_query = single(&stored_value(&fail_query)?, PropertyType::Boolean)? == "true";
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
        // A stored string, exact as Rust text.
        Value::String(text) => text.into_lossy(),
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

    fn load_error(node: Node) -> String {
        let mut outcome = String::new();
        with_root(&validator_root(&[("k", node)]), |root| {
            outcome = match QueryValidator::load(root) {
                Ok(_) => "loads".to_owned(),
                Err(error) => error.to_string(),
            };
        });
        outcome
    }

    fn blacklists(node: Node) -> bool {
        let mut blacklisted = false;
        with_root(&validator_root(&[("k", node)]), |root| {
            blacklisted = QueryValidator::load(root)
                .expect("loads")
                .check_statement("x")
                .is_err();
        });
        blacklisted
    }

    // The start-up failures probed in the image over a segment store
    // (`tests/fixtures/query-engine/out/cases.tsv`, `validator-*`):
    // `comment` is read before `failQuery`, each as
    // `getProperty(name).getValue(type)`; an array's single read throws
    // with a `null` message, which `Throwable.toString` prints as the class
    // alone (the probe printed `getMessage()` as `null`).
    #[test]
    fn init_reads_comment_then_fail_query_as_oak_does() {
        let base = || Node::typed("nt:unstructured").string("pattern", "x");
        let npe = format!("java.lang.NullPointerException: {MISSING_PROPERTY}");
        assert_eq!(load_error(base().boolean("failQuery", true)), npe);
        assert_eq!(load_error(base().string("comment", "c")), npe);
        assert_eq!(load_error(base()), npe);
        assert_eq!(
            load_error(
                base()
                    .multiple("comment", PropertyType::String, &["a", "b"])
                    .boolean("failQuery", true)
            ),
            "java.lang.IllegalStateException"
        );
        assert_eq!(
            load_error(base().string("comment", "c").multiple(
                "failQuery",
                PropertyType::Boolean,
                &["true", "false"]
            )),
            "java.lang.IllegalStateException"
        );
        let typed = |fail_query: Node| fail_query.string("comment", "c");
        assert!(!blacklists(typed(base().string("failQuery", "yes"))));
        assert!(blacklists(typed(base().string("failQuery", "TRUE"))));
        assert!(!blacklists(typed(base().prop(
            "failQuery",
            PropertyType::Long,
            "1"
        ))));
        assert!(blacklists(
            base()
                .prop("comment", PropertyType::Long, "7")
                .boolean("failQuery", true)
        ));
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
        // A pattern nested past the regex parser's bound (100 groups) is
        // refused as the validator loads it, not compiled.
        let nested = format!("{}a{}", "(".repeat(101), ")".repeat(101));
        let root = validator_root(&[("n", pattern(&nested, true))]);
        with_root(&root, |root| {
            let error = QueryValidator::load(root)
                .err()
                .expect("refused, not loaded");
            assert_eq!(error.refusal, Some(STACK_DEPTH_RULE));
        });
    }
}
