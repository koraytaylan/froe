//! What a rule contributes to the synchronous editor's aggregate matchers,
//! and the property definitions `IndexDefinition.IndexingRule` synthesizes.
//!
//! `oak-search`'s `IndexDefinition.IndexingRule.collectPropConfigs`
//! (1.90.0) builds the rule's `propAggregate` in the **tree order** of its
//! `properties` children: an `Aggregate.PropertyInclude` for every created
//! definition whose name is relative — whether or not a later child's
//! case-insensitive `put` drops it from `propDefns` — and, for a `function`
//! definition, an `Aggregate.FunctionInclude` for each function argument
//! deeper than one element, built from the **same node** with that argument
//! as its node name:
//!
//! ```java
//! if (pd.function != null) {
//!     for (String p : FunctionIndexProcessor.getProperties(pd.functionCode))
//!         if (PathUtils.getDepth(p) > 1)
//!             propAggregate.add(new Aggregate.FunctionInclude(createPropertyDefinition(this, p, propDefnNode)));
//!     continue;
//! }
//! ...
//! if (pd.relative) propAggregate.add(new Aggregate.PropertyInclude(pd));
//! ```
//!
//! A `FunctionInclude` collects nothing for a document, but it is a
//! `PropertyInclude` to `FulltextIndexEditor.propertyUpdated`, which hands
//! it to `PropertyIndexUpdateCallback` like any other.

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::content::property::PropertyValue;
use crate::index::lucene::documents::name_pattern::NamePattern;
use crate::index::lucene::documents::rules::{
    DEFAULT_BOOST, DEFAULT_PROPERTY_WEIGHT, PropertyDefinition, fold_case,
};
use crate::index::value_pattern::ValuePattern;
use crate::index::{IndexError, IndexResult, IndexWarning, values_of};

/// `JcrConstants.JCR_PRIMARYTYPE`.
pub const PRIMARY_TYPE: &str = "jcr:primaryType";

/// `JcrConstants.JCR_MIXINTYPES`.
pub const MIXIN_TYPES: &str = "jcr:mixinTypes";

/// How deep a function expression may nest before froe stops vouching for
/// what Java's recursive parser would do with it.
const MAXIMUM_FUNCTION_NESTING: usize = 1000;

/// How [`IndexError::UnsupportedDefinition`]'s feature begins when a
/// function nests past [`MAXIMUM_FUNCTION_NESTING`].
const NESTING_FEATURE: &str = "a function nested deeper than";

/// Whether a refusal is the function parser's nesting bound, which is not
/// a construct froe declines to port but a question only the consumer
/// JVM answers: `FunctionIndexProcessor`'s recursive-descent parser either
/// returns or throws `StackOverflowError` — which no `catch` on the commit
/// path handles, so the commit fails — depending on the thread's stack
/// size and the frames below it.
#[must_use]
pub fn is_nesting_beyond_bound(error: &IndexError) -> bool {
    matches!(
        error,
        IndexError::UnsupportedDefinition { feature, .. } if feature.starts_with(NESTING_FEATURE)
    )
}

/// One `Aggregate.PropertyInclude` (or `FunctionInclude`) of a rule.
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeInclude {
    /// The definition the include carries, which is what the callback is
    /// handed.
    pub definition: PropertyDefinition,
    /// `computeElements(getParentPath(pd.name))`: the steps from the rule's
    /// node to the node holding the property.
    pub elements: Vec<String>,
    /// `PathUtils.getName(pd.name)`.
    pub property_name: String,
    /// `Pattern.compile(propertyName)`, for an `isRegexp` definition.
    pub name_pattern: Option<NamePattern>,
    /// Whether this is a `FunctionInclude`, whose `collectResults` does
    /// nothing: it steers the aggregate walk and the callback, and puts no
    /// field in a document.
    pub function: bool,
}

