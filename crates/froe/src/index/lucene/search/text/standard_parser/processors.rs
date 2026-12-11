//! `StandardQueryNodeProcessorPipeline` under Oak's configuration
//! (QI §4.5.6): the twenty processors in order, each a walk of
//! `QueryNodeProcessorImpl.processIteration` — pre-order hook, children,
//! `setChildrenOrder` and `set`, post-order hook.
//!
//! Processors that change nothing under Oak's configuration still walk the
//! tree, since every walk re-parents each child it `set`s, and three later
//! processors read parent pointers. Those that do nothing are:
//! `MultiFieldQueryNodeProcessor` (every node has a field), the numeric
//! pair (no `NUMERIC_CONFIG`), `TermRangeQueryNodeProcessor` (a bound
//! `DateFormat` parses throws a `NullPointerException` in
//! `DateTools.round` before it is set, which the processor swallows),
//! `BoostQueryNodeProcessor` (no field boosts) and
//! `MultiTermRewriteMethodProcessor` (a tag the builders read to set the
//! default rewrite again). `AllowLeadingWildcardProcessor` does not even
//! walk: leading wildcards are allowed.

use super::{Kind, Modifier, NODE_ACTION_NOT_SUPPORTED, NodeId, StandardParseError, Text, Tree};
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException};

/// One processor's hooks over `processIteration`.
trait Processor {
    /// `preProcessNode`.
    fn pre(&mut self, _tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        Ok(node)
    }

    /// Whether `processChildren` skips the node's children.
    fn skips_children(&self, _tree: &Tree, _node: NodeId) -> bool {
        false
    }

    /// `setChildrenOrder`.
    fn order(&mut self, _tree: &Tree, children: Vec<NodeId>) -> Vec<NodeId> {
        children
    }

    /// `postProcessNode`.
    fn post(&mut self, _tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        Ok(node)
    }
}

/// `QueryNodeProcessorImpl.processIteration`.
fn walk(
    tree: &mut Tree,
    node: NodeId,
    processor: &mut dyn Processor,
) -> Result<NodeId, StandardParseError> {
    let node = processor.pre(tree, node)?;
    if !processor.skips_children(tree, node)
        && let Some(children) = tree.children(node)
        && !children.is_empty()
    {
        let mut processed = Vec::with_capacity(children.len());
        for child in children {
            processed.push(walk(tree, child, processor)?);
        }
        let ordered = processor.order(tree, processed);
        tree.set(node, &ordered);
    }
    processor.post(tree, node)
}

/// A processor whose hooks change nothing: the walk alone.
struct Walk;

impl Processor for Walk {}

/// Runs the pipeline over the parsed tree and answers its new root.
pub(super) fn run(
    tree: &mut Tree,
    root: NodeId,
    analyzer: &Analyzer,
) -> Result<NodeId, StandardParseError> {
    let mut root = walk(tree, root, &mut Wildcard)?;
    root = walk(tree, root, &mut MultiField)?;
    root = walk(tree, root, &mut Fuzzy)?;
    root = walk(tree, root, &mut MatchAllDocs)?;
    root = walk(tree, root, &mut OpenRange)?;
    root = walk(tree, root, &mut Walk)?; // NumericQueryNodeProcessor
    root = walk(tree, root, &mut Walk)?; // NumericRangeQueryNodeProcessor
    root = walk(tree, root, &mut LowercaseExpanded)?;
    root = walk(tree, root, &mut Walk)?; // TermRangeQueryNodeProcessor
    // AllowLeadingWildcardProcessor: allowed, so no walk.
    root = walk(tree, root, &mut AnalyzerProcessor { analyzer })?;
    root = walk(tree, root, &mut PhraseSlop)?;
    root = boolean_query_to_modifiers(tree, root);
    root = walk(tree, root, &mut NoChildOptimization)?;
    root = walk(tree, root, &mut RemoveDeleted)?;
    if tree.kind(root).is_deleted() && tree.kind(root) != Kind::MatchNoDocs {
        root = tree.new_node(Kind::MatchNoDocs, Vec::new(), Text::default());
    }
    root = walk(tree, root, &mut RemoveEmptyNonLeaf)?;
    if tree
        .children(root)
        .is_some_and(|children| children.is_empty())
    {
        root = tree.new_node(Kind::MatchNoDocs, Vec::new(), Text::default());
    }
    root = walk(tree, root, &mut BooleanSingleChild)?;
    root = walk(tree, root, &mut DefaultPhraseSlop)?;
    root = walk(tree, root, &mut Walk)?; // BoostQueryNodeProcessor
    walk(tree, root, &mut Walk) // MultiTermRewriteMethodProcessor
}

