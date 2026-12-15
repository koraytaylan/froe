//! An `analyzers` node as Oak reads it, and `NodeStateAnalyzerFactory`'s
//! construction of an analyzer from one of its children.
//!
//! `oak-lucene` 1.90.0, `NodeStateAnalyzerFactory.createInstance`: a node
//! with a `class` property instantiates that `Analyzer` reflectively (with
//! a `stopwords` resource for a `StopwordAnalyzerBase`); any other node is
//! a `TokenizerChain` of the factories under its `charFilters`, `tokenizer`
//! and `filters` children. A factory's arguments are its node's
//! single-valued, non-binary, non-hidden properties as strings, less
//! `class`, `name` and `jcr:primaryType`, plus `luceneMatchVersion`.

use std::collections::HashMap;

use super::arguments::Arguments;
use super::chain::{AnalyzerKind, CustomAnalyzer, TokenizerChain};
use super::error::{AnalysisError, AnalysisResult, JavaException};
use super::factory::{CharFilterFactory, TokenFilterFactory, TokenizerFactory};
use super::registry::{CHAR_FILTERS, Registry, TOKEN_FILTERS, TOKENIZERS};
use super::resources::ResourceLoader;
use super::version::Version;

/// `FulltextIndexConstants.ANL_CLASS`.
pub(crate) const CLASS: &str = "class";
/// `FulltextIndexConstants.ANL_NAME`.
const NAME: &str = "name";
/// `JcrConstants.JCR_PRIMARYTYPE`.
const PRIMARY_TYPE: &str = "jcr:primaryType";
/// `AbstractAnalysisFactory.LUCENE_MATCH_VERSION_PARAM`.
pub(crate) const LUCENE_MATCH_VERSION: &str = "luceneMatchVersion";
/// `FulltextIndexConstants.ANL_TOKENIZER`.
const TOKENIZER: &str = "tokenizer";
/// `FulltextIndexConstants.ANL_FILTERS`.
const FILTERS: &str = "filters";
/// `FulltextIndexConstants.ANL_CHAR_FILTERS`.
const CHAR_FILTERS_NODE: &str = "charFilters";
/// `FulltextIndexConstants.ANL_STOPWORDS`.
pub(crate) const STOPWORDS: &str = "stopwords";
/// `TreeConstants.OAK_CHILD_ORDER`.
const CHILD_ORDER: &str = ":childOrder";

/// One property's value, as the `NodeState` holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyValue {
    /// A single `STRING` value.
    String(String),
    /// A single value of another non-binary type (`LONG`, `BOOLEAN`,
    /// `NAME`, …): its type's name, and what `getValue(Type.STRING)` gives —
    /// `Long.toString`, `Double.toString`, the name as stored, and so on.
    /// `getValue(Type.BINARY)` of it is that string's UTF-8.
    Other {
        /// The property type's name, such as `LONG`.
        type_name: String,
        /// The value converted to a string, as Oak converts it.
        as_string: String,
    },
    /// A single `BINARY` value's bytes.
    Binary(Vec<u8>),
    /// A multi-valued property of any type, each value as a string. Only
    /// `:childOrder` (of type `NAMES`) is ever read.
    Multiple {
        /// The property type's name, such as `NAMES`.
        type_name: String,
        /// The values, as strings.
        values: Vec<String>,
    },
}

/// A node of the definition, with what Oak reads of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnalyzerNode {
    /// The properties, in the node state's own order.
    pub properties: Vec<(String, PropertyValue)>,
    /// The child nodes, in the node state's own order
    /// (`getChildNodeNames()`), hidden ones included.
    pub children: Vec<(String, AnalyzerNode)>,
}

impl AnalyzerNode {
    /// A property by name.
    #[must_use]
    pub fn property(&self, name: &str) -> Option<&PropertyValue> {
        self.properties
            .iter()
            .find(|(property, _)| property == name)
            .map(|(_, value)| value)
    }

    /// A child by name — `hasChildNode`/`getChildNode`, hidden or not.
    #[must_use]
    pub fn child(&self, name: &str) -> Option<&AnalyzerNode> {
        self.children
            .iter()
            .find(|(child, _)| child == name)
            .map(|(_, node)| node)
    }

    /// `NodeState.getString(name)`: the value of a `STRING` property, and
    /// `None` for a missing one or any other type.
    pub(crate) fn string(&self, name: &str) -> Option<&str> {
        match self.property(name) {
            Some(PropertyValue::String(value)) => Some(value),
            _ => None,
        }
    }

    /// The children as `Tree.getChildren()` of a read-only tree lists them:
    /// in `:childOrder` order when that is a `NAMES` property (names it
    /// lists that do not exist skipped, unlisted ones after, in node-state
    /// order). Hidden children are included: `ImmutableTree` overrides
    /// `isHidden` to answer `false`.
    pub(crate) fn tree_children(&self) -> Vec<(&str, &AnalyzerNode)> {
        let order = match self.property(CHILD_ORDER) {
            Some(PropertyValue::Multiple { type_name, values }) if type_name == "NAMES" => {
                Some(values)
            }
            _ => None,
        };
        let names: Vec<&str> = self
            .children
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let ordered =
            order.map_or_else(|| names.clone(), |order| ordered_child_names(order, &names));
        ordered
            .into_iter()
            .filter_map(|name| self.child(name).map(|node| (name, node)))
            .collect()
    }
}