impl RelativeInclude {
    /// `new Aggregate.PropertyInclude(pd)`, compiling the name expression
    /// of an `isRegexp` one as its constructor does.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where Java's `Pattern.compile`
    /// throws.
    pub fn new(definition_path: &str, definition: PropertyDefinition) -> IndexResult<Self> {
        let (parent, name) = match definition.name.rfind('/') {
            Some(at) => (&definition.name[..at], &definition.name[at + 1..]),
            None => ("", definition.name.as_str()),
        };
        let name_pattern = if definition.is_regexp {
            Some(NamePattern::parse(definition_path, &definition.name)?)
        } else {
            None
        };
        Ok(Self {
            elements: parent
                .split('/')
                .filter(|element| !element.is_empty())
                .map(str::to_owned)
                .collect(),
            property_name: name.to_owned(),
            name_pattern,
            definition,
            function: false,
        })
    }

    /// `Aggregate.PropertyInclude.aggregatesProperty`.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where Java's matcher would throw.
    pub fn aggregates_property(&self, name: &str) -> IndexResult<bool> {
        match &self.name_pattern {
            Some(pattern) => pattern.matches_name(name),
            None => Ok(self.property_name == name),
        }
    }
}

/// The `FunctionInclude`s of one `function` definition: one per argument
/// deeper than one element, each read from the definition's own node with
/// the argument as its node name.
///
/// # Errors
///
/// [`IndexError::DefinitionRejected`] where Oak's function parser throws,
/// and what [`PropertyDefinition::read_unrestricted`] refuses.
pub fn function_includes(
    definition_path: &str,
    node: &NodeState<'_>,
    function: &str,
    warnings: &mut Vec<IndexWarning>,
) -> IndexResult<Vec<RelativeInclude>> {
    let mut includes = Vec::new();
    for argument in function_properties(definition_path, function)? {
        let below_root = argument.strip_prefix('/').unwrap_or(&argument);
        if !below_root.contains('/') {
            continue;
        }
        let definition =
            PropertyDefinition::read_unrestricted(definition_path, &argument, node, warnings)?;
        let mut include = RelativeInclude::new(definition_path, definition)?;
        include.function = true;
        includes.push(include);
    }
    Ok(includes)
}

/// `getOptionalValue(defn, "function", null)`: the first value, converted.
///
/// # Errors
///
/// Propagates the property read.
pub fn function_of(node: &NodeState<'_>) -> IndexResult<Option<String>> {
    Ok(node.property("function")?.and_then(|property| {
        values_of(&property)
            .first()
            .and_then(PropertyValue::as_text)
    }))
}

/// How many `(` a function may hold before its parse moves to a thread of
/// its own: each level of the recursion is entered through a function
/// name ending in `(`, so fewer than this nest no deeper.
const SHALLOW_FUNCTION_OPENINGS: usize = 64;

/// The stack of that thread, room for [`MAXIMUM_FUNCTION_NESTING`] levels
/// of an unoptimized build's frames with a wide margin; only the pages the
/// recursion touches are committed.
const PARSER_STACK_BYTES: usize = 64 * 1024 * 1024;

