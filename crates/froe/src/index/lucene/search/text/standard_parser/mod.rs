//! The slice of `lucene-queryparser` 4.7.2's flexible standard query parser
//! that Oak's full-text conditions go through: `StandardSyntaxParser`, the
//! processor pipeline in order, term analysis with the definition's
//! analyzer, and the builders.
//!
//! QI §4.5.2, §4.5.5–§4.5.9 and §5.10 specify it; task 1350
//! (`port-the-standard-query-parser`) of plan 0013 ports it from the
//! Apache-licensed `org/apache/lucene/queryparser/flexible/` sources of
//! `lucene-queryparser-4.7.2` (the classes the image's `oak-lucene` bundle
//! embeds). [`parse`] is `LucenePropertyIndex.tokenToQuery(text, field,
//! analyzer)` after Oak's `rewriteQueryText`, which is its caller's
//! (task 1356): a `StandardQueryParser(analyzer)` with
//! `setAllowLeadingWildcard(true)` and `setDefaultOperator(AND)`.
//!
//! * `syntax` — `StandardSyntaxParser`: its token manager and grammar;
//! * `processors` — `StandardQueryNodeProcessorPipeline`, every processor
//!   in order, analysis included;
//! * `builders` — `StandardQueryTreeBuilder`;
//! * this module — the query-node tree the three share, with Java's
//!   parent bookkeeping, and `toQueryString`, which the too-many-clauses
//!   message quotes.
//!
//! # The node tree
//!
//! Lucene's nodes are objects with a parent pointer and a child list.
//! `QueryNodeImpl.removeFromParent` removes the node from a *copy* of its
//! parent's list, so it only clears the pointer: a node can sit in two
//! lists while pointing at one parent. Three processors and
//! `toQueryString` read parent pointers, so [`Tree`] keeps them exactly as
//! Java's `set`, `add` and `removeFromParent` leave them.

mod builders;
mod processors;
mod syntax;

use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException, equals_ignore_case};
use crate::index::lucene::search::api::Query;
use crate::java::to_lower_case;
use crate::java_number::float_to_string;

/// The bounds [`parse`] works under.
#[allow(
    dead_code,
    reason = "the full-text condition of task 1356 is its caller"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParserLimits {
    /// How deeply parentheses may nest before the text is refused with
    /// `R-query-stack-depth`. Java's recursive-descent parser overflows its
    /// thread stack at a depth froe cannot know; the parser turns that
    /// `StackOverflowError` into a parse failure, and whether it happens
    /// depends on the JVM, not the store (`SCOPE.md`). Each level costs
    /// froe at most six tree levels of recursion.
    pub(crate) nesting_depth: usize,
    /// `BooleanQuery.getMaxClauseCount()`: the image's
    /// `booleanClauseLimit`, 1024 (QI §4.5.2).
    pub(crate) max_clause_count: usize,
}

/// What `tokenToQuery` throws, or why froe refuses to answer.
#[allow(
    dead_code,
    reason = "the full-text condition of task 1356 is its caller"
)]
#[derive(Debug)]
pub(crate) enum StandardParseError {
    /// The exception Oak's `tokenToQuery` lets escape. A
    /// `QueryNodeException` arrives wrapped as Oak wraps it:
    /// `java.lang.RuntimeException` whose message is the parser
    /// exception's `toString()` (`KEY: localized message`), with that
    /// exception as its cause. Any other exception — the
    /// `ArrayIndexOutOfBoundsException` of lower-casing a dotted capital I,
    /// a custom analyzer's runtime exception — propagates as it is.
    Java(JavaException),
    /// The definition's custom analyzer did something whose outcome the
    /// consumer JVM decides (`AnalysisError::Unsupported` or
    /// `Undecidable`); its caller refuses by name.
    Refused(AnalysisError),
    /// Parentheses nested deeper than [`ParserLimits::nesting_depth`]:
    /// `R-query-stack-depth`.
    TooDeep {
        /// The bound that was passed.
        limit: usize,
    },
}

