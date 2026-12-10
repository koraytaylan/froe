//! The aggregate walk: the nodes and the relative properties a document
//! takes from **outside** the node it is made for.
//!
//! `docs/analysis/lucene-oak-documents.md` §4, from `oak-search`'s
//! `Aggregate.collectAggregates` and `FulltextDocumentMaker.indexAggregates`
//! (1.90.0).
//!
//! The applied rule's combined aggregate is one list — the relative
//! property definitions in tree order, then the node includes declared
//! under the type the rule applied through — and the walk is Oak's own:
//! one [`Matcher`] per include, stepped child by child. At each node, the
//! children visited are every child in stored order when some live
//! matcher's element is `*`, and otherwise the children the matchers name,
//! in the order a `java.util.HashMap` keyed by those names iterates. Per
//! child, every matcher is stepped in order: one that ends its include
//! hands its results to the document **at once**, and the survivors —
//! one element deeper, or the matched node's own type's aggregate — make
//! the set the child is walked with.

use crate::java_hash::JavaHashMap;

use super::{
    DocumentMaker, DocumentState, FULLTEXT_FIELD, IndexResult, NodeState, PropertyState,
    PropertyType, PropertyValues, RELATIVE_NODE_PREFIX, values_of,
};
use crate::index::lucene::documents::aggregate::{Included, Matcher};
use crate::index::lucene::documents::relative_includes::RelativeInclude;
use crate::index::lucene::documents::rules::{AppliedRule, IndexingRule};

