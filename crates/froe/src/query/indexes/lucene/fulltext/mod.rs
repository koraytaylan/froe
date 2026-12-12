//! The Lucene query of a full-text constraint (`getFullTextQuery`): the
//! outer tree over Oak's expression, the field names, and each term's
//! query from Lucene's standard parser.
//!
//! QI §4.3–§4.5.4 specify it, ported from Oak 1.90.0's `oak-lucene`
//! `LucenePropertyIndex` (`getFullTextQuery` and its `FullTextVisitor`,
//! `visitTerm`, `getLuceneFieldName`, `tokenToQuery`) and `oak-search`
//! `FulltextIndex` (`rewriteQueryText`, `isNodePath`), Apache-2.0, read at
//! the `jackrabbit-oak-1.90.0` tag. Task 1356
//! `build-full-text-lucene-queries` of plan 0013 fills it:
//!
//! * here — [`full_text_query`], the outer tree (QI §4.3), and
//!   [`request_full_text`], which builds `RequestInput.full_text` for
//!   [`lucene_request`](super::request::lucene_request) before it is
//!   called, as Oak builds the full-text query first;
//! * [`field_names`] — `getLuceneFieldName` (QI §4.4);
//! * [`token_to_query`] — both `tokenToQuery` overloads and
//!   `rewriteQueryText` (QI §4.5.1–§4.5.4).
//!
//! The vacuous match-all wrap and the combination with the non-full-text
//! clauses are `performAdditionalWraps`, task 1355's
//! [`perform_additional_wraps`](super::request::perform_additional_wraps),
//! which [`lucene_request`](super::request::lucene_request) runs over the
//! list this query heads.
//!
//! **What it reads of the plan.** Oak reads the planner's `PlanResult` and
//! its `IndexingRule`; the planner (task 1354) implements
//! [`FullTextPlan`] for its result, as it implements
//! [`RequestPlan`](super::request::RequestPlan).
//!
//! **Where errors land.** Oak's `loadDocs` catches what this throws and
//! answers no rows; EXPLAIN propagates it (QI §4.5.2). That choice is the
//! cursor's (task 1357); here every failure is an `Err`.

#![allow(dead_code, reason = "the planner (1354) and the cursor (1357) call it")]

pub(crate) mod field_names;
pub(crate) mod token_to_query;

use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::search::api::{Occur, Query};
use crate::java_number::{NumberFormatError, parse_float};
use crate::java_text::JavaText;
use crate::query::QueryError;
use crate::query::language::fulltext::vector_query_text;
use crate::query::model::ast::FullTextExpression;
use crate::query::model::index_api::IndexPlan;
use crate::query::model::settings::Settings;

/// `org.apache.lucene.search.BooleanQuery$TooManyClauses`.
const TOO_MANY_CLAUSES: &str = "org.apache.lucene.search.BooleanQuery$TooManyClauses";

/// One `PropertyDefinition` of the rule's `getNodeScopeAnalyzedProps()`:
/// a property with `nodeScopeIndex`, `analyzed` and no regular expression
/// (QI §4.5.1).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NodeScopeProperty {
    /// `pd.name`: the property's name, relative path included.
    pub(crate) name: String,
    /// `pd.boost`: the definition's `boost`, default `1.0f`.
    pub(crate) boost: f32,
}

/// What `getFullTextQuery` reads of the plan's `PlanResult`, its
/// `IndexDefinition` and its `IndexingRule` (QI §4.4, §4.5.1).
pub(crate) trait FullTextPlan {
    /// `pr.isPathTransformed()`: a relative-property plan (QI §3.6.2).
    fn is_path_transformed(&self) -> bool;
    /// `pr.indexingRule.getNodeScopeAnalyzedProps()`, in rule order.
    fn node_scope_analyzed_properties(&self) -> &[NodeScopeProperty];
    /// `pr.indexDefinition.isDynamicBoostLiteEnabled()`.
    fn dynamic_boost_lite(&self) -> bool;
}