/// `instanceof FieldableNode`.
fn is_fieldable(kind: Kind) -> bool {
    kind.is_field()
        || matches!(
            kind,
            Kind::Regexp
                | Kind::TermRange(..)
                | Kind::Slop(_)
                | Kind::TokenizedPhrase
                | Kind::MultiPhrase
        )
}

/// `WildcardQueryNodeProcessor`: an unquoted term outside a range with an
/// unescaped `*` or `?` becomes a wildcard node, or a prefix node when its
/// only one is a final `*`.
struct Wildcard;

impl Processor for Wildcard {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        let kind = tree.kind(node);
        if !kind.is_field()
            || matches!(tree.parent_kind(node), Some(Kind::TermRange(..)))
            || kind == Kind::Quoted
            || tree.get(node).text.units.is_empty()
        {
            return Ok(node);
        }
        let current = tree.get(node);
        let text = &current.text;
        let new_kind = if is_prefix_wildcard(text) {
            Kind::PrefixWildcard
        } else if is_wildcard(text) {
            Kind::Wildcard
        } else {
            return Ok(node);
        };
        let (field, text) = (current.field.clone(), current.text.clone());
        Ok(tree.new_node(new_kind, field, text))
    }
}

/// An unescaped `*` or `?` anywhere.
fn is_wildcard(text: &Text) -> bool {
    text.units.iter().enumerate().any(|(index, &unit)| {
        (unit == u16::from(b'*') || unit == u16::from(b'?')) && !text.was_escaped(index)
    })
}

/// `isPrefixWildcard`: longer than one unit, ending in an unescaped `*`
/// that is the first unescaped `*`, with no `?` (escaped or not) before it.
fn is_prefix_wildcard(text: &Text) -> bool {
    let units = &text.units;
    let last = units.len() - 1;
    if !is_wildcard(text)
        || units[last] != u16::from(b'*')
        || text.was_escaped(last)
        || units.len() == 1
    {
        return false;
    }
    for (index, &unit) in units.iter().enumerate() {
        if unit == u16::from(b'?') {
            return false;
        }
        if unit == u16::from(b'*') && !text.was_escaped(index) {
            return index == last;
        }
    }
    false
}

/// `MultiFieldQueryNodeProcessor`: a walk that does not enter a fieldable
/// node's children.
struct MultiField;

impl Processor for MultiField {
    fn skips_children(&self, tree: &Tree, node: NodeId) -> bool {
        is_fieldable(tree.kind(node))
    }
}

/// `FuzzyQueryNodeProcessor`: the configured prefix length, zero.
struct Fuzzy;

impl Processor for Fuzzy {
    fn pre(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if let Kind::Fuzzy(similarity, _) = tree.kind(node) {
            tree.get_mut(node).kind = Kind::Fuzzy(similarity, 0);
        }
        Ok(node)
    }
}

/// `MatchAllDocsQueryNodeProcessor`: `*:*`.
struct MatchAllDocs;

impl Processor for MatchAllDocs {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        let star = [u16::from(b'*')];
        let current = tree.get(node);
        if current.kind.is_field() && current.field == star && current.text.units == star {
            return Ok(tree.new_node(Kind::MatchAll, Vec::new(), Text::default()));
        }
        Ok(node)
    }
}

/// `OpenRangeQueryNodeProcessor`: an unescaped `*` bound becomes open
/// (the empty string).
struct OpenRange;