impl DocumentMaker<'_> {
    /// §4: `indexingRule.getAggregate().collectAggregates(state, collector)`.
    ///
    /// `collectAggregates(root)` first asks `matchingType(nodeTypeName,
    /// root)`, which the applied rule always passes: its name is the
    /// primary type or the mixin it was found under.
    pub(super) fn index_aggregates(
        &self,
        node: &NodeState<'_>,
        rule: &AppliedRule<'_>,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let matchers: Vec<Matcher<'_>> = rule
            .relative_includes
            .iter()
            .map(Included::Property)
            .chain(rule.aggregate.includes.iter().map(Included::Node))
            .map(Matcher::new)
            .collect();
        // A definition with neither include kind is the common one, and it
        // owes this walk nothing — not even a read of the node.
        if matchers.is_empty() {
            return Ok(());
        }
        let walk = AggregateWalk {
            root: *node,
            rule: rule.rule(),
            // Oak hands `indexProperty` the **document's own** node state
            // for a property include, however deep the property lives, so
            // the binary gate is the root node's `jcr:mimeType`.
            root_gate: super::binary_text::binary_gate(node)?,
        };
        self.collect_aggregates(&walk, node, &matchers, state)
    }

    /// `Aggregate.collectAggregates(nodeState, matchers, collector)`.
    fn collect_aggregates(
        &self,
        walk: &AggregateWalk<'_, '_>,
        node: &NodeState<'_>,
        matchers: &[Matcher<'_>],
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        for (name, child) in self.children_to_match(node, matchers)? {
            let mut next = Vec::new();
            for matcher in matchers {
                let Some(result) = matcher.step(&name, &child, self.definition_path)? else {
                    continue;
                };
                if result.is_found() {
                    self.collect_results(walk, &result, &child, state)?;
                }
                result.next_set(self.rules, &child, &mut next)?;
            }
            if !next.is_empty() {
                self.collect_aggregates(walk, &child, &next, state)?;
            }
        }
        Ok(())
    }

    /// `hasPatternMatcher` chooses between the two child walks:
    /// `getChildNodeEntries()` when some matcher's element is `*`, and
    /// otherwise `collectAggregatesForDirectMatchers`' `HashMap` of the
    /// children the matchers name — iterated in Java's hash order, not
    /// in stored order.
    fn children_to_match<'node>(
        &self,
        node: &NodeState<'node>,
        matchers: &[Matcher<'_>],
    ) -> IndexResult<Vec<(String, NodeState<'node>)>> {
        let mut pattern_based = false;
        for matcher in matchers {
            if matcher.is_pattern_based(self.definition_path)? {
                pattern_based = true;
                break;
            }
        }
        if pattern_based {
            return Ok(node.child_node_entries()?);
        }
        let mut found = Vec::new();
        let mut by_name: JavaHashMap<usize> = JavaHashMap::new();
        for matcher in matchers {
            let name = matcher.element(self.definition_path)?;
            if let Some(child) = node.child_node(name)? {
                found.push((name.to_owned(), child));
                by_name.insert(name.to_owned(), found.len() - 1);
            }
        }
        // `children.put(nodeName, …)` keeps the first insertion's place;
        // the entry is the same child either way.
        let order: Vec<usize> = by_name.iter().map(|(_, at)| *at).collect();
        let mut slots: Vec<Option<(String, NodeState<'node>)>> =
            found.into_iter().map(Some).collect();
        Ok(order
            .into_iter()
            .filter_map(|at| slots.get_mut(at).and_then(Option::take))
            .collect())
    }

    /// `Matcher.collectResults`: a property include's properties at the
    /// matched node, or a node include's node — into
    /// `fullnode:<rootIncludePath>` first when the **root** include is a
    /// `relativeNode` one, then into `:fulltext`.
    ///
    /// ```java
    /// if (rootInclude.relativeNode) results.onResult(new NodeIncludeResult(nodePath, rootIncludePath, nodeState));
    /// results.onResult(new NodeIncludeResult(nodePath, nodeState));
    /// ```
    fn collect_results(
        &self,
        walk: &AggregateWalk<'_, '_>,
        matcher: &Matcher<'_>,
        node: &NodeState<'_>,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let node_path = matcher.matched_path().unwrap_or_default();
        match matcher.include() {
            Included::Property(include) => self.index_property_include(node, walk, include, state),
            Included::Node(_) => {
                if let Included::Node(root) = matcher.root_include()
                    && root.relative_node
                {
                    let field = format!(
                        "{RELATIVE_NODE_PREFIX}{}",
                        matcher.root_include_path().unwrap_or_default()
                    );
                    self.aggregate_node(node, &field, node_path, walk.rule, state)?;
                }
                self.aggregate_node(node, FULLTEXT_FIELD, node_path, walk.rule, state)
            }
        }
    }

    /// One property include's fields, under the **relative path** as the
    /// field name:
    ///
    /// ```java
    /// public void onResult(PropertyIncludeResult result) {
    ///     if (result.pd.ordered) addTypedOrderedFields(fields, result.propertyState, result.propertyPath, result.pd);
    ///     indexProperty(path, fields, state, result.propertyState, result.propertyPath, result.pd);
    /// }
    /// ```
    ///
    /// `propertyPath` is the definition's own parent path joined with the
    /// property's **own** name, which differ for a regular-expression
    /// definition.
    fn index_property_include(
        &self,
        node: &NodeState<'_>,
        walk: &AggregateWalk<'_, '_>,
        include: &RelativeInclude,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        if include.function {
            // `FunctionInclude.collectResults` does nothing.
            return Ok(());
        }
        let definition = &include.definition;
        let parent = include.elements.join("/");
        for mut property in included_properties(node, include)? {
            property.name = format!("{parent}/{}", property.name);
            if definition.ordered {
                self.index_ordered(node.provider(), &property, definition, state)?;
            }
            self.index_property(
                &walk.root,
                &property,
                definition,
                walk.rule,
                &walk.root_gate,
                state,
            )?;
        }
        Ok(())
    }

    /// `indexAggregatedNode`: one aggregated node's properties, each a
    /// value of `field`.
    ///
    /// The rule consulted for the node's own settings is the one its
    /// **primary type** alone resolves to —
    /// `getApplicableIndexingRule(ConfigUtil.getPrimaryTypeName(state))`,
    /// no mixin consulted — and the document's rule answers for the path
    /// relative to the document's own node.
    fn aggregate_node(
        &self,
        node: &NodeState<'_>,
        field: &str,
        matched: &str,
        document_rule: &IndexingRule,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let covering = self.rules.rule_for_primary_type(node)?;
        // `indexAggregatedNode`'s type gate is one rule's or the other's,
        // not both: the rule covering the **aggregated** node when one
        // does, and the document's own when none does.
        //
        // ```java
        // if (ruleAggNode != null) { if (!ruleAggNode.includePropertyType(tag)) continue; }
        // else if (!indexingRule.includePropertyType(tag)) continue;
        // ```
        let included_types = covering.map_or(&document_rule.include_property_types, |rule| {
            &rule.include_property_types
        });
        let gate = super::binary_text::binary_gate(node)?;
        for property in node.properties()? {
            if property.name.starts_with(':') {
                continue;
            }
            if !super::includes_property_type(included_types, &property) {
                continue;
            }
            // The **document's** rule, asked with the property's path
            // relative to the document's own node — so a
            // `jcr:content/.*` pattern of that rule reaches an aggregated
            // property, which is the shape it is written for.
            //
            // ```java
            // PropertyDefinition pd = indexingRule.getConfig(PathUtils.concat(result.nodePath, pname));
            // if (pd != null) { if (!pd.index) continue; if (pd.excludeFromAggregate) continue; }
            // ```
            let relative_path = format!("{matched}/{}", property.name);
            let from_document = document_rule.config_of(&relative_path)?;
            if from_document
                .is_some_and(|definition| !definition.index || definition.exclude_from_aggregation)
            {
                continue;
            }
            // `Type.BINARY == property.getType()`: an identity test, which
            // a multi-valued `BINARIES` fails — so its values take the text
            // branch below, each blob read as a string, and only a single
            // binary goes to text extraction. Measured in the pinned
            // image: an aggregated `BINARIES` of two blobs adds their two
            // texts as unstored `:fulltext` values.
            let binary = property.property_type == PropertyType::Binary;
            if binary && matches!(property.values, PropertyValues::Single(_)) {
                self.index_binary(node.provider(), &property, &gate, &[field], state)?;
                continue;
            }
            // And the rule covering the **aggregated** node, asked with
            // the property's own name — a different rule, a different key
            // and a different flag: `nodeScopeIndex`, which a definition
            // that has one and does not set makes a skip.
            //
            // ```java
            // PropertyDefinition pdAgg = ruleAggNode != null ? ruleAggNode.getConfig(pname) : null;
            // if (pdAgg != null && !pdAgg.nodeScopeIndex) continue;
            // ```
            let definition = match covering {
                Some(rule) => rule.config_of(&property.name)?,
                None => None,
            };
            if definition.is_some_and(|definition| !definition.node_scope_index) {
                continue;
            }
            // `getValue(Type.STRINGS)` reads the whole list first; a blob
            // stored externally throws there, and nothing catches it.
            let mut texts = Vec::new();
            for value in values_of(&property) {
                if binary {
                    texts.push(super::conversions::text_or_failure(
                        node.provider(),
                        (&state.path, &property.name),
                        value,
                    )?);
                } else if let Some(text) = value.as_text() {
                    texts.push(text);
                }
            }
            for text in texts {
                let position = state.fields.len();
                self.index_fulltext(field, &text, None, state);
                if let Some(definition) = definition
                    && let Some(added) = state.fields.get_mut(position)
                {
                    // `if (pd != null) field.setBoost(pd.boost)`.
                    added.boost = definition.boost;
                }
            }
        }
        Ok(())
    }
}

/// What every level of the aggregate walk carries down.
struct AggregateWalk<'rule, 'node> {
    /// The document's own node, which Oak hands `indexProperty` for a
    /// property include's property.
    root: NodeState<'node>,
    /// The rule the document is being made under.
    rule: &'rule IndexingRule,
    /// Whether the **document's own** node declares `jcr:mimeType`, which
    /// is the gate a property include's binary is gated by however deep
    /// the property lives: Oak passes the root state to `indexProperty`.
    root_gate: crate::index::lucene::documents::extraction::BinaryGate,
}

/// `PropertyInclude.collectResults`: the properties one property include
/// contributes at the node its ancestor path ended on.
///
/// ```java
/// if (pattern != null) {
///     for (PropertyState ps : nodeState.getProperties()) {
///         if (!NodeStateUtils.isHidden(ps.getName()) && pattern.matcher(ps.getName()).matches()) results.onResult(…);
///     }
/// } else {
///     PropertyState ps = nodeState.getProperty(propertyName);
///     if (ps != null && !NodeStateUtils.isHidden(ps.getName())) results.onResult(…);
/// }
/// ```
///
/// The names arrive as the node state yields them, and the name the
/// pattern is matched against is the property's own — which is why the
/// field name is rebuilt from the definition's parent path rather than
/// taken from the definition's name.
///
/// **A hidden name contributes nothing here**, where the per-property
/// pass of §3.3 lets one through to the patterns as bug compatibility.
/// Oak's own rebuild of the interop fixture is what says so: a
/// `jcr:content/.*` definition over a node carrying `:childOrder` wrote
/// `full:jcr:content/jcr:primaryType` and no `:childOrder` field of
/// either kind.
fn included_properties(
    node: &NodeState<'_>,
    include: &RelativeInclude,
) -> IndexResult<Vec<PropertyState>> {
    if include.name_pattern.is_none() {
        if include.property_name.starts_with(':') {
            return Ok(Vec::new());
        }
        return Ok(node.property(&include.property_name)?.into_iter().collect());
    }
    let mut included = Vec::new();
    for property in node.properties()? {
        if !property.name.starts_with(':') && include.aggregates_property(&property.name)? {
            included.push(property);
        }
    }
    Ok(included)
}