/// `FunctionIndexProcessor.convertToPolishNotation(function)`:
/// `function*` and the parse, `lower([name])` giving
/// `function*lower*@name`.
///
/// # Errors
///
/// [`IndexError::DefinitionRejected`] where Oak's parser throws, and the
/// nesting refusal.
pub fn polish_notation(definition_path: &str, function: &str) -> IndexResult<String> {
    if function.matches('(').count() < SHALLOW_FUNCTION_OPENINGS {
        return parse_polish(definition_path, function);
    }
    std::thread::scope(|scope| {
        let parse = std::thread::Builder::new()
            .name("froe-function-parser".to_owned())
            .stack_size(PARSER_STACK_BYTES)
            .spawn_scoped(scope, || parse_polish(definition_path, function))
            .map_err(|error| IndexError::Record(crate::Error::from(error)))?;
        parse
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// [`polish_notation`] on the current thread.
fn parse_polish(definition_path: &str, function: &str) -> IndexResult<String> {
    let mut parser = FunctionParser {
        definition_path,
        remaining: function,
        depth: 0,
    };
    Ok(format!("function*{}", parser.parse()?))
}

/// `FunctionIndexProcessor.getProperties(getFunctionCode(
/// convertToPolishNotation(function)))`.
///
/// The parser recurses once per nesting level, up to
/// [`MAXIMUM_FUNCTION_NESTING`] levels — deeper than a caller's thread,
/// a test's two mebibytes among them, may have room for — so a function
/// that could nest that deep is parsed on a thread whose stack is sized
/// for the bound.
fn function_properties(definition_path: &str, function: &str) -> IndexResult<Vec<String>> {
    let polish = polish_notation(definition_path, function)?;
    // `String.split("\\*")`, which drops trailing empty strings — none of
    // which starts with `@` anyway.
    Ok(polish
        .split('*')
        .filter_map(|token| token.strip_prefix('@'))
        .map(str::to_owned)
        .collect())
}

/// `FunctionIndexProcessor`'s recursive-descent parser.
struct FunctionParser<'text> {
    definition_path: &'text str,
    remaining: &'text str,
    depth: usize,
}

impl FunctionParser<'_> {
    fn parse(&mut self) -> IndexResult<String> {
        self.depth += 1;
        if self.depth > MAXIMUM_FUNCTION_NESTING {
            return Err(IndexError::UnsupportedDefinition {
                definition_path: self.definition_path.to_owned(),
                feature: format!(
                    "{NESTING_FEATURE} {MAXIMUM_FUNCTION_NESTING}, which Java's recursive \
                     parser parses or overflows its stack on depending on the consumer JVM's \
                     thread stack size"
                ),
            });
        }
        let parsed = self.parse_one();
        self.depth -= 1;
        parsed
    }

    fn parse_one(&mut self) -> IndexResult<String> {
        if self.matches("fn:local-name()") || self.matches("localname()") {
            return Ok("@:localname".to_owned());
        }
        if self.matches("fn:name()") || self.matches("name()") {
            return Ok("@:name".to_owned());
        }
        if self.matches("fn:path()") || self.matches("path()") {
            return Ok("@:path".to_owned());
        }
        for (names, code) in [
            (["fn:upper-case(", "upper("], "upper"),
            (["fn:lower-case(", "lower("], "lower"),
        ] {
            if self.matches(names[0]) || self.matches(names[1]) {
                return self.unary(code);
            }
        }
        if self.matches("fn:coalesce(") || self.matches("coalesce(") {
            let first = self.parse()?;
            while self.matches(" ") {}
            self.matches(",");
            while self.matches(" ") {}
            let second = self.parse()?;
            self.matches(")");
            return Ok(format!("coalesce*{first}*{second}"));
        }
        for (names, code) in [
            (["jcr:first(", "first("], "first"),
            (["fn:string-length(", "length("], "length"),
        ] {
            if self.matches(names[0]) || self.matches(names[1]) {
                return self.unary(code);
            }
        }
        let property = if self.matches("[") {
            let mut property = self.remaining;
            if let Some(comma) = self.remaining.find(',')
                && comma > 0
            {
                property = &self.remaining[..comma];
            }
            let Some(close) = property.rfind(']') else {
                return Err(IndexError::DefinitionRejected {
                    definition_path: self.definition_path.to_owned(),
                    exception: "StringIndexOutOfBoundsException".to_owned(),
                    details: format!(
                        "begin 0, end -1, length {}",
                        property.encode_utf16().count()
                    ),
                });
            };
            let property = &property[..close];
            self.remaining = &self.remaining[property.len() + 1..];
            property.replace("]]", "]")
        } else {
            let mut property = self.remaining;
            let paren = self.remaining.find(')');
            let comma = self.remaining.find(',');
            let end = match (paren, comma) {
                (Some(paren), Some(comma)) => Some(paren.min(comma)),
                (Some(at), None) | (None, Some(at)) => Some(at),
                (None, None) => None,
            };
            if let Some(end) = end {
                property = &self.remaining[..end];
            }
            self.remaining = &self.remaining[property.len()..];
            property.replace('@', "")
        };
        if property == "jcr:path" {
            return Ok("@:path".to_owned());
        }
        Ok(format!("@{property}"))
    }

    fn unary(&mut self, code: &str) -> IndexResult<String> {
        let argument = self.parse()?;
        self.matches(")");
        Ok(format!("{code}*{argument}"))
    }

    fn matches(&mut self, prefix: &str) -> bool {
        match self.remaining.strip_prefix(prefix) {
            Some(rest) => {
                self.remaining = rest;
                true
            }
            None => false,
        }
    }
}

/// `createNodeTypeDefinition(rule, name, sync)`: a definition read from a
/// node holding nothing but `propertyIndex = true`, `name` and — when the
/// rule is synchronous — `sync = true`.
#[must_use]
pub fn node_type_definition(name: &str, sync: bool) -> PropertyDefinition {
    PropertyDefinition {
        node_name: name.to_owned(),
        name: name.to_owned(),
        is_regexp: false,
        relative: false,
        ancestors: Vec::new(),
        index: true,
        property_index: true,
        analyzed: false,
        node_scope_index: false,
        ordered: false,
        use_in_excerpt: false,
        use_in_suggest: false,
        use_in_spellcheck: false,
        facet: false,
        null_check_enabled: false,
        not_null_check_enabled: false,
        exclude_from_aggregation: false,
        boost: DEFAULT_BOOST,
        weight: DEFAULT_PROPERTY_WEIGHT,
        included_property_types: Vec::new(),
        declared_type: None,
        unique: false,
        sync,
        value_pattern: ValuePattern::default(),
        dynamic_boost: false,
        use_in_similarity: false,
        similarity_tags: false,
        similarity_rerank: true,
        function: None,
    }
}

/// The rule's exact and patterned definitions, its `propAggregate`, and
/// every definition created, in tree order.
pub(crate) type CallbackDefinitions<'rule> = (
    &'rule mut BTreeMap<String, PropertyDefinition>,
    &'rule mut Vec<(NamePattern, PropertyDefinition)>,
    &'rule mut Vec<RelativeInclude>,
    &'rule mut Vec<PropertyDefinition>,
);