impl Processor for OpenRange {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if let Kind::TermRange(..) = tree.kind(node) {
            for bound in tree.children(node).unwrap_or_default() {
                let text = &tree.get(bound).text;
                if text.units == [u16::from(b'*')] && !text.was_escaped(0) {
                    tree.get_mut(bound).text = Text::plain(Vec::new());
                }
            }
        }
        Ok(node)
    }
}

/// `LowercaseExpandedTermsQueryNodeProcessor`: wildcard, fuzzy, regexp
/// and range-bound texts lower-cased under the image's `en_US`.
struct LowercaseExpanded;

impl Processor for LowercaseExpanded {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        let kind = tree.kind(node);
        let expanded = kind.is_wildcard()
            || matches!(kind, Kind::Fuzzy(..) | Kind::Regexp)
            || (kind.is_field() && matches!(tree.parent_kind(node), Some(Kind::TermRange(..))));
        if expanded {
            let lowered = tree.get(node).text.to_lower_case()?;
            tree.get_mut(node).text = lowered;
        }
        Ok(node)
    }
}

/// `AnalyzerQueryNodeProcessor` with position increments on and `AND`.
struct AnalyzerProcessor<'a> {
    analyzer: &'a Analyzer,
}

impl Processor for AnalyzerProcessor<'_> {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        let kind = tree.kind(node);
        if !matches!(kind, Kind::Field | Kind::Quoted)
            || matches!(tree.parent_kind(node), Some(Kind::TermRange(..)))
        {
            return Ok(node);
        }
        let quoted = kind == Kind::Quoted;
        let field = tree.get(node).field.clone();
        let field_name = String::from_utf16_lossy(&field);
        let stream = self
            .analyzer
            .tokens_units(&field_name, &tree.get(node).text.units);
        if let Some(failure) = stream.failure {
            match failure {
                // `CachingTokenFilter` swallows an `IOException` from its
                // fill, which leaves no token counted; one from `reset`
                // would be rethrown wrapped. Which one it was is unknown
                // when no token came first.
                AnalysisError::Java(exception) if exception.is_io_exception() => {
                    if stream.tokens.is_empty() {
                        return Err(StandardParseError::Refused(AnalysisError::Unsupported(
                            format!(
                                "a query analyzer whose stream throws {exception} before its first \
                             token, which Lucene's parser answers differently from reset and \
                             from the first token"
                            ),
                        )));
                    }
                    return Ok(tree.new_node(Kind::NoTokenFound, Vec::new(), Text::default()));
                }
                AnalysisError::Java(exception) => return Err(StandardParseError::Java(exception)),
                refusal => return Err(StandardParseError::Refused(refusal)),
            }
        }
        let tokens = stream.tokens;
        let terms: Vec<Vec<u16>> = tokens
            .iter()
            .map(|token| token.term.encode_utf16().collect())
            .collect();
        let increments: Vec<i32> = tokens
            .iter()
            .map(|token| token.position_increment)
            .collect();
        let several_at_same_position = increments.contains(&0);
        let position_count = increments
            .iter()
            .filter(|&&increment| increment != 0)
            .fold(0i32, |sum, &increment| sum.wrapping_add(increment));
        let term_node = |tree: &mut Tree, index: usize| {
            tree.new_node(
                Kind::Field,
                field.clone(),
                Text::plain(terms[index].clone()),
            )
        };
        match tokens.len() {
            0 => return Ok(tree.new_node(Kind::NoTokenFound, Vec::new(), Text::default())),
            1 => {
                tree.get_mut(node).text = Text::plain(terms[0].clone());
                return Ok(node);
            }
            _ => {}
        }
        if several_at_same_position || !quoted {
            if position_count == 1 {
                let children: Vec<NodeId> = (0..tokens.len())
                    .map(|index| term_node(tree, index))
                    .collect();
                let group = tree.parent_of(Kind::StandardBoolean(true), &children);
                return Ok(tree.parent_of(Kind::Group, &[group]));
            }
            if !quoted {
                return several_positions(tree, &increments, term_node);
            }
            return Ok(multi_phrase(tree, &increments, term_node));
        }
        let phrase = tree.parent_of(Kind::TokenizedPhrase, &[]);
        let mut position = -1i32;
        for (index, &increment) in increments.iter().enumerate() {
            let child = term_node(tree, index);
            position = position.wrapping_add(increment);
            tree.get_mut(child).position_increment = position;
            tree.add(phrase, child);
        }
        Ok(phrase)
    }
}