/// `RequestInput.full_text` (QI §3.5 step 1): `getFullTextQuery(plan,
/// ft, analyzer, augmentor)` when the plan's filter has a full-text
/// constraint, else `None`.
///
/// `analyzer` is the definition's `getAnalyzer()` (QI §4.5.3), with its
/// `maxFieldLength` cap.
///
/// # Errors
///
/// [`full_text_query`]'s.
pub(crate) fn request_full_text(
    plan: &IndexPlan,
    full_text_plan: &dyn FullTextPlan,
    analyzer: &Analyzer,
    settings: &Settings,
) -> Result<Option<Query>, QueryError> {
    plan.filter
        .full_text_constraint
        .as_ref()
        .map(|expression| full_text_query(expression, full_text_plan, analyzer, settings))
        .transpose()
}

/// `getFullTextQuery(plan, ft, analyzer, augmentor)` (QI §4.3): the
/// expression visited without automatic descent.
///
/// * A `CONTAINS` is `visitTerm(property, rawText, null, isNot)`: the
///   whole raw string goes to Lucene's parser.
/// * A term (unreachable from `SQL-2` and `XPath`, every term reaching the
///   index inside a `CONTAINS`) is `visitTerm(property, text, boost,
///   not)`.
/// * An `OR` is a `BooleanQuery` of each child's query as `SHOULD`, in
///   order.
/// * An `AND` is a `BooleanQuery` of each child's query as `MUST`, except
///   that a child `BooleanQuery` of exactly one `MUST_NOT` clause adds
///   that clause itself.
///
/// # Errors
///
/// What Oak throws while building it: the parser's exceptions and
/// refusals ([`token_to_query::parse_error`]), `TooManyClauses` from a
/// `BooleanQuery` past the image's 1024 clauses, the inference prefix's
/// `StringIndexOutOfBoundsException`, and an unparsable boost's
/// `NumberFormatException`.
pub(crate) fn full_text_query(
    expression: &FullTextExpression,
    plan: &dyn FullTextPlan,
    analyzer: &Analyzer,
    settings: &Settings,
) -> Result<Query, QueryError> {
    match expression {
        FullTextExpression::Contains {
            property, raw_text, ..
        } => visit_term(
            property.as_ref(),
            raw_text,
            None,
            expression.is_not(),
            plan,
            analyzer,
            settings,
        ),
        FullTextExpression::Term {
            property,
            text,
            not,
            boost,
            ..
        } => visit_term(
            property.as_ref(),
            text,
            boost.as_deref(),
            *not,
            plan,
            analyzer,
            settings,
        ),
        FullTextExpression::Or(list) => {
            let mut clauses = Vec::new();
            for child in list {
                let query = full_text_query(child, plan, analyzer, settings)?;
                token_to_query::add_clause(&mut clauses, query, Occur::Should, settings)?;
            }
            Ok(boolean(clauses))
        }
        FullTextExpression::And(list) => {
            let mut clauses = Vec::new();
            for child in list {
                let (query, occur) = match full_text_query(child, plan, analyzer, settings)? {
                    Query::Boolean { mut clauses, .. }
                        if clauses.len() == 1 && clauses[0].1 == Occur::MustNot =>
                    {
                        clauses.remove(0)
                    }
                    query => (query, Occur::Must),
                };
                token_to_query::add_clause(&mut clauses, query, occur, settings)?;
            }
            Ok(boolean(clauses))
        }
    }
}

/// `visitTerm(propertyName, text, boost, not)` (QI §4.3): the field
/// (QI §4.4); for every property, the text with its inference prefix
/// stripped again (`VectorQuery.getQueryText`, which trims); the query of
/// `tokenToQuery`; the boost, parsed as Java parses a float; and a
/// negated term wrapped as the one `MUST_NOT` clause of a new
/// `BooleanQuery`.
///
/// The property and the text are Java strings and reach the field and the
/// parser exactly.
fn visit_term(
    property: Option<&JavaText>,
    text: &JavaText,
    boost: Option<&str>,
    not: bool,
    plan: &dyn FullTextPlan,
    analyzer: &Analyzer,
    settings: &Settings,
) -> Result<Query, QueryError> {
    let field = field_names::lucene_field_name(property, plan.is_path_transformed());
    let stripped;
    let text = if property.is_none() {
        stripped = vector_query_text(text, settings)?;
        &stripped
    } else {
        text
    };
    let mut query =
        token_to_query::token_to_query_for_plan(&text.units(), &field, plan, analyzer, settings)?;
    if let Some(boost) = boost {
        let boost = parse_float(boost).map_err(|error| number_format(&error))?;
        set_boost(&mut query, boost);
    }
    if not {
        let mut clauses = Vec::new();
        token_to_query::add_clause(&mut clauses, query, Occur::MustNot, settings)?;
        return Ok(boolean(clauses));
    }
    Ok(query)
}

