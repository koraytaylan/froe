//! The operands of one row: `SelectorImpl.currentOakProperty` (relative
//! names, `*` aggregation, the pseudo-properties an index row answers),
//! every `DynamicOperandImpl.currentProperty()` and every
//! `StaticOperandImpl.currentValue()` (QL §11.4, §12.2, QE §4.5), from
//! `oak-core` `query/ast/SelectorImpl.java`, `PropertyValueImpl.java`,
//! `LengthImpl.java`, `NodeNameImpl.java`, `NodeLocalNameImpl.java`,
//! `PathImpl.java`, `FullTextSearchScoreImpl.java`, `LowerCaseImpl.java`,
//! `UpperCaseImpl.java`, `CoalesceImpl.java`, `FirstImpl.java`,
//! `LiteralImpl.java`, `BindVariableValueImpl.java` and `oak-commons`
//! `PathUtils.java` (Apache Jackrabbit Oak 1.90.0, read at the tag).
//!
//! Names and paths in the tree are as written; a property named by the
//! statement is read through [`Evaluator::current_named_property`]
//! (`SelectorImpl.currentProperty`, which normalises first), an Oak name
//! through [`Evaluator::current_oak_property`].
//!
//! A value carries its [`Origin`]: a row's property is a
//! `SegmentPropertyState`, everything Oak builds on the way (functions,
//! conversions, the `*` aggregate, index columns, literals) is in memory.
//! The two answer `getValue(DATE)`, a single read of an array and `size()`
//! differently.

use crate::query::QueryError;
use crate::query::model::ast::{DynamicOperand, StaticOperand};
use crate::query::model::index_api::RowView;
use crate::query::model::values::conversion::{
    BinaryContent, ILLEGAL_ARGUMENT, NULL_POINTER, Origin, ValueError, bytes, cast, text,
};
use crate::query::model::values::{BinaryReference, JavaText, PropertyType, PropertyValue, Value};

use super::Evaluator;

/// `QueryConstants.JCR_PATH`.
pub(crate) const JCR_PATH: &str = "jcr:path";
/// `QueryConstants.JCR_SCORE`.
pub(crate) const JCR_SCORE: &str = "jcr:score";
/// `QueryConstants.REP_EXCERPT`.
const REP_EXCERPT: &str = "rep:excerpt";
/// `QueryConstants.REP_FACET`.
const REP_FACET: &str = "rep:facet";
/// `QueryConstants.OAK_SCORE_EXPLANATION`.
const OAK_SCORE_EXPLANATION: &str = "oak:scoreExplanation";
/// `QueryConstants.REP_SPELLCHECK`.
const REP_SPELLCHECK: &str = "rep:spellcheck()";
/// `QueryConstants.REP_SUGGEST`.
const REP_SUGGEST: &str = "rep:suggest()";

/// The helpful `NullPointerException` of `t.getProperty(name)` on the
/// `null` tree a virtual row's `..` past the root leaves.
const NULL_TREE: &str = "Cannot invoke \"org.apache.jackrabbit.oak.api.Tree.getProperty(String)\" because \"t\" is null";

/// A value and the family of property states Oak holds it in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Current {
    /// The value.
    pub(crate) value: PropertyValue,
    /// Where Oak holds it.
    pub(crate) origin: Origin,
}

impl Current {
    /// A value Oak builds in memory.
    pub(crate) fn memory(value: PropertyValue) -> Self {
        Self {
            value,
            origin: Origin::Memory,
        }
    }

    /// A row's stored property.
    pub(crate) fn segment(value: PropertyValue) -> Self {
        Self {
            value,
            origin: Origin::Segment,
        }
    }
}