impl std::fmt::Display for StandardParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Java(exception) => write!(formatter, "{exception}"),
            Self::Refused(error) => write!(formatter, "{error}"),
            Self::TooDeep { limit } => write!(
                formatter,
                "R-query-stack-depth: a full-text query nested deeper than {limit}"
            ),
        }
    }
}

/// `StandardQueryParser(analyzer)` with Oak's two settings, then
/// `parse(text, field)` (QI §4.5.2): the query Lucene builds for `text`,
/// which the caller has already passed through `rewriteQueryText`.
///
/// `analyzer` is the definition's analyzer (`LuceneIndexDefinition
/// .getAnalyzer()`, QI §4.5.3), with its `maxFieldLength` cap.
#[allow(
    dead_code,
    reason = "the full-text condition of task 1356 is its caller"
)]
pub(crate) fn parse(
    text: &str,
    field: &str,
    analyzer: &Analyzer,
    limits: ParserLimits,
) -> Result<Query, StandardParseError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    parse_units(&units, field, analyzer, limits)
}

/// [`parse`] of a Java string's UTF-16 units, which may hold an unpaired
/// surrogate.
#[allow(
    dead_code,
    reason = "the full-text condition of task 1356 is its caller"
)]
pub(crate) fn parse_units(
    text: &[u16],
    field: &str,
    analyzer: &Analyzer,
    limits: ParserLimits,
) -> Result<Query, StandardParseError> {
    let field_units: Vec<u16> = field.encode_utf16().collect();
    parse_units_in(text, &field_units, analyzer, limits)
}

/// [`parse_units`] with the default field as Java's UTF-16 units, which
/// can hold an unpaired surrogate (a property name an `XPath` escape
/// made).
///
/// # Errors
///
/// As [`parse_units`].
pub(crate) fn parse_units_in(
    text: &[u16],
    field_units: &[u16],
    analyzer: &Analyzer,
    limits: ParserLimits,
) -> Result<Query, StandardParseError> {
    let field_units = field_units.to_vec();
    let mut tree = Tree::default();
    let root = syntax::parse(&mut tree, text, &field_units, limits.nesting_depth)?;
    let root = processors::run(&mut tree, root, analyzer)?;
    builders::build(&mut tree, root, limits.max_clause_count)
}

/// A node's index in its [`Tree`].
type NodeId = usize;

/// `ModifierQueryNode.Modifier`. No node of a standard parse carries
/// `MOD_NONE`: the grammar makes a modifier node only for `+`, `-` and
/// `NOT`, and the processors only for `MOD_REQ`, so the branches Lucene
/// keeps for it are not ported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Modifier {
    /// `MOD_NOT`.
    Not,
    /// `MOD_REQ`.
    Req,
}

/// The query-node classes the standard parser creates.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `FieldQueryNode`.
    Field,
    /// `QuotedFieldQueryNode`.
    Quoted,
    /// `FuzzyQueryNode`: `similarity` and `prefixLength`.
    Fuzzy(f32, i32),
    /// `WildcardQueryNode`.
    Wildcard,
    /// `PrefixWildcardQueryNode`.
    PrefixWildcard,
    /// `RegexpQueryNode`.
    Regexp,
    /// `BooleanQueryNode` itself: the implicit list of a `Query`.
    Boolean,
    /// `OrQueryNode`.
    Or,
    /// `AndQueryNode`.
    And,
    /// `StandardBooleanQueryNode`: the analyzer's groups, with
    /// `disableCoord`.
    StandardBoolean(bool),
    /// `ModifierQueryNode`.
    Modifier(Modifier),
    /// `BooleanModifierNode`.
    BooleanModifier(Modifier),
    /// `GroupQueryNode`.
    Group,
    /// `BoostQueryNode`.
    Boost(f32),
    /// `SlopQueryNode`.
    Slop(i32),
    /// `TermRangeQueryNode`: lower and upper inclusive.
    TermRange(bool, bool),
    /// `TokenizedPhraseQueryNode`.
    TokenizedPhrase,
    /// `MultiPhraseQueryNode`.
    MultiPhrase,
    /// `DeletedQueryNode`.
    Deleted,
    /// `NoTokenFoundQueryNode`.
    NoTokenFound,
    /// `MatchNoDocsQueryNode`.
    MatchNoDocs,
    /// `MatchAllDocsQueryNode`.
    MatchAll,
}