/// `OrderedChildnameIterator`: the listed names that exist, then the rest
/// in `all` order.
fn ordered_child_names<'name>(order: &'name [String], all: &[&'name str]) -> Vec<&'name str> {
    let len = all.len();
    let mut next = vec![usize::MAX; len];
    let mut heads: HashMap<&str, usize> = HashMap::with_capacity(len);
    for (idx, &name) in all.iter().enumerate().rev() {
        if let Some(prev) = heads.insert(name, idx) {
            next[idx] = prev;
        }
    }
    let mut consumed = vec![false; len];
    let mut result = Vec::with_capacity(len);
    for listed in order {
        if let Some(head) = heads.get_mut(listed.as_str())
            && *head != usize::MAX
        {
            let idx = *head;
            *head = next[idx];
            consumed[idx] = true;
            result.push(all[idx]);
        }
    }
    for (idx, &name) in all.iter().enumerate() {
        if !consumed[idx] {
            result.push(name);
        }
    }
    result
}

/// `LuceneIndexDefinition.collectAnalyzers`: every child of the
/// `analyzers` node built in node-state order — so any child's failure
/// fails the definition — and the one named `default` returned.
pub fn build_default_analyzer(analyzers: &AnalyzerNode) -> AnalysisResult<Option<CustomAnalyzer>> {
    let mut default = None;
    for (name, node) in &analyzers.children {
        let analyzer = create_instance(node)?;
        if name == "default" {
            default = Some(analyzer);
        }
    }
    Ok(default)
}

/// `NodeStateAnalyzerFactory.createInstance` for one analyzer node, with
/// Oak's default `luceneMatchVersion` (`LUCENE_47`).
pub fn create_instance(node: &AnalyzerNode) -> AnalysisResult<CustomAnalyzer> {
    if node.property(CLASS).is_some() {
        return super::analyzers::create_via_reflection(node);
    }
    compose(node)
}

/// `composeAnalyzer`: the tokenizer first, then the char filters, then the
/// token filters — Java's evaluation order, which decides which failure
/// is reported.
fn compose(node: &AnalyzerNode) -> AnalysisResult<CustomAnalyzer> {
    let empty = AnalyzerNode::default();
    let tokenizer_node = node.child(TOKENIZER).unwrap_or(&empty);
    let tokenizer = load_tokenizer(tokenizer_node)?;
    let char_filters = load_all(node.child(CHAR_FILTERS_NODE), &CHAR_FILTERS)?;
    let filters = load_all(node.child(FILTERS), &TOKEN_FILTERS)?;
    Ok(CustomAnalyzer {
        kind: AnalyzerKind::Chain(TokenizerChain {
            char_filters,
            tokenizer,
            filters,
        }),
    })
}

/// `loadTokenizer`: `name` is required (a `NullPointerException` from
/// `requireNonNull` without it).
fn load_tokenizer(node: &AnalyzerNode) -> AnalysisResult<Box<dyn TokenizerFactory>> {
    let Some(name) = node.string(NAME) else {
        return Err(JavaException::without_message("java.lang.NullPointerException").into());
    };
    let mut arguments = convert_node_state(node)?;
    let (mut factory, class_name) = TOKENIZERS.new_instance(name, &mut arguments)?;
    let aware = factory.is_resource_loader_aware();
    init(aware, |loader| factory.inform(loader), node, class_name)?;
    Ok(factory)
}

/// A factory with its `inform` hook, generically over the two filter kinds.
trait Informed {
    fn is_aware(&self) -> bool;
    fn inform_with(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()>;
}

impl Informed for Box<dyn TokenFilterFactory> {
    fn is_aware(&self) -> bool {
        self.is_resource_loader_aware()
    }
    fn inform_with(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        self.inform(loader)
    }
}

impl Informed for Box<dyn CharFilterFactory> {
    fn is_aware(&self) -> bool {
        self.is_resource_loader_aware()
    }
    fn inform_with(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        self.inform(loader)
    }
}

/// `loadTokenFilterFactories` / `loadCharFilterFactories`: each child of
/// the tree in order, by its `name` property or else its node name.
fn load_all<Factory: ?Sized>(
    node: Option<&AnalyzerNode>,
    registry: &Registry<Factory>,
) -> AnalysisResult<Vec<Box<Factory>>>
where
    Box<Factory>: Informed,
{
    let Some(node) = node else {
        return Ok(Vec::new());
    };
    let mut factories = Vec::new();
    for (child_name, child) in node.tree_children() {
        let factory_type = child.string(NAME).unwrap_or(child_name);
        let mut arguments = convert_node_state(child)?;
        let (mut factory, class_name) = registry.new_instance(factory_type, &mut arguments)?;
        let aware = factory.is_aware();
        init(
            aware,
            |loader| factory.inform_with(loader),
            child,
            class_name,
        )?;
        factories.push(factory);
    }
    Ok(factories)
}

/// `init`: `inform` with a `NodeStateResourceLoader` when the factory is
/// `ResourceLoaderAware`; an `IOException` arrives wrapped.
fn init(
    aware: bool,
    inform: impl FnOnce(&ResourceLoader<'_>) -> AnalysisResult<()>,
    node: &AnalyzerNode,
    class_name: &str,
) -> AnalysisResult<()> {
    if !aware {
        return Ok(());
    }
    let loader = ResourceLoader::new(node);
    match inform(&loader) {
        Err(AnalysisError::Java(exception)) if exception.is_io_exception() => {
            Err(JavaException::illegal_argument(format!(
                "Error occurred while initializing type class {class_name}"
            ))
            .caused_by(exception)
            .into())
        }
        other => other,
    }
}

/// `convertNodeState`: the arguments a factory is constructed with.
pub(crate) fn convert_node_state(node: &AnalyzerNode) -> AnalysisResult<Arguments> {
    let mut arguments = Arguments::default();
    for (name, value) in &node.properties {
        let text = match value {
            PropertyValue::String(text) => text,
            PropertyValue::Other { as_string, .. } => as_string,
            PropertyValue::Binary(_) | PropertyValue::Multiple { .. } => continue,
        };
        if name.starts_with(':') || [CLASS, NAME, PRIMARY_TYPE].contains(&name.as_str()) {
            continue;
        }
        arguments.put(name, text);
    }
    let version = version_of(node)?;
    arguments.put(LUCENE_MATCH_VERSION, version.name());
    Ok(arguments)
}

/// `getVersion`: the node's `luceneMatchVersion`, else `LUCENE_47`. A
/// property of another type reads as `null`, which `parseLeniently`
/// dereferences.
pub(crate) fn version_of(node: &AnalyzerNode) -> AnalysisResult<Version> {
    match node.property(LUCENE_MATCH_VERSION) {
        None => Ok(Version::Lucene47),
        Some(PropertyValue::String(text)) => Ok(Version::parse_leniently(text)?),
        Some(_) => Err(JavaException::null_pointer().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::ordered_child_names;

    fn naive_ordered_child_names<'name>(
        order: &'name [String],
        all: &[&'name str],
    ) -> Vec<&'name str> {
        let mut remaining_all = all.iter().copied();
        let mut read_ahead: Vec<&str> = Vec::new();
        let mut result = Vec::new();
        for listed in order {
            while !read_ahead.contains(&listed.as_str()) {
                match remaining_all.next() {
                    Some(name) => read_ahead.push(name),
                    None => break,
                }
            }
            if let Some(at) = read_ahead.iter().position(|name| *name == listed) {
                read_ahead.remove(at);
                result.push(listed.as_str());
            }
        }
        result.extend(read_ahead);
        result.extend(remaining_all);
        result
    }

    #[test]
    fn ordered_child_names_matches_naive_across_edge_cases() {
        let cases: &[(&[&str], &[&str])] = &[
            (&[], &[]),
            (&["x", "y"], &[]),
            (&[], &["a", "b", "c"]),
            (&["x", "y"], &["a", "b", "c"]),
            (&["c", "b", "a"], &["a", "b", "c"]),
            (&["b"], &["a", "b", "c"]),
            (&["c", "x", "a", "c"], &["a", "b", "c"]),
            (&["a", "a"], &["a", "b", "a"]),
            (&["a", "a", "a"], &["a", "b", "a"]),
            (&["a"], &["a", "b", "a"]),
            (&["b", "a", "b"], &["a", "b", "a", "b"]),
        ];
        for (order, all) in cases {
            let owned_order: Vec<String> = order.iter().map(|s| (*s).to_owned()).collect();
            let expected = naive_ordered_child_names(&owned_order, all);
            let actual = ordered_child_names(&owned_order, all);
            assert_eq!(actual, expected, "order={order:?} all={all:?}");
        }
    }

    #[test]
    fn ordered_child_names_handles_50k_reversed_in_linear_time() {
        const COUNT: usize = 50_000;
        let all_owned: Vec<String> = (0..COUNT).map(|i| format!("c{i}")).collect();
        let all_refs: Vec<&str> = all_owned.iter().map(String::as_str).collect();
        let reversed: Vec<String> = all_owned.iter().rev().cloned().collect();
        let reversed_refs: Vec<&str> = reversed.iter().map(String::as_str).collect();
        let start = std::time::Instant::now();
        let actual = ordered_child_names(&reversed, &all_refs);
        let elapsed = start.elapsed();
        assert_eq!(actual, reversed_refs);
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "ordered_child_names took {elapsed:?} for {COUNT} children"
        );
    }
}