/// The session's tree under a row, beyond [`RowView`]: what
/// `currentOakProperty`, `PropertyInexistenceImpl` and the full-text
/// evaluation read through `Tree`.
///
/// Paths are absolute Oak paths. A node "exists" as a session `Tree`
/// does for the administrative session: the node is stored and no element
/// of its path is hidden (starts with `:`). Properties are the tree's
/// visible properties (hidden `:…` ones excluded), as stored
/// (`Origin::Segment`).
///
/// `run-the-engine` (task 1332) implements it over the store; its
/// [`RowView::property`] is [`Evaluator::current_oak_property`] over the
/// same row.
pub(crate) trait RowNodes: RowView {
    /// `isVirtualRow()` of the selector's current index row (spellcheck,
    /// suggest; QE §4.5).
    fn is_virtual_row(&self, selector: usize) -> bool;
    /// `Tree.exists()` of the node at `path`.
    fn node_exists(&self, path: &str) -> Result<bool, QueryError>;
    /// `Tree.getProperty(name)` of the existing node at `path`.
    fn node_property(&self, path: &str, name: &str) -> Result<Option<PropertyValue>, QueryError>;
    /// `Tree.getProperties()` of the existing node at `path`, in the
    /// tree's order.
    fn node_properties(&self, path: &str) -> Result<Vec<PropertyValue>, QueryError>;
    /// The absolute paths of `Tree.getChildren()` of the existing node at
    /// `path`, in the tree's order.
    fn child_paths(&self, path: &str) -> Result<Vec<String>, QueryError>;
}

/// `PathUtils.getAncestorPath(path, 1)` (`getParentPath`) of a non-null
/// path: itself for `""` and `/`, `/` for a top-level path, `""` for a
/// relative name.
pub(crate) fn parent_path(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return path;
    }
    match path.rfind('/') {
        Some(0) => "/",
        Some(position) => &path[..position],
        None => "",
    }
}

/// `PathUtils.getName(path)` of a non-null path: `""` for `""` and `/`.
pub(crate) fn path_name(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return "";
    }
    path.rfind('/')
        .map_or(path, |position| &path[position + 1..])
}

/// `PathUtils.elements(path)`: the segments after a leading `/`, split at
/// every `/` (an empty segment between two kept; a trailing `/` ends).
pub(crate) fn path_elements(path: &str) -> Vec<&str> {
    let mut elements = Vec::new();
    let mut position = usize::from(path.starts_with('/'));
    while position < path.len() {
        if let Some(offset) = path[position..].find('/') {
            elements.push(&path[position..position + offset]);
            position += offset + 1;
        } else {
            elements.push(&path[position..]);
            position = path.len();
        }
    }
    elements
}

/// `NodeStateUtils.isHiddenPath(path)`.
pub(crate) fn is_hidden_path(path: &str) -> bool {
    path.starts_with(':') || path.contains("/:")
}

/// The helpful `NullPointerException` of a `String` method called on a
/// `null` named `what` (`"path"`, `"p1"`, …).
pub(crate) fn null_string(method: &str, what: &str) -> QueryError {
    QueryError::new(
        NULL_POINTER,
        format!("Cannot invoke \"String.{method}\" because \"{what}\" is null"),
    )
}

/// `Tree.getChild(name)`: the child's path. An empty name (from `a//b`)
/// names no node, which [`Walk::exists`] knows.
fn child_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// A `Tree` reached by walking: its path, `None` for Oak's `null` tree.
type Tree = Option<String>;

/// The tree walks `SelectorImpl` and `PropertyInexistenceImpl` make.
pub(crate) struct Walk<'r> {
    /// The row.
    pub(crate) row: &'r dyn RowNodes,
}

impl Walk<'_> {
    /// `t != null && t.exists()`.
    pub(crate) fn exists(&self, tree: &Tree) -> Result<bool, QueryError> {
        match tree {
            None => Ok(false),
            // `getChild("")` and a hidden element name no visible node.
            Some(path) if path.contains("//") || (path.len() > 1 && path.ends_with('/')) => {
                Ok(false)
            }
            Some(path) if is_hidden_path(path) => Ok(false),
            Some(path) => self.row.node_exists(path),
        }
    }

    /// One step of a relative walk: `..` (the root's parent is `null`),
    /// `.`, or a child.
    pub(crate) fn step(tree: &str, element: &str) -> Tree {
        match element {
            ".." => (tree != "/").then(|| parent_path(tree).to_owned()),
            "." => Some(tree.to_owned()),
            child => Some(child_path(tree, child)),
        }
    }

    /// `currentTree()`: `getTree(currentPath())`, `null` without a current
    /// row or for a hidden path.
    pub(crate) fn current_tree(&self, selector: usize) -> Tree {
        self.row
            .selector_path(selector)
            .filter(|path| !is_hidden_path(path))
            .map(str::to_owned)
    }
}