/// The unquoted text of several positions: each position required, the
/// terms of one position together.
fn several_positions(
    tree: &mut Tree,
    increments: &[i32],
    mut term_node: impl FnMut(&mut Tree, usize) -> NodeId,
) -> Result<NodeId, StandardParseError> {
    let query = tree.parent_of(Kind::StandardBoolean(false), &[]);
    let mut current: Option<NodeId> = None;
    for (index, &increment) in increments.iter().enumerate() {
        let term = term_node(tree, index);
        if increment == 0 {
            let same_position = match current {
                Some(existing) if tree.kind(existing).is_boolean() => existing,
                other => {
                    let group = tree.parent_of(Kind::StandardBoolean(true), &[]);
                    let Some(previous) = other else {
                        // `add(null)`.
                        return Err(StandardParseError::Java(JavaException::illegal_argument(
                            NODE_ACTION_NOT_SUPPORTED,
                        )));
                    };
                    tree.add(group, previous);
                    group
                }
            };
            tree.add(same_position, term);
            current = Some(same_position);
        } else {
            if let Some(previous) = current {
                let required = tree.parent_of(Kind::Modifier(Modifier::Req), &[previous]);
                tree.add(query, required);
            }
            current = Some(term);
        }
    }
    if let Some(last) = current {
        let required = tree.parent_of(Kind::Modifier(Modifier::Req), &[last]);
        tree.add(query, required);
    }
    Ok(tree.parent_of(Kind::Group, &[query]))
}

/// A quoted text with several terms at one of several positions.
fn multi_phrase(
    tree: &mut Tree,
    increments: &[i32],
    mut term_node: impl FnMut(&mut Tree, usize) -> NodeId,
) -> NodeId {
    let phrase = tree.parent_of(Kind::MultiPhrase, &[]);
    let mut pending: Vec<NodeId> = Vec::new();
    let mut position = -1i32;
    for (index, &increment) in increments.iter().enumerate() {
        if increment > 0 && !pending.is_empty() {
            for child in pending.drain(..) {
                tree.get_mut(child).position_increment = position;
                tree.add(phrase, child);
            }
        }
        position = position.wrapping_add(increment);
        pending.push(term_node(tree, index));
    }
    for child in pending {
        tree.get_mut(child).position_increment = position;
        tree.add(phrase, child);
    }
    phrase
}

/// `PhraseSlopQueryNodeProcessor`: a slop over anything but a phrase
/// gives way to its child.
struct PhraseSlop;

impl Processor for PhraseSlop {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if let Kind::Slop(_) = tree.kind(node)
            && let Some(child) = tree.first_child(node)
            && !matches!(tree.kind(child), Kind::TokenizedPhrase | Kind::MultiPhrase)
        {
            return Ok(child);
        }
        Ok(node)
    }
}

/// `BooleanQuery2ModifierNodeProcessor` with `AND`: nested boolean nodes
/// flattened into the outermost, each clause of an `AND` or of the
/// implicit list made required. Its walk visits children without `set`.
fn boolean_query_to_modifiers(tree: &mut Tree, root: NodeId) -> NodeId {
    modifier_walk(tree, root);
    root
}

/// `processIteration` of `BooleanQuery2ModifierNodeProcessor`.
fn modifier_walk(tree: &mut Tree, node: NodeId) {
    // preProcessNode.
    let parent = tree.parent_kind(node);
    let parent_is_boolean = parent.is_some_and(Kind::is_boolean);
    if tree.kind(node).is_boolean() {
        if parent_is_boolean {
            tree.get_mut(node).tag_remove = true;
        } else {
            tree.get_mut(node).tag_boolean_root = true;
        }
    } else if parent_is_boolean && matches!(parent, Some(Kind::And | Kind::Boolean)) {
        // `tagModifierButDoNotOverride`.
        if tree.kind(node).modifier().is_none() {
            tree.get_mut(node).tag_modifier = Some(Modifier::Req);
        }
    }
    for child in tree.children(node).unwrap_or_default() {
        modifier_walk(tree, child);
    }
    // postProcessNode.
    if tree.get(node).tag_boolean_root {
        let mut buffer = Vec::new();
        fill_children_buffer(tree, node, &mut buffer);
        tree.set(node, &buffer);
    }
}