impl Kind {
    /// Whether the class is a leaf (`QueryNodeImpl.isLeaf`).
    const fn is_leaf(self) -> bool {
        !matches!(
            self,
            Self::Boolean
                | Self::Or
                | Self::And
                | Self::StandardBoolean(_)
                | Self::Modifier(_)
                | Self::BooleanModifier(_)
                | Self::Group
                | Self::Boost(_)
                | Self::Slop(_)
                | Self::TermRange(..)
                | Self::TokenizedPhrase
                | Self::MultiPhrase
        )
    }

    /// `instanceof FieldQueryNode`.
    const fn is_field(self) -> bool {
        matches!(
            self,
            Self::Field | Self::Quoted | Self::Fuzzy(..) | Self::Wildcard | Self::PrefixWildcard
        )
    }

    /// `instanceof BooleanQueryNode`.
    const fn is_boolean(self) -> bool {
        matches!(
            self,
            Self::Boolean | Self::Or | Self::And | Self::StandardBoolean(_)
        )
    }

    /// `instanceof ModifierQueryNode`, with the modifier.
    const fn modifier(self) -> Option<Modifier> {
        match self {
            Self::Modifier(modifier) | Self::BooleanModifier(modifier) => Some(modifier),
            _ => None,
        }
    }

    /// `instanceof DeletedQueryNode`.
    const fn is_deleted(self) -> bool {
        matches!(self, Self::Deleted | Self::NoTokenFound | Self::MatchNoDocs)
    }

    /// `instanceof WildcardQueryNode`.
    const fn is_wildcard(self) -> bool {
        matches!(self, Self::Wildcard | Self::PrefixWildcard)
    }
}

/// A node's text: a Java `CharSequence`, either an
/// `UnescapedCharSequence`, which remembers which characters were escaped,
/// or a plain `String` (`escaped` is `None`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Text {
    /// The UTF-16 units.
    units: Vec<u16>,
    /// `wasEscaped`, one flag per unit, for an `UnescapedCharSequence`.
    escaped: Option<Vec<bool>>,
}

impl Text {
    /// A plain `String`.
    fn plain(units: Vec<u16>) -> Self {
        Self {
            units,
            escaped: None,
        }
    }

    /// `UnescapedCharSequence.wasEscaped(text, index)`.
    fn was_escaped(&self, index: usize) -> bool {
        self.escaped
            .as_ref()
            .is_some_and(|flags| flags.get(index).copied().unwrap_or(false))
    }

    /// `UnescapedCharSequence.toLowerCase(text, locale)` under the image's
    /// `en_US`, which lower-cases as `Locale.ROOT` does. An
    /// `UnescapedCharSequence` keeps its old flags, copied with
    /// `System.arraycopy` over the *new* length — which throws when
    /// lower-casing grew the text (U+0130 becomes two units).
    fn to_lower_case(&self) -> Result<Self, StandardParseError> {
        let lowered = to_lower_case(&self.units);
        let Some(flags) = &self.escaped else {
            let escaped = Some(vec![false; lowered.len()]);
            return Ok(Self {
                units: lowered,
                escaped,
            });
        };
        if lowered.len() > flags.len() {
            // The message the image's JVM gives (oracle run of task 1350).
            return Err(StandardParseError::Java(
                JavaException::array_index_out_of_bounds(format!(
                    "arraycopy: last source index {} out of bounds for boolean[{}]",
                    lowered.len(),
                    flags.len()
                )),
            ));
        }
        let escaped = Some(flags[..lowered.len()].to_vec());
        Ok(Self {
            units: lowered,
            escaped,
        })
    }
}