impl Evaluator<'_> {
    /// `SelectorImpl.currentOakProperty(name, propertyType)`: the property
    /// `name` (possibly relative, possibly with `*` segments) of the
    /// selector's node, or the pseudo-property an index row answers; only
    /// a value of `property_type` when one is given (`PROPERTY(…)`).
    ///
    /// # Errors
    ///
    /// A failed store read, or the `NullPointerException` of a virtual
    /// row walked past the root.
    pub(crate) fn current_oak_property(
        &self,
        row: &dyn RowNodes,
        selector: usize,
        name: &str,
        property_type: Option<PropertyType>,
    ) -> Result<Option<Current>, QueryError> {
        let walk = Walk { row };
        if name.contains('*') {
            return self.aggregate(&walk, selector, name, property_type);
        }
        let relative = !name.starts_with("rep:facet(")
            && !name.starts_with("rep:excerpt(")
            && name.contains('/');
        let mut tree = walk.current_tree(selector);
        let mut name = name;
        if relative {
            for element in path_elements(parent_path(name)) {
                let Some(at) = tree else {
                    return Ok(None);
                };
                tree = Walk::step(&at, element);
            }
            name = path_name(name);
        }
        Self::property_at(&walk, selector, &tree, name, property_type)
    }

    /// `currentOakProperty(Tree t, name, propertyType)`.
    fn property_at(
        walk: &Walk<'_>,
        selector: usize,
        tree: &Tree,
        name: &str,
        property_type: Option<PropertyType>,
    ) -> Result<Option<Current>, QueryError> {
        let exists = walk.exists(tree)?;
        if !exists && !walk.row.is_virtual_row(selector) {
            return Ok(None);
        }
        let index_column = name == JCR_SCORE
            || name == REP_EXCERPT
            || name.starts_with("rep:excerpt(")
            || name == OAK_SCORE_EXPLANATION
            || name == REP_SPELLCHECK
            || name == REP_SUGGEST
            || name.starts_with("rep:facet(");
        let result = if name == JCR_PATH {
            walk.row.selector_path(selector).map(|path| {
                Current::memory(PropertyValue::single(
                    PropertyType::String,
                    Value::String(path.into()),
                ))
            })
        } else if index_column {
            walk.row
                .index_column(selector, name)?
                .cloned()
                .map(Current::memory)
        } else {
            match tree {
                None => return Err(QueryError::new(NULL_POINTER, NULL_TREE)),
                Some(path) if exists => walk.row.node_property(path, name)?.map(Current::segment),
                Some(_) => None,
            }
        };
        Ok(result.filter(|current| {
            property_type.is_none_or(|wanted| current.value.property_type == wanted)
        }))
    }

    /// The `*` case of `currentOakProperty`: every matching property
    /// (`readOakProperties`) merged into one in-memory value — the one
    /// value as it is; values of one `Type` (array-ness included) into an
    /// array of that type; otherwise (or when all are single STRINGs)
    /// every value's STRING read into a STRING array.
    fn aggregate(
        &self,
        walk: &Walk<'_>,
        selector: usize,
        name: &str,
        property_type: Option<PropertyType>,
    ) -> Result<Option<Current>, QueryError> {
        let mut list = Self::read_oak_properties(walk, selector, name, property_type)?;
        if list.len() <= 1 {
            return Ok(list.pop());
        }
        let kind = |current: &Current| (current.value.property_type, current.value.is_array);
        let first = kind(&list[0]);
        let mixed = list.iter().any(|current| kind(current) != first);
        let mut values = Vec::new();
        if mixed || first == (PropertyType::String, false) {
            for current in &list {
                values.extend(
                    current
                        .value
                        .values_as(PropertyType::String, current.origin, self.binaries)
                        .map_err(ValueError::into_query_error)?,
                );
            }
            return Ok(Some(Current::memory(PropertyValue::array(
                PropertyType::String,
                values,
            ))));
        }
        for current in list {
            values.extend(current.value.values);
        }
        Ok(Some(Current::memory(PropertyValue::array(first.0, values))))
    }

    /// `readOakProperties(target, currentTree(), name, propertyType)`:
    /// depth first, children in tree order. Oak recurses once per `*`
    /// segment; froe keeps the pending subtrees on a heap stack, which
    /// visits them in the same order.
    fn read_oak_properties(
        walk: &Walk<'_>,
        selector: usize,
        name: &str,
        property_type: Option<PropertyType>,
    ) -> Result<Vec<Current>, QueryError> {
        let mut target = Vec::new();
        let mut pending: Vec<(Tree, &str)> = vec![(walk.current_tree(selector), name)];
        'subtrees: while let Some((mut tree, mut rest)) = pending.pop() {
            loop {
                if !walk.exists(&tree)? {
                    continue 'subtrees;
                }
                let Some(at) = tree.as_deref() else {
                    continue 'subtrees;
                };
                let Some(slash) = rest.find('/') else {
                    break;
                };
                let element = &rest[..slash];
                rest = &rest[slash + 1..];
                if element == "*" {
                    let children = walk.row.child_paths(at)?;
                    pending.extend(children.into_iter().rev().map(|child| (Some(child), rest)));
                    continue 'subtrees;
                }
                tree = Walk::step(at, element);
            }
            if rest == "*" {
                let Some(at) = tree.as_deref() else {
                    continue;
                };
                for property in walk.row.node_properties(at)? {
                    if property_type.is_none_or(|wanted| property.property_type == wanted) {
                        target.push(Current::segment(property));
                    }
                }
            } else if let Some(value) =
                Self::property_at(walk, selector, &tree, rest, property_type)?
            {
                target.push(value);
            }
        }
        Ok(target)
    }

    /// `DynamicOperandImpl.currentProperty()` (QL §4.8, §11.3, §12.2);
    /// `None` is Oak's `null`.
    ///
    /// # Errors
    ///
    /// `LENGTH` of a multi-valued property (`IllegalArgumentException`),
    /// a value read Oak cannot make, an unknown selector, or a failed
    /// store read.
    pub(crate) fn current_property(
        &self,
        operand: &DynamicOperand,
        row: &dyn RowNodes,
    ) -> Result<Option<Current>, QueryError> {
        let string = |text: String| {
            Some(Current::memory(PropertyValue::single(
                PropertyType::String,
                Value::String(text.into()),
            )))
        };
        Ok(match operand {
            DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                property_type,
            } => {
                let selector = self.selector(selector_name)?;
                self.current_named_property(row, selector, property_name, *property_type)?
            }
            DynamicOperand::Length(inner) => match self.current_property(inner, row)? {
                None => None,
                Some(current) if current.value.is_array => {
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT,
                        "LENGTH(x) on multi-valued property is not supported",
                    ));
                }
                Some(current) => Some(Current::memory(PropertyValue::single(
                    PropertyType::Long,
                    Value::Long(
                        size(&current, self.binaries).map_err(ValueError::into_query_error)?,
                    ),
                ))),
            },
            DynamicOperand::NodeName(selector_name) => row
                .selector_path(self.selector(selector_name)?)
                .map(|path| {
                    Current::memory(PropertyValue::single(
                        PropertyType::Name,
                        Value::String(path_name(path).into()),
                    ))
                }),
            DynamicOperand::NodeLocalName(selector_name) => {
                match row.selector_path(self.selector(selector_name)?) {
                    None => None,
                    Some(path) => {
                        let name = path_name(path);
                        string(
                            name.find(':')
                                .map_or(name, |colon| &name[colon + 1..])
                                .to_owned(),
                        )
                    }
                }
            }
            DynamicOperand::Path(selector_name) => row
                .selector_path(self.selector(selector_name)?)
                .and_then(|path| string(path.to_owned())),
            DynamicOperand::Score(selector_name) => {
                let selector = self.selector(selector_name)?;
                Some(
                    self.current_oak_property(row, selector, JCR_SCORE, None)?
                        .unwrap_or_else(|| {
                            Current::memory(PropertyValue::single(
                                PropertyType::Double,
                                Value::Double(0.0),
                            ))
                        }),
                )
            }
            DynamicOperand::LowerCase(inner) => {
                self.map_case(inner, row, crate::java::to_lower_case)?
            }
            DynamicOperand::UpperCase(inner) => self.map_case(inner, row, java_upper_case_units)?,
            DynamicOperand::Coalesce(first, second) => match self.current_property(first, row)? {
                Some(current) => Some(current),
                None => self.current_property(second, row)?,
            },
            DynamicOperand::First(inner) => match self.current_property(inner, row)? {
                Some(current) if current.value.is_array => {
                    if current.value.count() == 0 {
                        None
                    } else {
                        let first = current
                            .value
                            .value_at(0, PropertyType::String, current.origin, self.binaries)
                            .map_err(ValueError::into_query_error)?;
                        Some(Current::memory(PropertyValue::single(
                            PropertyType::String,
                            first,
                        )))
                    }
                }
                other => other,
            },
        })
    }

    /// `LOWER`/`UPPER`: the STRING read(s) mapped, a STRING array for an
    /// array (`p.getType().isArray()`).
    fn map_case(
        &self,
        inner: &DynamicOperand,
        row: &dyn RowNodes,
        map: fn(&[u16]) -> Vec<u16>,
    ) -> Result<Option<Current>, QueryError> {
        let Some(current) = self.current_property(inner, row)? else {
            return Ok(None);
        };
        let mapped = |value: Value| match value {
            Value::String(text) => Value::String(JavaText::from_units(&map(&text.units()))),
            other => other,
        };
        let value = if current.value.is_array {
            let values = current
                .value
                .values_as(PropertyType::String, current.origin, self.binaries)
                .map_err(ValueError::into_query_error)?;
            PropertyValue::array(
                PropertyType::String,
                values.into_iter().map(mapped).collect(),
            )
        } else {
            let value = current
                .value
                .value_as(PropertyType::String, current.origin, self.binaries)
                .map_err(ValueError::into_query_error)?;
            PropertyValue::single(PropertyType::String, mapped(value))
        };
        Ok(Some(Current::memory(value)))
    }

    /// `StaticOperandImpl.currentValue()`: a literal, a bind value
    /// (`QueryImpl.getBindVariableValue`) or a pending `CAST`; in memory.
    ///
    /// # Errors
    ///
    /// `IllegalArgumentException("Bind variable value not set: …")`, or
    /// the cast's conversion failure.
    pub(crate) fn static_value(
        &self,
        operand: &StaticOperand,
    ) -> Result<PropertyValue, QueryError> {
        match operand {
            StaticOperand::Literal(value) => Ok(value.clone()),
            StaticOperand::BindVariable(name) => self
                .bindings
                .iter()
                .rev()
                .find(|(bound, _)| bound == name)
                .map(|(_, value)| value.clone())
                .ok_or_else(|| {
                    QueryError::new(
                        ILLEGAL_ARGUMENT,
                        format!("Bind variable value not set: {name}"),
                    )
                }),
            StaticOperand::Cast { value, target } => {
                cast(value, *target).map_err(ValueError::into_query_error)
            }
        }
    }
}