/// `fillChildrenBufferAndApplyModifiery`.
fn fill_children_buffer(tree: &mut Tree, parent: NodeId, buffer: &mut Vec<NodeId>) {
    for node in tree.children(parent).unwrap_or_default() {
        if tree.get(node).tag_remove {
            fill_children_buffer(tree, node, buffer);
        } else if let Some(modifier) = tree.get(node).tag_modifier {
            // `applyModifier`.
            let applied = match tree.kind(node).modifier() {
                None => tree.parent_of(Kind::BooleanModifier(modifier), &[node]),
                Some(_) => node,
            };
            buffer.push(applied);
        } else {
            buffer.push(node);
        }
    }
}

/// `NoChildOptimizationQueryNodeProcessor`.
struct NoChildOptimization;

impl Processor for NoChildOptimization {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        let kind = tree.kind(node);
        if kind.is_boolean()
            || matches!(kind, Kind::Boost(_) | Kind::TokenizedPhrase)
            || kind.modifier().is_some()
        {
            let children = tree.children(node).unwrap_or_default();
            if children.iter().any(|&child| !tree.kind(child).is_deleted()) {
                return Ok(node);
            }
            return Ok(tree.new_node(Kind::MatchNoDocs, Vec::new(), Text::default()));
        }
        Ok(node)
    }
}

/// `RemoveDeletedQueryNodesProcessor`.
struct RemoveDeleted;

impl Processor for RemoveDeleted {
    fn order(&mut self, tree: &Tree, children: Vec<NodeId>) -> Vec<NodeId> {
        children
            .into_iter()
            .filter(|&child| !tree.kind(child).is_deleted())
            .collect()
    }

    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if let Some(children) = tree.children(node)
            && children.iter().all(|&child| tree.kind(child).is_deleted())
        {
            return Ok(tree.new_node(Kind::Deleted, Vec::new(), Text::default()));
        }
        Ok(node)
    }
}

/// `RemoveEmptyNonLeafQueryNodeProcessor`.
struct RemoveEmptyNonLeaf;

impl Processor for RemoveEmptyNonLeaf {
    fn order(&mut self, tree: &Tree, children: Vec<NodeId>) -> Vec<NodeId> {
        children
            .into_iter()
            .filter(|&child| tree.children(child).is_none_or(|grand| !grand.is_empty()))
            .collect()
    }
}

/// `BooleanSingleChildOptimizationQueryNodeProcessor`.
struct BooleanSingleChild;

impl Processor for BooleanSingleChild {
    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if tree.kind(node).is_boolean()
            && let Some(children) = tree.children(node)
            && let [child] = children[..]
        {
            let child_kind = tree.kind(child);
            if child_kind.modifier().is_none() || matches!(child_kind, Kind::BooleanModifier(_)) {
                return Ok(child);
            }
        }
        Ok(node)
    }
}

/// `DefaultPhraseSlopQueryNodeProcessor`: a phrase without a slop gets
/// slop zero; a slop node's children are not entered.
struct DefaultPhraseSlop;

impl Processor for DefaultPhraseSlop {
    fn skips_children(&self, tree: &Tree, node: NodeId) -> bool {
        matches!(tree.kind(node), Kind::Slop(_))
    }

    fn post(&mut self, tree: &mut Tree, node: NodeId) -> Result<NodeId, StandardParseError> {
        if matches!(tree.kind(node), Kind::TokenizedPhrase | Kind::MultiPhrase) {
            return Ok(tree.parent_of(Kind::Slop(0), &[node]));
        }
        Ok(node)
    }
}