/// One query node: its class and the state of the classes Oak can build.
#[derive(Clone, Debug)]
struct Node {
    /// The class.
    kind: Kind,
    /// `getParent()`.
    parent: Option<NodeId>,
    /// `clauses`: `None` for a leaf.
    clauses: Option<Vec<NodeId>>,
    /// `getField()` of a field, fuzzy, wildcard or regexp node.
    field: Vec<u16>,
    /// `getText()` of the same.
    text: Text,
    /// `FieldQueryNode.positionIncrement`, which the analyzer sets to a
    /// phrase position.
    position_increment: i32,
    /// `BooleanQuery2ModifierNodeProcessor`'s `remove` tag.
    tag_remove: bool,
    /// Its `booleanRoot` tag.
    tag_boolean_root: bool,
    /// Its `wrapWithModifier` tag.
    tag_modifier: Option<Modifier>,
    /// `QueryTreeBuilder`'s tag: the query built for the node.
    built: Option<Query>,
}

/// The nodes of one parse.
#[derive(Debug, Default)]
struct Tree {
    nodes: Vec<Node>,
}

/// `NLS.getLocalizedMessage(NODE_ACTION_NOT_SUPPORTED)`, which
/// `QueryNodeImpl.add` throws for a `null` child.
const NODE_ACTION_NOT_SUPPORTED: &str = "This node does not support this action.";

impl Tree {
    /// A new node of `kind`: a leaf with `field` and `text`, or an empty
    /// non-leaf (`allocate()`).
    fn new_node(&mut self, kind: Kind, field: Vec<u16>, text: Text) -> NodeId {
        self.nodes.push(Node {
            kind,
            parent: None,
            clauses: (!kind.is_leaf()).then(Vec::new),
            field,
            text,
            position_increment: 0,
            tag_remove: false,
            tag_boolean_root: false,
            tag_modifier: None,
            built: None,
        });
        self.nodes.len() - 1
    }

    /// A non-leaf node of `kind` over `children`: the constructors of the
    /// boolean, modifier, group, boost and slop nodes.
    fn parent_of(&mut self, kind: Kind, children: &[NodeId]) -> NodeId {
        let id = self.new_node(kind, Vec::new(), Text::default());
        self.set(id, children);
        id
    }

    /// The node.
    fn get(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    /// The node, mutably.
    fn get_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id]
    }

    /// The node's class.
    fn kind(&self, id: NodeId) -> Kind {
        self.nodes[id].kind
    }

    /// The class of the node's parent.
    fn parent_kind(&self, id: NodeId) -> Option<Kind> {
        self.nodes[id].parent.map(|parent| self.kind(parent))
    }

    /// `getChildren()`: a copy of the list, `None` for a leaf.
    fn children(&self, id: NodeId) -> Option<Vec<NodeId>> {
        self.nodes[id].clauses.clone()
    }

    /// The first child (`getChild()`), if any.
    fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id]
            .clauses
            .as_ref()
            .and_then(|clauses| clauses.first().copied())
    }

    /// `add(child)` on a non-leaf: append and point the child here.
    fn add(&mut self, id: NodeId, child: NodeId) {
        if let Some(clauses) = &mut self.nodes[id].clauses {
            clauses.push(child);
        }
        self.nodes[child].parent = Some(id);
    }

    /// `set(children)` on a non-leaf: every listed child and every old
    /// child leaves its parent (only its pointer is cleared), the list is
    /// cleared, and each listed child is added.
    fn set(&mut self, id: NodeId, children: &[NodeId]) {
        for &child in children {
            self.nodes[child].parent = None;
        }
        if let Some(existing) = self.nodes[id].clauses.take() {
            for child in existing {
                self.nodes[child].parent = None;
            }
        }
        self.nodes[id].clauses = Some(Vec::with_capacity(children.len()));
        for &child in children {
            self.add(id, child);
        }
    }
}

/// The exception a `QueryNodeException` becomes in Oak's
/// `tokenToQuery`: `new RuntimeException(e)`, whose message is
/// `e.toString()` — the message key, `": "`, and the localized message —
/// with the parser's exception as its cause, and `inner`, what the parser
/// caught (`StandardSyntaxParser.parse`'s `TokenMgrError`,
/// `BooleanQueryNodeBuilder`'s `TooManyClauses`), as that exception's.
fn query_node_exception_units(
    class_name: &str,
    key: &str,
    message: &[u16],
    inner: Option<JavaException>,
) -> StandardParseError {
    let mut cause = JavaException::with_units(class_name, message);
    if let Some(inner) = inner {
        cause = cause.caused_by(inner);
    }
    let mut wrapped: Vec<u16> = key.encode_utf16().collect();
    wrapped.extend(": ".encode_utf16());
    wrapped.extend_from_slice(message);
    StandardParseError::Java(
        JavaException::with_units("java.lang.RuntimeException", &wrapped).caused_by(cause),
    )
}