/// `PropertyValue.size()` of a single value: a binary's length; else a
/// stored value's record length (`Segment.readLength`, the UTF-8 byte
/// count, `docs/analysis/node-layer.md` §2) or an in-memory value's
/// `getValue(STRING).length()` (UTF-16 units, `SinglePropertyState`).
fn size(current: &Current, binaries: &dyn BinaryContent) -> Result<i64, ValueError> {
    let Some(value) = current.value.values.first() else {
        return Ok(0);
    };
    let length = if current.value.property_type == PropertyType::Binary {
        match value {
            Value::Binary(
                binary @ (BinaryReference::Stored(_) | BinaryReference::StoredExternal { .. }),
            ) => {
                let stored = binary.stored().expect("a stored binary");
                binaries.length(&stored).map_err(ValueError::Read)?
            }
            other => bytes(other, binaries)?.len() as u64,
        }
    } else {
        let text = text(value, binaries)?;
        match current.origin {
            // A stored string's UTF-8 length: it holds no unpaired
            // surrogate.
            Origin::Segment => text.lossy().len() as u64,
            Origin::Memory => text.len_utf16() as u64,
        }
    };
    Ok(i64::try_from(length).unwrap_or(i64::MAX))
}

/// `String.toLowerCase()` in the image's default locale, `en-US`
/// (QE §1.4).
pub(crate) fn java_lower_case(text: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&crate::java::to_lower_case(&units))
}