/// One `properties` child as `collectPropConfigs` reads it for the
/// synchronous editor: a `function` contributes its `FunctionInclude`s and
/// nothing else, a relative name its `PropertyInclude`, and the definition
/// lands among the exact or the patterned ones.
pub(crate) fn read_for_callback(
    definition_path: &str,
    (name, child): (&str, &NodeState<'_>),
    (properties, patterns, includes, created): CallbackDefinitions<'_>,
    warnings: &mut Vec<IndexWarning>,
) -> IndexResult<()> {
    let definition = PropertyDefinition::read_unrestricted(definition_path, name, child, warnings)?;
    if let Some(function) = function_of(child)? {
        includes.extend(function_includes(
            definition_path,
            child,
            &function,
            warnings,
        )?);
        return Ok(());
    }
    if definition.relative {
        includes.push(RelativeInclude::new(definition_path, definition.clone())?);
    }
    created.push(definition.clone());
    if definition.is_regexp {
        let pattern = NamePattern::parse(definition_path, &definition.name)?;
        patterns.push((pattern, definition));
    } else {
        properties.insert(fold_case(&definition.name), definition);
    }
    Ok(())
}

/// One `properties` child as `collectPropConfigs` reads it for a
/// document: the same definition, include and placement as
/// [`read_for_callback`], with [`PropertyDefinition::read`]'s refusals and
/// — when `refuse_sync`, for plan 0010's reindex — the `sync` and `unique`
/// definitions, whose `:property-index` that reindex does not build,
/// refused by name. The synchronous editor of a definition without
/// `async` keeps no `:property-index` (Oak creates its
/// `PropertyIndexUpdateCallback` only for `nrt`/`sync`), so there the two
/// flags only force `propertyIndex`.
pub(crate) fn read_for_documents(
    (definition_path, node_type_name): (&str, &str),
    (name, child): (&str, &NodeState<'_>),
    (properties, patterns, includes, created): CallbackDefinitions<'_>,
    refuse_sync: bool,
    warnings: &mut Vec<IndexWarning>,
) -> IndexResult<Option<PropertyDefinition>> {
    let mut definition = if refuse_sync {
        PropertyDefinition::read(definition_path, name, child, warnings)?
    } else {
        PropertyDefinition::read_for_synchronous_editor(definition_path, name, child, warnings)?
    };
    if let Some(function) = function_of(child)? {
        // `if (pd.function != null) { functionRestrictions.add(pd); …
        // propAggregate.add(new FunctionInclude(pd2)); continue; }`: the
        // restriction and its includes, and nothing else.
        definition.function = Some(polish_notation(definition_path, &function)?);
        includes.extend(function_includes(
            definition_path,
            child,
            &function,
            warnings,
        )?);
        return Ok(Some(definition));
    }
    if refuse_sync && (definition.sync || definition.unique) {
        return Err(IndexError::UnsupportedDefinition {
            definition_path: definition_path.to_owned(),
            feature: format!(
                "the property definition {name} of rule {node_type_name} is {}, which Oak keeps \
                 a :property-index for",
                if definition.unique { "unique" } else { "sync" }
            ),
        });
    }
    // `if (pd.relative) propAggregate.add(new PropertyInclude(pd))`, in tree
    // order and whether or not a later `put` replaces the definition in
    // `propDefns`.
    if definition.relative {
        includes.push(RelativeInclude::new(definition_path, definition.clone())?);
    }
    created.push(definition.clone());
    if definition.is_regexp {
        let pattern = NamePattern::parse(definition_path, &definition.name)?;
        patterns.push((pattern, definition));
    } else {
        // A plain `put`: two children whose `name` properties agree
        // case-insensitively leave the **later** one, and the earlier is
        // gone from `propDefinitions` entirely.
        properties.insert(fold_case(&definition.name), definition);
    }
    Ok(None)
}

/// `ensureNodeTypeIndexingIsConsistent`: an indexed `jcr:primaryType`
/// brings a `jcr:mixinTypes` definition with its `sync`.
pub(crate) fn ensure_node_type_indexing_is_consistent(
    properties: &mut BTreeMap<String, PropertyDefinition>,
) {
    let Some(primary) = properties.get(&fold_case(PRIMARY_TYPE)) else {
        return;
    };
    if primary.property_index && !properties.contains_key(&fold_case(MIXIN_TYPES)) {
        let sync = primary.sync;
        properties.insert(
            fold_case(MIXIN_TYPES),
            node_type_definition(MIXIN_TYPES, sync),
        );
    }
}

/// `createNodeTypeDefinition` for `jcr:primaryType` and `jcr:mixinTypes`,
/// which a `nodeTypeIndex` rule holds in place of its `properties`.
pub(crate) fn add_node_type_definitions(
    properties: &mut BTreeMap<String, PropertyDefinition>,
    sync: bool,
) {
    for name in [PRIMARY_TYPE, MIXIN_TYPES] {
        properties.insert(fold_case(name), node_type_definition(name, sync));
    }
}

#[cfg(test)]
mod tests {
    use super::function_properties;

    #[test]
    fn function_arguments_are_the_parsers_property_tokens() {
        for (function, expected) in [
            ("lower([jcr:title])", vec!["jcr:title"]),
            (
                "fn:upper-case(@jcr:content/title)",
                vec!["jcr:content/title"],
            ),
            ("coalesce([jcr:content/a], [b])", vec!["jcr:content/a", "b"]),
            ("lower(name())", vec![":name"]),
            ("length([jcr:path])", vec![":path"]),
            ("[a]]b]", vec!["a]b"]),
        ] {
            assert_eq!(
                function_properties("/oak:index/x", function).expect("parses"),
                expected,
                "{function}"
            );
        }
    }

    #[test]
    fn a_function_nested_past_the_bound_is_its_own_refusal_and_not_a_crash() {
        // At the bound itself the parse completes, on whatever stack the
        // caller has.
        let at_bound = format!(
            "{}[a]{}",
            "lower(".repeat(super::MAXIMUM_FUNCTION_NESTING - 1),
            ")".repeat(super::MAXIMUM_FUNCTION_NESTING - 1)
        );
        assert_eq!(
            function_properties("/oak:index/x", &at_bound).expect("parses"),
            ["a"]
        );
        let past = format!("lower({at_bound})");
        let error = function_properties("/oak:index/x", &past).expect_err("refused");
        assert!(super::is_nesting_beyond_bound(&error), "{error}");
    }

    #[test]
    fn an_unclosed_bracket_throws_as_javas_substring_does() {
        let error = function_properties("/oak:index/x", "lower([a").expect_err("throws");
        assert!(
            error
                .to_string()
                .contains("StringIndexOutOfBoundsException"),
            "{error}"
        );
    }
}