// ---------------------------------------------------------------------------
// `toQueryString(new EscapeQuerySyntaxImpl())`, which the too-many-clauses
// and conversion-error messages quote.

/// `EscapeQuerySyntax.Type`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EscapeType {
    /// `NORMAL`: a term.
    Normal,
    /// `STRING`: a quoted phrase.
    String,
}

/// `EscapeQuerySyntaxImpl.escapableTermChars`, in order.
const ESCAPABLE_TERM_CHARS: [u8; 15] = [
    b'"', b'<', b'>', b'=', b'!', b'(', b')', b'^', b'[', b'{', b':', b']', b'}', b'~', b'/',
];

/// `escapableWhiteChars`, in order.
const ESCAPABLE_WHITE_CHARS: [u16; 7] = [0x20, 0x09, 0x0a, 0x0d, 0x0c, 0x08, 0x3000];

/// `escapableWordTokens`.
const ESCAPABLE_WORDS: [&str; 8] = [
    "AND",
    "OR",
    "NOT",
    "TO",
    "WITHIN",
    "SENTENCE",
    "PARAGRAPH",
    "INORDER",
];

impl Tree {
    /// `node.toQueryString(new EscapeQuerySyntaxImpl())` as UTF-16 units.
    fn to_query_string(&self, id: NodeId) -> Result<Vec<u16>, StandardParseError> {
        let node = self.get(id);
        let mut out = Vec::new();
        match node.kind {
            Kind::Field | Kind::Quoted | Kind::Fuzzy(..) => {
                self.push_field(&mut out, id);
                let quoted = node.kind == Kind::Quoted;
                let kind = if quoted {
                    EscapeType::String
                } else {
                    EscapeType::Normal
                };
                let escaped = escape(&node.text, kind)?;
                if quoted {
                    out.push(u16::from(b'"'));
                    out.extend(escaped);
                    out.push(u16::from(b'"'));
                } else {
                    out.extend(escaped);
                }
                if let Kind::Fuzzy(similarity, _) = node.kind {
                    push_str(&mut out, "~");
                    push_str(&mut out, &float_to_string(similarity));
                }
            }
            Kind::Wildcard | Kind::PrefixWildcard => {
                self.push_field(&mut out, id);
                out.extend_from_slice(&node.text.units);
            }
            Kind::Regexp => {
                self.push_field(&mut out, id);
                push_str(&mut out, "/");
                out.extend_from_slice(&node.text.units);
                push_str(&mut out, "/");
            }
            Kind::Boolean | Kind::Or | Kind::And | Kind::StandardBoolean(_) => {
                self.push_boolean(&mut out, id)?;
            }
            Kind::Modifier(modifier) | Kind::BooleanModifier(modifier) => {
                self.push_modifier(&mut out, id, modifier)?;
            }
            Kind::Group => {
                if let Some(child) = self.first_child(id) {
                    push_str(&mut out, "( ");
                    out.extend(self.to_query_string(child)?);
                    push_str(&mut out, " )");
                }
            }
            Kind::Boost(value) => self.push_suffixed(&mut out, id, '^', &value_string(value))?,
            Kind::Slop(value) => {
                // `Float f = Float.valueOf(int)`: Java's widening conversion.
                #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float")]
                let value = value as f32;
                self.push_suffixed(&mut out, id, '~', &value_string(value))?;
            }
            Kind::TermRange(lower_inclusive, upper_inclusive) => {
                let children = self.children(id).unwrap_or_default();
                out.push(u16::from(if lower_inclusive { b'[' } else { b'{' }));
                out.extend(self.to_query_string(children[0])?);
                out.push(u16::from(b' '));
                out.extend(self.to_query_string(children[1])?);
                out.push(u16::from(if upper_inclusive { b']' } else { b'}' }));
            }
            Kind::TokenizedPhrase | Kind::MultiPhrase => {
                let children = self.children(id).unwrap_or_default();
                if !children.is_empty() {
                    let open = if node.kind == Kind::TokenizedPhrase {
                        "[TP["
                    } else {
                        "[MTP["
                    };
                    push_str(&mut out, open);
                    for (index, child) in children.into_iter().enumerate() {
                        if index > 0 {
                            push_str(&mut out, ",");
                        }
                        out.extend(self.to_query_string(child)?);
                    }
                    push_str(&mut out, "]]");
                }
            }
            Kind::NoTokenFound => push_str(&mut out, "[NTF]"),
            Kind::Deleted | Kind::MatchNoDocs => push_str(&mut out, "[DELETEDCHILD]"),
            Kind::MatchAll => push_str(&mut out, "*:*"),
        }
        Ok(out)
    }