/// `Float.parseFloat`'s `NumberFormatException` as Oak lets it escape.
fn number_format(error: &NumberFormatError) -> QueryError {
    QueryError::java(
        NumberFormatError::CLASS_NAME,
        error
            .message_units()
            .map(crate::query::model::values::JavaText::from_units),
    )
}

/// `new BooleanQuery()` with `clauses`: coordination on, no minimum,
/// boost 1.
fn boolean(clauses: Vec<(Query, Occur)>) -> Query {
    super::request::boolean(clauses)
}

/// `BooleanQuery.TooManyClauses`: `maxClauseCount is set to <limit>`.
fn too_many_clauses(settings: &Settings) -> QueryError {
    QueryError::new(
        TOO_MANY_CLAUSES,
        format!("maxClauseCount is set to {}", settings.boolean_clause_limit),
    )
}

/// `Query.setBoost(value)`.
fn set_boost(query: &mut Query, value: f32) {
    match query {
        Query::Term { boost, .. }
        | Query::Boolean { boost, .. }
        | Query::Phrase { boost, .. }
        | Query::MultiPhrase { boost, .. }
        | Query::Prefix { boost, .. }
        | Query::Wildcard { boost, .. }
        | Query::TermRange { boost, .. }
        | Query::NumericRange { boost, .. }
        | Query::Fuzzy { boost, .. }
        | Query::Regexp { boost, .. }
        | Query::MatchAll { boost }
        | Query::ConstantScore { boost, .. }
        | Query::MoreLikeThis { boost, .. } => *boost = value,
        // Only the classic parser builds one; the standard parser, the
        // only source of the queries boosted here, never does.
        Query::Null => {}
    }
}

#[cfg(test)]
mod tests {
    //! The `luceneQuery:` texts of QI §8.3 #1–#16 over that section's
    //! index: an `nt:unstructured` rule whose node-scope analyzed
    //! properties are `text` (boost 1) then `title` (boost 2), with Oak's
    //! analyzer. Each text is the final request's, `getFullTextQuery`
    //! through task 1355's `getLuceneRequest`; the inner query of every
    //! parse is one of task 1350's image vectors
    //! (`tests/fixtures/lucene-standard-query-parser/vectors.tsv`).

    use std::fmt::Write as _;

    use super::{FullTextPlan, NodeScopeProperty, full_text_query, request_full_text};
    use crate::index::lucene::analysis::custom::{AnalyzerNode, PropertyValue, create_instance};
    use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
    use crate::index::lucene::search::api::{LeafReaderView, Query};
    use crate::index::lucene::search::text::query_text::query_to_string;
    use crate::query::QueryError;
    use crate::query::indexes::lucene::request::{
        FunctionQuery, RequestInput, RequestPlan, RequestProperty, lucene_request,
    };
    use crate::query::indexes::property::test_support::filter;
    use crate::query::language::fulltext::full_text_constraint_str as full_text_constraint;
    use crate::query::model::ast::FullTextExpression;
    use crate::query::model::filter::PathRestriction;
    use crate::query::model::index_api::IndexPlan;
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;

    /// The planner's result for one rule.
    struct Plan {
        properties: Vec<NodeScopeProperty>,
        dynamic_boost_lite: bool,
        transformed: bool,
        /// `jcr:primaryType` has `propertyIndex`, and the filter is on
        /// `my:type`.
        primary_type_indexed: bool,
    }

    impl Plan {
        /// QI §8.3's rule: `text`, then `title` boosted 2.
        fn fixture() -> Self {
            Self {
                properties: vec![
                    NodeScopeProperty {
                        name: "text".to_owned(),
                        boost: 1.0,
                    },
                    NodeScopeProperty {
                        name: "title".to_owned(),
                        boost: 2.0,
                    },
                ],
                ..Self::bare()
            }
        }

        /// A rule with no node-scope analyzed property.
        fn bare() -> Self {
            Self {
                properties: Vec::new(),
                dynamic_boost_lite: false,
                transformed: false,
                primary_type_indexed: false,
            }
        }
    }