/// `String.toUpperCase()` in `en-US` (QE §1.4): the full special mappings
/// (`ß` to `SS`), else `Character.toUpperCase(int)`.
#[cfg(test)]
fn java_upper_case(text: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&java_upper_case_units(&units))
}

/// [`java_upper_case`] over UTF-16 units: an unpaired surrogate is a code
/// point of its own, which no case mapping changes (`String.toUpperCase`
/// reads the string by code point).
fn java_upper_case_units(units: &[u16]) -> Vec<u16> {
    let points: Vec<u32> = char::decode_utf16(units.iter().copied())
        .map(|decoded| {
            decoded.map_or_else(|error| u32::from(error.unpaired_surrogate()), u32::from)
        })
        .collect();
    let mut out = Vec::with_capacity(units.len());
    for point in crate::regex::to_upper_case_full(&points) {
        match char::from_u32(point) {
            Some(character) => out.extend_from_slice(character.encode_utf16(&mut [0; 2])),
            // An unpaired surrogate, unchanged.
            None => out.push(u16::try_from(point).unwrap_or(0xFFFD)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::joins::test_row::{TestRow, long, string, strings, with};
    use super::super::tests::{compare, holds, on, property as own};
    use super::*;
    use crate::query::model::ast::Operator;
    use crate::query::model::settings::Settings;

    fn property(selector: &str, name: &str) -> DynamicOperand {
        DynamicOperand::PropertyValue {
            selector_name: selector.into(),
            property_name: name.into(),
            property_type: None,
        }
    }

    /// The operand's value on the row, or the error's `class: message`.
    fn value(row: &TestRow, operand: &DynamicOperand) -> Result<Option<PropertyValue>, String> {
        with(&["s", "t"], &[], &Settings::IMAGE, |evaluator| {
            evaluator
                .current_property(operand, row)
                .map(|current| current.map(|current| current.value))
                .map_err(|error| format!("{}: {}", error.java_class, error.message.lossy()))
        })
    }

    #[test]
    fn paths_split_and_join_as_path_utils_does() {
        assert_eq!(parent_path("/a/b"), "/a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(parent_path("a"), "");
        assert_eq!(path_name("/a/b"), "b");
        assert_eq!(path_name("/"), "");
        assert_eq!(path_elements("/a//b/"), ["a", "", "b"]);
        assert_eq!(path_elements("../x"), ["..", "x"]);
        assert!(path_elements("").is_empty());
        assert!(is_hidden_path("/a/:b") && is_hidden_path(":x") && !is_hidden_path("/a:b"));
    }

    /// QL §14 #16 and §11.4: relative names walk `..`, `.` and children;
    /// a missing node or the root's parent reads as null.
    #[test]
    fn relative_properties_walk_the_tree() {
        let row = TestRow::s1(&[Some("/content/t/a")]);
        let at = |name| value(&row, &property("s", name));
        assert_eq!(at("jcr:content/title"), Ok(Some(string("inner"))));
        assert_eq!(at("./jcr:content/../p"), Ok(Some(string("a"))));
        assert_eq!(
            at("x/../p"),
            Ok(Some(string("a"))),
            "no existence check mid-walk"
        );
        assert_eq!(at("../b/tags"), Ok(Some(strings(&["x", "y"]))));
        assert_eq!(at("nope/title"), Ok(None));
        assert_eq!(at("../../../../../p"), Ok(None));
        assert_eq!(at("missing"), Ok(None));
        let outer = TestRow::s1(&[None]);
        assert_eq!(value(&outer, &property("s", "p")), Ok(None));
    }

    /// QL §12.2: `jcr:path`, the index columns and `SCORE()`.
    #[test]
    fn pseudo_properties_read_the_row_and_the_index() {
        let mut row = TestRow::s1(&[Some("/content/t/a")]);
        let at = |row: &TestRow, name| value(row, &property("s", name));
        assert_eq!(at(&row, "jcr:path"), Ok(Some(string("/content/t/a"))));
        assert_eq!(
            at(&row, "jcr:content/jcr:path"),
            Ok(Some(string("/content/t/a")))
        );
        assert_eq!(at(&row, "jcr:score"), Ok(None));
        let score = DynamicOperand::Score("s".into());
        let zero = PropertyValue::single(PropertyType::Double, Value::Double(0.0));
        assert_eq!(value(&row, &score), Ok(Some(zero)));
        let half = PropertyValue::single(PropertyType::Double, Value::Double(0.5));
        row.columns.push((0, "jcr:score".into(), half.clone()));
        row.columns
            .push((0, "rep:excerpt(.)".into(), string("<b>x</b>")));
        assert_eq!(value(&row, &score), Ok(Some(half)));
        assert_eq!(at(&row, "rep:excerpt(.)"), Ok(Some(string("<b>x</b>"))));
        // A virtual row reads index columns even off the tree; a real
        // property of the root's parent is Oak's `NullPointerException`.
        row.virtual_row = true;
        assert_eq!(at(&row, "nope/jcr:score").map(|v| v.is_some()), Ok(true));
        assert_eq!(
            at(&row, "../../../../p"),
            Err(format!("java.lang.NullPointerException: {NULL_TREE}"))
        );
    }

    /// QL §11.4: `*` collects every property below, merged to one value.
    #[test]
    fn asterisks_aggregate_in_tree_order() {
        let row = TestRow::s1(&[Some("/content/t/a"), Some("/content/t")]);
        let typed = |name: &str, property_type| DynamicOperand::PropertyValue {
            selector_name: "s".into(),
            property_name: name.into(),
            property_type: Some(property_type),
        };
        let mixed = strings(&["a", "1", "2020-01-01T00:00:00.000Z"]);
        assert_eq!(value(&row, &property("s", "*")), Ok(Some(mixed)));
        assert_eq!(
            value(&row, &typed("*", PropertyType::Long)),
            Ok(Some(long(1)))
        );
        assert_eq!(value(&row, &typed("*", PropertyType::Name)), Ok(None));
        // Children in tree order; one LONG per child → a LONG array.
        let longs = PropertyValue::array(
            PropertyType::Long,
            vec![Value::Long(1), Value::Long(2), Value::Long(10)],
        );
        assert_eq!(value(&row, &property("t", "*/n")), Ok(Some(longs)));
        // Single STRINGs and a STRING array: their STRING reads.
        let p = strings(&["a", "b", "c", "a", "c", "é"]);
        assert_eq!(value(&row, &property("t", "*/p")), Ok(Some(p)));
        assert_eq!(
            value(&row, &property("t", "*/title")),
            Ok(Some(string("Hello World")))
        );
        assert_eq!(
            value(&row, &property("t", "*/*/title")),
            Ok(Some(string("inner")))
        );
    }

    /// QL §11.3, §14 #15: `LENGTH` counts UTF-8 bytes of a stored value,
    /// UTF-16 units of an in-memory one, and fails on an array.
    #[test]
    fn length_follows_the_state_that_holds_the_value() {
        let row = TestRow::s1(&[Some("/content/t/é")]);
        let length = |operand| DynamicOperand::Length(Box::new(operand));
        assert_eq!(value(&row, &length(property("s", "p"))), Ok(Some(long(2))));
        let lower = DynamicOperand::LowerCase(Box::new(property("s", "p")));
        assert_eq!(value(&row, &length(lower)), Ok(Some(long(1))));
        assert_eq!(value(&row, &length(property("s", "q"))), Ok(None));
        let multi = TestRow::s1(&[Some("/content/t/d")]);
        assert_eq!(
            value(&multi, &length(property("s", "p"))),
            Err(
                "java.lang.IllegalArgumentException: LENGTH(x) on multi-valued property is not \
                 supported"
                    .into()
            )
        );
        let bytes = PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Bytes(vec![0xff; 3])),
        );
        let current = Current::memory(bytes);
        assert_eq!(
            size(&current, crate::query::model::values::conversion::NO_STORE),
            Ok(3)
        );
    }

    /// QL §4.8: the node functions and the string functions.
    #[test]
    fn functions_of_the_node_and_of_values() {
        let row = TestRow::s1(&[Some("/content/t/a/jcr:content"), None]);
        let name =
            |value: &str| PropertyValue::single(PropertyType::Name, Value::String(value.into()));
        assert_eq!(
            value(&row, &DynamicOperand::NodeName("s".into())),
            Ok(Some(name("jcr:content")))
        );
        assert_eq!(
            value(&row, &DynamicOperand::NodeLocalName("s".into())),
            Ok(Some(string("content")))
        );
        assert_eq!(
            value(&row, &DynamicOperand::Path("s".into())),
            Ok(Some(string("/content/t/a/jcr:content")))
        );
        assert_eq!(value(&row, &DynamicOperand::NodeName("t".into())), Ok(None));
        let upper = |operand| DynamicOperand::UpperCase(Box::new(operand));
        let c = TestRow::s1(&[Some("/content/t/c")]);
        assert_eq!(
            value(&c, &upper(property("s", "title"))),
            Ok(Some(string("HELLO WORLD")))
        );
        assert_eq!(java_upper_case("straße"), "STRASSE");
        assert_eq!(java_lower_case("İ"), "i\u{307}");
        let d = TestRow::s1(&[Some("/content/t/d")]);
        assert_eq!(
            value(&d, &upper(property("s", "p"))),
            Ok(Some(strings(&["A", "C"])))
        );
        let first = |operand| DynamicOperand::First(Box::new(operand));
        assert_eq!(value(&d, &first(property("s", "p"))), Ok(Some(string("a"))));
        assert_eq!(value(&c, &first(property("s", "n"))), Ok(Some(long(10))));
        let coalesce = DynamicOperand::Coalesce(
            Box::new(property("s", "title")),
            Box::new(property("s", "p")),
        );
        assert_eq!(value(&d, &coalesce), Ok(Some(strings(&["a", "c"]))));
        assert_eq!(value(&c, &coalesce), Ok(Some(string("Hello World"))));
    }

    /// QL §4.9, §14 #11, §13.4: literals, bind values and casts.
    #[test]
    fn static_values_bind_and_cast() {
        let bindings = vec![("v".to_owned(), long(1)), ("v".to_owned(), long(2))];
        with(&["s"], &bindings, &Settings::IMAGE, |evaluator| {
            let bound = evaluator.static_value(&StaticOperand::BindVariable("v".into()));
            assert_eq!(bound, Ok(long(2)));
            let unset = evaluator
                .static_value(&StaticOperand::BindVariable("w".into()))
                .expect_err("unset");
            assert_eq!(unset.message, "Bind variable value not set: w");
            let cast = StaticOperand::Cast {
                value: string("x"),
                target: Some(PropertyType::Long),
            };
            let error = evaluator.static_value(&cast).expect_err("not a long");
            assert_eq!(
                (error.java_class.as_str(), error.message.lossy()),
                ("java.lang.NumberFormatException", "For input string: \"x\"")
            );
        });
    }

    /// QL §14 #12–#15: `LIKE`, `NAME()`, `LOCALNAME()`, `LENGTH()`.
    #[test]
    fn functions_compare_as_oak_does() {
        let lower = DynamicOperand::LowerCase(Box::new(own("title")));
        assert!(holds(
            "/content/t/c",
            &compare(lower, Operator::Like, string("hello%"))
        ));
        let name = DynamicOperand::NodeName("s".into());
        assert!(holds(
            "/content/t/a",
            &compare(name.clone(), Operator::Equal, string("a"))
        ));
        let inner = "/content/t/a/jcr:content";
        assert!(holds(
            inner,
            &compare(name, Operator::Equal, string("jcr:content"))
        ));
        let local = DynamicOperand::NodeLocalName("s".into());
        assert!(!holds(
            inner,
            &compare(local.clone(), Operator::Like, string("jcr%"))
        ));
        assert!(holds(
            inner,
            &compare(local, Operator::Like, string("c_nt%"))
        ));
        let length = compare(
            DynamicOperand::Length(Box::new(own("p"))),
            Operator::Equal,
            long(1),
        );
        assert!(holds("/content/t/a", &length));
        let error = on("/content/t/d", &Settings::IMAGE, |_| {}, &length).expect_err("multi");
        assert!(error.ends_with("LENGTH(x) on multi-valued property is not supported"));
    }
}