    /// `field + ":"` unless the field is a default one
    /// (`QueryNodeImpl.isDefaultField`: `_plain`).
    fn push_field(&self, out: &mut Vec<u16>, id: NodeId) {
        let field = &self.get(id).field;
        if *field != "_plain".encode_utf16().collect::<Vec<_>>() {
            out.extend_from_slice(field);
            out.push(u16::from(b':'));
        }
    }

    /// A boolean node's children joined by its operator, in parentheses
    /// unless the node is a root or a group's child.
    fn push_boolean(&self, out: &mut Vec<u16>, id: NodeId) -> Result<(), StandardParseError> {
        let children = self.children(id).unwrap_or_default();
        if children.is_empty() {
            return Ok(());
        }
        let filler = match self.kind(id) {
            Kind::Or => " OR ",
            Kind::And => " AND ",
            _ => " ",
        };
        let mut inner = Vec::new();
        for (index, child) in children.into_iter().enumerate() {
            if index > 0 {
                push_str(&mut inner, filler);
            }
            inner.extend(self.to_query_string(child)?);
        }
        let bare = match self.get(id).parent {
            None => true,
            Some(parent) => self.kind(parent) == Kind::Group,
        };
        if bare {
            out.extend(inner);
        } else {
            push_str(out, "( ");
            out.extend(inner);
            push_str(out, " )");
        }
        Ok(())
    }

    /// `ModifierQueryNode.toQueryString`.
    fn push_modifier(
        &self,
        out: &mut Vec<u16>,
        id: NodeId,
        modifier: Modifier,
    ) -> Result<(), StandardParseError> {
        let Some(child) = self.first_child(id) else {
            return Ok(());
        };
        let child_kind = self.kind(child);
        let prefix = match (modifier, child_kind.is_boolean()) {
            (Modifier::Not, true) => "NOT ",
            (Modifier::Not, false) => "-",
            (Modifier::Req, _) => "+",
        };
        let parenthesized = child_kind.modifier().is_some();
        push_str(out, prefix);
        if parenthesized {
            push_str(out, "(");
        }
        out.extend(self.to_query_string(child)?);
        if parenthesized {
            push_str(out, ")");
        }
        Ok(())
    }

    /// The child's text, `marker` and the value (`BoostQueryNode`,
    /// `SlopQueryNode`); nothing without a child.
    fn push_suffixed(
        &self,
        out: &mut Vec<u16>,
        id: NodeId,
        marker: char,
        value: &str,
    ) -> Result<(), StandardParseError> {
        if let Some(child) = self.first_child(id) {
            out.extend(self.to_query_string(child)?);
            out.push(marker as u16);
            push_str(out, value);
        }
        Ok(())
    }
}

/// Appends a string's UTF-16 units.
fn push_str(out: &mut Vec<u16>, text: &str) {
    out.extend(text.encode_utf16());
}

/// `getValueString()` of a boost or slop: `Float f = value`, then
/// `"" + f.longValue()` when `f == f.longValue()`, else `Float.toString`.
#[expect(
    clippy::float_cmp,
    clippy::cast_precision_loss,
    reason = "Java compares the float with its long value converted back"
)]
fn value_string(value: f32) -> String {
    let long = value as i64;
    if value == long as f32 {
        long.to_string()
    } else {
        float_to_string(value)
    }
}