    impl FullTextPlan for Plan {
        fn is_path_transformed(&self) -> bool {
            self.transformed
        }
        fn node_scope_analyzed_properties(&self) -> &[NodeScopeProperty] {
            &self.properties
        }
        fn dynamic_boost_lite(&self) -> bool {
            self.dynamic_boost_lite
        }
    }

    impl RequestPlan for Plan {
        fn evaluate_non_full_text_constraints(&self) -> bool {
            true
        }
        fn evaluate_node_type_restriction(&self) -> bool {
            false
        }
        fn evaluate_node_name_restriction(&self) -> bool {
            false
        }
        fn evaluate_path_restrictions(&self) -> bool {
            false
        }
        fn primary_type_indexed(&self) -> bool {
            self.primary_type_indexed
        }
        fn mixin_types_indexed(&self) -> bool {
            false
        }
        fn is_path_transformed(&self) -> bool {
            self.transformed
        }
        fn parent_path_segment(&self) -> &'static str {
            ""
        }
        fn parent_depth(&self) -> i32 {
            0
        }
        fn property_definition(&self, _: &str) -> Option<&RequestProperty> {
            None
        }
        fn property_name<'name>(&'name self, restriction_name: &'name str) -> &'name str {
            restriction_name
        }
        fn ordered_properties(&self) -> &[RequestProperty] {
            &[]
        }
        fn function_name(&self) -> Option<&str> {
            None
        }
    }

    /// No native function.
    struct NoFunction;

    impl FunctionQuery for NoFunction {
        fn function_query(
            &self,
            _: &IndexPlan,
            _: Option<&[&dyn LeafReaderView]>,
        ) -> Result<Option<Query>, QueryError> {
            Ok(None)
        }
    }

    /// `CONTAINS(<property>, '<raw>')` as the filter carries it.
    fn contains(property: Option<&str>, raw: &str) -> FullTextExpression {
        full_text_constraint(property, raw, &format!("'{raw}'"), &Settings::IMAGE)
            .expect("Oak's parser accepts it")
    }

    /// The EXPLAIN `luceneQuery:` text of `expression` under `plan`:
    /// `getFullTextQuery`, then `getLuceneRequest` with no reader.
    fn explained_with(
        expression: FullTextExpression,
        plan: &Plan,
        analyzer: &Analyzer,
    ) -> Result<String, QueryError> {
        let mut filter = filter(PathRestriction::NoRestriction, "/");
        if plan.primary_type_indexed {
            filter.matches_all_types = false;
            filter.primary_types.insert("my:type".to_owned());
        }
        filter.full_text_constraint = Some(expression);
        let index_plan = IndexPlan::new("/oak:index/ftTest".to_owned(), filter);
        let full_text = request_full_text(&index_plan, plan, analyzer, &Settings::IMAGE)?;
        let query = lucene_request(RequestInput {
            plan: &index_plan,
            plan_result: plan,
            full_text,
            function: &NoFunction,
            reader: None,
            binaries: NO_STORE,
            clause_limit: Settings::IMAGE.boolean_clause_limit,
        })?;
        Ok(query_to_string(&query))
    }

    /// [`explained_with`] Oak's analyzer.
    fn explained(expression: FullTextExpression, plan: &Plan) -> String {
        explained_with(expression, plan, &oak_analyzer()).expect("a query")
    }

    /// The default `OakAnalyzer` with the default `maxFieldLength`.
    fn oak_analyzer() -> Analyzer {
        Analyzer::new(AnalyzerSettings::default())
    }

    /// `analyzers/default` with the whitespace tokenizer and no filter.
    fn whitespace_analyzer() -> Analyzer {
        let node = AnalyzerNode {
            properties: Vec::new(),
            children: vec![(
                "tokenizer".to_owned(),
                AnalyzerNode {
                    properties: vec![(
                        "name".to_owned(),
                        PropertyValue::String("Whitespace".to_owned()),
                    )],
                    children: Vec::new(),
                },
            )],
        };
        let custom = create_instance(&node).expect("a whitespace analyzer");
        Analyzer::new(AnalyzerSettings::default()).with_custom_default(custom)
    }

    /// The `:fulltext` expansion of one parsed form per field `F`:
    /// `full:text`'s, `full:title`'s boosted 2 and `:fulltext`'s, as
    /// `SHOULD` clauses; a `boolean` form is parenthesised as a clause.
    fn expanded(form: &str, boolean: bool) -> String {
        let field = |name: &str| form.replace("F:", &format!("{name}:"));
        if boolean {
            format!(
                "({}) (({})^2.0) ({})",
                field("full:text"),
                field("full:title"),
                field(":fulltext")
            )
        } else {
            format!(
                "{} {}^2.0 {}",
                field("full:text"),
                field("full:title"),
                field(":fulltext")
            )
        }
    }

    #[test]
    fn a_conjunction_expands_over_the_node_scope_properties() {
        // #1.
        assert_eq!(
            explained(contains(None, "hello world"), &Plan::fixture()),
            "(+full:text:hello +full:text:world) ((+full:title:hello +full:title:world)^2.0) \
             (+:fulltext:hello +:fulltext:world)"
        );
        assert_eq!(
            explained(contains(None, "hello world"), &Plan::bare()),
            "+:fulltext:hello +:fulltext:world"
        );
    }

    #[test]
    fn phrases_disjunctions_and_flattening_are_lucene_s() {
        // #2, #3, #4, #5.
        let cases = [
            (r#""hello world""#, r#"F:"hello world""#, false),
            ("hello OR world", "F:hello F:world", true),
            ("a b OR c", "+F:a F:b F:c", true),
            ("a AND b", "+F:a +F:and +F:b", true),
        ];
        for (text, form, boolean) in cases {
            assert_eq!(
                explained(contains(None, text), &Plan::fixture()),
                expanded(form, boolean),
                "{text}"
            );
        }
    }

    #[test]
    fn negations_wrap_once_and_gain_the_match_all() {
        // #6.
        let hello = expanded("F:hello", false);
        assert_eq!(
            explained(contains(None, "-hello"), &Plan::fixture()),
            format!("-({hello}) *:*")
        );
        // `not contains(*, 'hello')`: `NotFullTextSearchImpl.getRawText`.
        assert_eq!(
            explained(contains(None, "-hello"), &Plan::bare()),
            "-:fulltext:hello *:*"
        );
        assert_eq!(
            explained(contains(None, "-hello world"), &Plan::fixture()),
            expanded("-F:hello +F:world", true)
        );
        assert_eq!(
            explained(contains(None, "-hello world"), &Plan::bare()),
            "-:fulltext:hello +:fulltext:world"
        );
        // `not contains(*, 'a OR b')`: raw `-a OR -b`, not negated as a
        // whole.
        assert_eq!(
            explained(contains(None, "-a OR -b"), &Plan::fixture()),
            expanded("-F:a -F:b", true)
        );
        // QI §4.8 #11: `contains(a, 'x') and not contains(b, 'y')`.
        let and =
            FullTextExpression::And(vec![contains(Some("a"), "x"), contains(Some("b"), "-y")]);
        assert_eq!(explained(and, &Plan::fixture()), "+full:a:x -full:b:y");
    }

    #[test]
    fn multi_term_texts_are_not_analyzed() {
        // #7.
        assert_eq!(
            explained(contains(Some("title"), "Foo*"), &Plan::fixture()),
            "full:title:foo*"
        );
        let cases = [("*oo", "F:*oo"), ("f?o", "F:f?o"), ("foo~", "F:foo~2")];
        for (text, form) in cases {
            assert_eq!(
                explained(contains(None, text), &Plan::fixture()),
                expanded(form, false),
                "{text}"
            );
        }
    }

    #[test]
    fn operators_are_escaped_and_words_split() {
        // #8.
        for text in ["a:b", "foo-bar", "x/y", "x=y"] {
            let (first, second) = text.split_at(text.find([':', '-', '/', '=']).expect("one"));
            assert_eq!(
                explained(contains(None, text), &Plan::fixture()),
                expanded(&format!("+F:{first} +F:{}", &second[1..]), true),
                "{text}"
            );
        }
    }

    #[test]
    fn a_boost_in_the_text_survives_inside_the_expansion() {
        // #9.
        assert_eq!(
            explained(contains(None, "foo^2 bar"), &Plan::fixture()),
            expanded("+F:foo^2.0 +F:bar", true)
        );
        // A single term's boost is replaced by the property's.
        assert_eq!(
            explained(contains(None, "foo^3"), &Plan::fixture()),
            "full:text:foo full:title:foo^2.0 :fulltext:foo^3.0"
        );
    }

    #[test]
    fn oak_s_parser_rejects_a_phrase_slop() {
        // #10: before any index is asked.
        let error = full_text_constraint(None, r#""a b"~2"#, "'x'", &Settings::IMAGE)
            .expect_err("Oak's parser refuses it");
        assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
    }

    #[test]
    fn a_lucene_syntax_error_is_the_wrapped_runtime_exception() {
        // #11: EXPLAIN propagates it (the cursor answers no rows).
        let error = explained_with(contains(None, "a OR"), &Plan::fixture(), &oak_analyzer())
            .expect_err("Lucene's parser refuses it");
        assert_eq!(error.java_class, "java.lang.RuntimeException");
        assert_eq!(
            error.message,
            "INVALID_SYNTAX_CANNOT_PARSE: Syntax Error, cannot parse a OR:  "
        );
        assert_eq!(
            error
                .cause
                .as_deref()
                .map(|cause| cause.java_class.as_str()),
            Some("org.apache.lucene.queryparser.flexible.standard.parser.ParseException")
        );
    }

    #[test]
    fn a_token_less_text_matches_all_only_alone() {
        // #12 (a): the empty query, alone, gains the match-all.
        assert_eq!(explained(contains(None, "..."), &Plan::bare()), "*:*");
        // (b): inside the expansion it is a `SHOULD` of empty queries.
        let query = full_text_query(
            &contains(None, "..."),
            &Plan::fixture(),
            &oak_analyzer(),
            &Settings::IMAGE,
        )
        .expect("a query");
        let Query::Boolean { clauses, .. } = &query else {
            panic!("a boolean: {query:?}");
        };
        let boosts: Vec<f32> = clauses
            .iter()
            .map(|(clause, _)| match clause {
                Query::Boolean { clauses, boost, .. } if clauses.is_empty() => *boost,
                other => panic!("an empty boolean: {other:?}"),
            })
            .collect();
        assert_eq!(boosts, [1.0, 2.0, 1.0]);
        assert_eq!(
            explained(contains(None, "..."), &Plan::fixture()),
            query_to_string(&query)
        );
        // Beside another clause, it is a `MUST` that matches nothing.
        let mut typed = Plan::bare();
        typed.primary_type_indexed = true;
        assert_eq!(
            explained(contains(None, "..."), &typed),
            "+() +(jcr:primaryType:my:type)"
        );
    }

    #[test]
    fn ranges_are_parsed_on_their_own_field() {
        // #13.
        assert_eq!(
            explained(contains(None, "[a TO c]"), &Plan::fixture()),
            expanded("F:[a TO c]", false)
        );
        assert_eq!(
            explained(contains(None, "x<5"), &Plan::fixture()),
            "x:[* TO 5} x:[* TO 5}^2.0 x:[* TO 5}"
        );
    }

    #[test]
    fn the_keyword_rewrite_reaches_an_analyzer_that_keeps_case() {
        // #14.
        let text = explained_with(
            contains(None, "ANDROID"),
            &Plan::bare(),
            &whitespace_analyzer(),
        )
        .expect("a query");
        assert_eq!(text, ":fulltext:andROID");
        assert_eq!(
            explained(contains(None, "ANDROID"), &Plan::bare()),
            ":fulltext:android"
        );
    }

    #[test]
    fn a_node_path_is_its_aggregate_or_the_transformed_full_text() {
        // #15: XPath `jcr:contains(jcr:content, 'x')`.
        assert_eq!(
            explained(contains(Some("jcr:content/*"), "x"), &Plan::fixture()),
            "fullnode:jcr:content:x"
        );
        let mut transformed = Plan::fixture();
        transformed.transformed = true;
        assert_eq!(
            explained(contains(Some("jcr:content/*"), "x"), &transformed),
            "full:text:x full:title:x^2.0 :fulltext:x"
        );
        assert_eq!(
            explained(contains(Some("jcr:content/title"), "x"), &transformed),
            "full:title:x"
        );
    }

    #[test]
    fn the_inference_prefix_is_stripped_for_every_property_only() {
        // #16.
        let raw = r#"?{"inferenceModelConfig":"m"}?hello"#;
        assert_eq!(
            explained(contains(None, raw), &Plan::bare()),
            ":fulltext:hello"
        );
        // A named property keeps it, and Lucene's parser rejects the `{`.
        let error = explained_with(contains(Some("title"), raw), &Plan::bare(), &oak_analyzer())
            .expect_err("a syntax error");
        assert_eq!(
            error.message,
            r#"INVALID_SYNTAX_CANNOT_PARSE: Syntax Error, cannot parse ?{"inferenceModelConfig"\:"m"}?hello:  "#
        );
    }

    #[test]
    fn dynamic_boost_lite_adds_the_tags_query() {
        // QI §4.8 #10.
        let mut plan = Plan::bare();
        plan.dynamic_boost_lite = true;
        assert_eq!(
            explained(contains(None, "hello"), &plan),
            ":fulltext:hello simtags:hello^1.0E-4"
        );
        // Not for a named property.
        assert_eq!(
            explained(contains(Some("title"), "hello"), &plan),
            "full:title:hello"
        );
    }

    #[test]
    fn or_and_and_follow_the_outer_tree() {
        // QI §4.3: `OR` children `SHOULD`; an `AND` child that is one
        // `MUST_NOT` clause is added itself.
        let or = FullTextExpression::Or(vec![contains(Some("a"), "x"), contains(Some("b"), "-y")]);
        assert_eq!(explained(or, &Plan::bare()), "full:a:x (-full:b:y)");
        let and =
            FullTextExpression::And(vec![contains(Some("a"), "-x"), contains(Some("b"), "-y")]);
        assert_eq!(explained(and, &Plan::bare()), "-full:a:x -full:b:y *:*");
    }

    #[test]
    fn a_boolean_past_the_clause_limit_throws_too_many_clauses() {
        let list: Vec<FullTextExpression> = (0..=1024)
            .map(|index| contains(Some("a"), &format!("x{index}")))
            .collect();
        let error = full_text_query(
            &FullTextExpression::Or(list),
            &Plan::bare(),
            &oak_analyzer(),
            &Settings::IMAGE,
        )
        .expect_err("1025 clauses");
        assert_eq!(
            error.java_class,
            "org.apache.lucene.search.BooleanQuery$TooManyClauses"
        );
        assert_eq!(error.message, "maxClauseCount is set to 1024");
    }

    #[test]
    fn the_escaper_s_out_of_bounds_cut_escapes_unwrapped() {
        // QI §4.5.2: the too-many-clauses message quotes a term that
        // lower-casing lengthens, which only an analyzer that keeps case
        // leaves in the tree.
        let mut text = "a\u{130}\u{130}\\\"b".to_owned();
        for index in 0..1024 {
            let _ = write!(text, " x{index}");
        }
        let error = explained_with(
            contains(Some("p"), &text),
            &Plan::bare(),
            &whitespace_analyzer(),
        )
        .expect_err("the escaper throws");
        assert_eq!(
            error.java_class,
            "java.lang.StringIndexOutOfBoundsException"
        );
        assert_eq!(error.message, "Range [5, 6) out of bounds for length 5");
    }

    #[test]
    fn a_boost_of_an_unreachable_term_parses_as_java_does() {
        let term = |boost: &str| FullTextExpression::Term {
            property: Some("a".into()),
            text: "x".into(),
            not: false,
            escaped: false,
            boost: Some(boost.to_owned()),
        };
        let query = |boost: &str| {
            full_text_query(
                &term(boost),
                &Plan::bare(),
                &oak_analyzer(),
                &Settings::IMAGE,
            )
        };
        assert_eq!(
            query_to_string(&query("2").expect("a query")),
            "full:a:x^2.0"
        );
        let error = query("1.2.3").expect_err("not a float");
        assert_eq!(error.java_class, "java.lang.NumberFormatException");
        assert_eq!(error.message, "multiple points");
    }

    #[test]
    fn nesting_past_the_bound_is_refused_by_name() {
        // The parser recurses up to the image's bound (`fulltext_nesting_limit`),
        // which needs more than a test thread's default stack in a debug build;
        // the engine runs queries on a sized thread.
        let depth = Settings::IMAGE.fulltext_nesting_limit + 1;
        let refusal = std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let text = format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
                explained_with(contains(Some("p"), &text), &Plan::bare(), &oak_analyzer())
                    .expect_err("too deep")
                    .refusal
            })
            .expect("a thread")
            .join()
            .expect("no panic");
        assert_eq!(refusal, Some("R-query-stack-depth"));
    }
}