/// `EscapeQuerySyntaxImpl.escape(text, Locale.getDefault(), type)`.
fn escape(text: &Text, kind: EscapeType) -> Result<Vec<u16>, StandardParseError> {
    if text.units.is_empty() {
        return Ok(Vec::new());
    }
    // `toStringEscaped(wildcardChars)`: a backslash is doubled, and an
    // escaped `*` or `?` gets its backslash back.
    let mut buffer = Vec::with_capacity(text.units.len());
    for (index, &unit) in text.units.iter().enumerate() {
        if unit == u16::from(b'\\')
            || ((unit == u16::from(b'*') || unit == u16::from(b'?')) && text.was_escaped(index))
        {
            buffer.push(u16::from(b'\\'));
        }
        buffer.push(unit);
    }
    if kind == EscapeType::String {
        // `escapeQuoted` loops over `escapableQuotedChars` but indexes
        // `escapableTermChars`, whose first entry is the same `"`.
        return replace_ignore_case(&buffer, u16::from(b'"'));
    }
    for &unit in &ESCAPABLE_TERM_CHARS {
        buffer = replace_ignore_case(&buffer, u16::from(unit))?;
    }
    if matches!(buffer.first(), Some(&unit) if unit == u16::from(b'+') || unit == u16::from(b'-') || unit == u16::from(b'@'))
    {
        buffer.insert(0, u16::from(b'\\'));
    }
    for &unit in &ESCAPABLE_WHITE_CHARS {
        buffer = replace_ignore_case(&buffer, unit)?;
    }
    let text = String::from_utf16_lossy(&buffer);
    if ESCAPABLE_WORDS
        .iter()
        .any(|word| equals_ignore_case(word, &text))
    {
        buffer.insert(0, u16::from(b'\\'));
    }
    Ok(buffer)
}

/// `EscapeQuerySyntaxImpl.replaceIgnoreCase(string, sequence1, "\\",
/// locale)` for a one-unit `sequence1`: a backslash before every
/// occurrence. Occurrences are found in the *lower-cased* string but cut
/// from the original, so a text that lower-casing lengthens is cut at the
/// wrong places, and past its end with `String.substring`'s exception.
fn replace_ignore_case(string: &[u16], first: u16) -> Result<Vec<u16>, StandardParseError> {
    let count = string.len();
    let lowered = to_lower_case(string);
    let mut result: Vec<u16> = Vec::new();
    let (mut start, mut copy_start) = (0, 0);
    while start < count {
        let Some(found) = lowered
            .get(start..)
            .and_then(|rest| rest.iter().position(|&unit| unit == first))
            .map(|offset| start + offset)
        else {
            break;
        };
        result.extend_from_slice(substring(string, copy_start, found)?);
        result.push(u16::from(b'\\'));
        result.extend_from_slice(substring(string, found, found + 1)?);
        copy_start = found + 1;
        start = copy_start;
    }
    if result.is_empty() && copy_start == 0 {
        return Ok(string.to_vec());
    }
    result.extend_from_slice(substring(string, copy_start, count)?);
    Ok(result)
}

/// `String.substring(begin, end)` of the original text at an index
/// found in its lower-cased copy. Only a text that lower-casing lengthens
/// (U+0130) can put it out of bounds, always past the end (`begin <= end`
/// holds at every call), and the `StringIndexOutOfBoundsException` escapes
/// unwrapped with the image's text `Range [<begin>, <end>) out of bounds
/// for length <length>` (QI §4.5.2, observed in the image by task 1318,
/// `crates/froe-cli/tests/interop/query/oracle.rs` `escape_texts`).
fn substring(string: &[u16], begin: usize, end: usize) -> Result<&[u16], StandardParseError> {
    string.get(begin..end).ok_or_else(|| {
        StandardParseError::Java(JavaException::new(
            "java.lang.StringIndexOutOfBoundsException",
            format!(
                "Range [{begin}, {end}) out of bounds for length {}",
                string.len()
            ),
        ))
    })
}

#[cfg(test)]
mod tests;
