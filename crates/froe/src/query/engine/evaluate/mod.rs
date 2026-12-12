//! Per-row evaluation: every constraint of the whole `WHERE` clause and
//! its dynamic and static operands against one row, relative properties
//! and `IS NULL`, and the join conditions a join evaluates and adds to the
//! other side's filter.
//!
//! QL §11.3, §11.4, §8.6, §12.1–§12.2, QE §3.3 and QE §8 specify it; the
//! code follows `oak-core` `query/ast/*Impl.evaluate()`/`evaluateStop()`
//! (Apache Jackrabbit Oak 1.90.0, read at the tag), each cited at its
//! site.
//!
//! * [`Evaluator::evaluate`] and [`Evaluator::evaluate_stop`] — the
//!   constraints;
//! * [`operands`] — `currentOakProperty`, the dynamic operands and the
//!   static values, over a row's [`operands::RowNodes`];
//! * [`joins`] — the join conditions, the restrictions they add to the
//!   other side's filter (QE §8.2) and their push-down;
//! * [`StoreBinaries`] and [`StoreMapper`] — the store-backed
//!   `BinaryContent` and `NamePathMapper` the value conversions read
//!   through.
//!
//! **Where 1.90.0 differs from QL §11.4:** with `oak.useOldInexistenceCheck`
//! off (the image), `PropertyInexistenceImpl` answers **true** when an
//! intermediate node of a relative path is missing (`return
//! !USE_OLD_INEXISTENCE_CHECK`); only the old check required the parent to
//! exist.

#![allow(
    dead_code,
    reason = "the selectors, joins and row iterator of run-the-engine (task 1332) are the callers"
)]

pub(crate) mod joins;
pub(crate) mod operands;
mod store;

pub(crate) use store::{StoreBinaries, StoreMapper};

use std::cmp::Ordering;

use crate::query::QueryError;
use crate::query::engine::normalise::{
    MapperNames, OakNames, concat as concat_text, normalize_property_name,
};
use crate::query::language::fulltext::full_text_constraint;
use crate::query::language::fulltext::like::LikePattern;
use crate::query::model::ast::{Constraint, Operator, StaticOperand};
use crate::query::model::settings::Settings;
use crate::query::model::values::compare::{compare, matches, not_matches};
use crate::query::model::values::conversion::{
    BinaryContent, ILLEGAL_ARGUMENT, NULL_POINTER, OakPathMapper, Origin, ValueError, convert,
};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use operands::{Current, RowNodes, Walk, is_hidden_path, null_string, path_elements, path_name};

/// The helpful `NullPointerException` of `ISSAMENODE` on a selector
/// without a current row (an outer join's null side).
const SAME_NODE_NULL_PATH: &str = "Cannot invoke \"String.equals(Object)\" because the return value \
     of \"org.apache.jackrabbit.oak.query.ast.SelectorImpl.currentPath()\" is null";

/// What a query evaluates its rows with: the selectors in
/// `QueryImpl.selectors` order (the numbering of [`RowNodes`]), the bind
/// values, the settings, and the store's binaries and name mapping.
#[derive(Clone, Copy)]
pub(crate) struct Evaluator<'a> {
    /// The selector names, in `QueryImpl.selectors` order.
    pub(crate) selectors: &'a [String],
    /// The bind values; a later binding of a name wins, as
    /// `bindVariableMap.put` does.
    pub(crate) bindings: &'a [(String, PropertyValue)],
    /// The image's settings.
    pub(crate) settings: &'a Settings,
    /// The content of stored binaries.
    pub(crate) binaries: &'a dyn BinaryContent,
    /// `query.getNamePathMapper()`, which NAME conversions validate
    /// through.
    pub(crate) mapper: &'a dyn OakPathMapper,
}

impl Evaluator<'_> {
    /// The number of the selector `name` (`getExistingSelector`).
    ///
    /// # Errors
    ///
    /// `IllegalArgumentException("Unknown selector: …")`, which binding
    /// raises before any row in Oak.
    pub(crate) fn selector(&self, name: &str) -> Result<usize, QueryError> {
        self.selectors
            .iter()
            .position(|selector| selector == name)
            .ok_or_else(|| QueryError::new(ILLEGAL_ARGUMENT, format!("Unknown selector: {name}")))
    }

    /// `AstElement.normalizePropertyName(name)` of a bound node: the name
    /// as written put in its Oak form, where Oak's node uses it.
    ///
    /// # Errors
    ///
    /// `getOakPath`'s `IllegalArgumentException` for a name that is none.
    pub(crate) fn oak_property_name(&self, name: &JavaText) -> Result<JavaText, QueryError> {
        normalize_property_name(name, &MapperNames(self.mapper))
    }

    /// [`Self::oak_property_name`] of a name held as Rust text (a join
    /// condition's), which normalises to Rust text.
    ///
    /// # Errors
    ///
    /// As [`Self::oak_property_name`].
    pub(crate) fn oak_property_name_str(&self, name: &str) -> Result<String, QueryError> {
        Ok(self.oak_property_name(&name.into())?.into_lossy())
    }

    /// The session's name mapping, which `normalizePropertyName` and
    /// `normalizePath` use.
    pub(crate) fn names(&self) -> MapperNames<'_> {
        MapperNames(self.mapper)
    }

    /// `AstElement.normalizePath(path)` of a bound node.
    ///
    /// # Errors
    ///
    /// `getOakPath`'s `IllegalArgumentException` for a path that is none.
    pub(crate) fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError> {
        MapperNames(self.mapper).oak_path(path)
    }

    /// [`Self::oak_path`] of a path held as Rust text (a join
    /// condition's), which normalises to Rust text.
    ///
    /// # Errors
    ///
    /// As [`Self::oak_path`].
    pub(crate) fn oak_path_str(&self, path: &str) -> Result<String, QueryError> {
        Ok(self.oak_path(&path.into())?.into_lossy())
    }

    /// `SelectorImpl.currentProperty(propertyName, propertyType)`: the
    /// property named as written, normalised first.
    ///
    /// # Errors
    ///
    /// An invalid name, or what [`Self::current_oak_property`] raises.
    pub(crate) fn current_named_property(
        &self,
        row: &dyn RowNodes,
        selector: usize,
        name: &JavaText,
        property_type: Option<PropertyType>,
    ) -> Result<Option<Current>, QueryError> {
        let name = self.oak_property_name(name)?;
        self.current_oak_property(row, selector, &lookup_name(&name), property_type)
    }

    /// `ConstraintImpl.evaluate()` for the current row (QE §3.3).
    ///
    /// # Errors
    ///
    /// The exception Oak's evaluation throws (an unset bind value, a
    /// conversion Oak does not catch, `LENGTH` of a multi-valued property,
    /// a `NullPointerException` on a null selector), or a failed store
    /// read.
    pub(crate) fn evaluate(
        &self,
        constraint: &Constraint,
        row: &dyn RowNodes,
    ) -> Result<bool, QueryError> {
        match constraint {
            Constraint::And(constraints) => {
                for constraint in constraints {
                    if !self.evaluate(constraint, row)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Constraint::Or(constraints) => {
                for constraint in constraints {
                    if self.evaluate(constraint, row)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Constraint::Not(constraint) => Ok(!self.evaluate(constraint, row)?),
            Constraint::Comparison {
                operand1,
                operator,
                operand2,
            } => {
                let Some(p1) = self.current_property(operand1, row)? else {
                    return Ok(false);
                };
                let p2 = Current::memory(self.static_value(operand2)?);
                self.comparison(p1, *operator, p2)
            }
            Constraint::In { operand1, operand2 } => {
                // `InImpl.evaluate`: any value matching, no per-element loop.
                let Some(p1) = self.current_property(operand1, row)? else {
                    return Ok(false);
                };
                for operand in operand2 {
                    let p2 = Current::memory(self.static_value(operand)?);
                    let p2 = self.convert_value_to_type(p2, p1.value.property_type)?;
                    if matches(&p1.value, &p2.value, self.binaries)
                        .map_err(ValueError::into_query_error)?
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Constraint::SameNode { .. }
            | Constraint::ChildNode { .. }
            | Constraint::DescendantNode { .. } => self.path_constraint(constraint, row),
            Constraint::PropertyExistence {
                selector_name,
                property_name,
            } => {
                let selector = self.selector(selector_name)?;
                Ok(self
                    .current_named_property(row, selector, property_name, None)?
                    .is_some())
            }
            Constraint::PropertyInexistence {
                selector_name,
                property_name,
            } => self.inexistence(row, selector_name, property_name),
            Constraint::FullTextSearch {
                selector_name,
                relative_path,
                property_name,
                expression,
                negated,
            } => self.full_text(
                row,
                selector_name,
                relative_path.as_ref(),
                property_name.as_ref(),
                expression,
                *negated,
            ),
            // `SpellcheckImpl`, `SuggestImpl`: the index decided; any other
            // index cannot (QE §9).
            Constraint::Spellcheck { selector_name, .. }
            | Constraint::Suggest { selector_name, .. } => {
                Ok(row.uses_full_text_index(self.selector(selector_name)?))
            }
            // `NativeFunctionImpl` asks for a `NativeQueryIndex`, which
            // compatVersion 1's `AggregateIndex` is not.
            Constraint::Native { selector_name, .. } => {
                Ok(row.uses_native_query_index(self.selector(selector_name)?))
            }
            Constraint::Similar {
                selector_name,
                property_name,
                path_expression,
            } => self.similar(
                row,
                selector_name,
                property_name.as_ref(),
                path_expression,
            ),
        }
    }

    /// `SameNodeImpl`, `ChildNodeImpl` and `DescendantNodeImpl`.
    fn path_constraint(
        &self,
        constraint: &Constraint,
        row: &dyn RowNodes,
    ) -> Result<bool, QueryError> {
        match constraint {
            Constraint::SameNode {
                selector_name,
                path,
            } => {
                let selector = self.selector(selector_name)?;
                let path = self.oak_path(path)?;
                match row.selector_path(selector) {
                    Some(current) => Ok(path == current),
                    None => Err(QueryError::new(NULL_POINTER, SAME_NODE_NULL_PATH)),
                }
            }
            Constraint::ChildNode {
                selector_name,
                path,
            } => Ok(
                // The root's parent is the root, so the root is no child.
                match row.selector_path(self.selector(selector_name)?) {
                    Some(current) if current != "/" => {
                        self.oak_path(path)? == operands::parent_path(current)
                    }
                    _ => false,
                },
            ),
            Constraint::DescendantNode {
                selector_name,
                path,
            } => {
                let selector = self.selector(selector_name)?;
                if row.is_virtual_row(selector) {
                    return Ok(true);
                }
                match row.selector_path(selector) {
                    // A stored path holds no unpaired surrogate.
                    Some(current) => Ok(self
                        .oak_path(path)?
                        .as_str()
                        .is_some_and(|path| is_ancestor(path, current))),
                    None => Ok(false),
                }
            }
            _ => unreachable!("only the path constraints are passed"),
        }
    }

    /// `ConstraintImpl.evaluateStop()`: whether a row this constraint
    /// rejected ends the iteration (QE §3.3). `AND` stops when one child
    /// does, `OR` when all do; a full-text condition stops a selector
    /// whose index is not a full-text one while
    /// `fullTextComparisonWithoutIndex` is off; nothing else stops.
    ///
    /// # Errors
    ///
    /// An unknown selector.
    pub(crate) fn evaluate_stop(
        &self,
        constraint: &Constraint,
        row: &dyn RowNodes,
    ) -> Result<bool, QueryError> {
        match constraint {
            Constraint::And(constraints) => {
                for constraint in constraints {
                    if self.evaluate_stop(constraint, row)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Constraint::Or(constraints) => {
                for constraint in constraints {
                    if !self.evaluate_stop(constraint, row)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Constraint::FullTextSearch { selector_name, .. } => Ok(!row
                .uses_full_text_index(self.selector(selector_name)?)
                && !self.settings.full_text_comparison_without_index),
            _ => Ok(false),
        }
    }

    /// `ComparisonImpl.evaluate` after both operands are known (QL §11.3):
    /// the static value converted to the row value's type; if the types
    /// still differ, both to BINARY (either is binary) or STRING; an array
    /// matches when one element does.
    fn comparison(&self, p1: Current, operator: Operator, p2: Current) -> Result<bool, QueryError> {
        let mut p1 = p1;
        let mut p2 = self.convert_value_to_type(p2, p1.value.property_type)?;
        if p1.value.property_type != p2.value.property_type {
            let common = if p1.value.property_type == PropertyType::Binary
                || p2.value.property_type == PropertyType::Binary
            {
                PropertyType::Binary
            } else {
                PropertyType::String
            };
            p1 = self.convert_value_to_type(p1, common)?;
            p2 = self.convert_value_to_type(p2, common)?;
        }
        let outcome = if p1.value.is_array {
            let base = p1.value.property_type;
            let mut any = false;
            for index in 0..p1.value.count() {
                let value = p1
                    .value
                    .value_at(index, base, p1.origin, self.binaries)
                    .map_err(ValueError::into_query_error)?;
                let element = Current::memory(PropertyValue::single(base, value));
                if self.operate(&element, operator, &p2.value)? {
                    any = true;
                    break;
                }
            }
            any
        } else {
            self.operate(&p1, operator, &p2.value)?
        };
        Ok(outcome)
    }

    /// `Operator.evaluate(p1, p2)`: `PropertyValues.match`/`notMatch`,
    /// `compareTo`, or `LIKE` over every STRING of `p1`.
    fn operate(
        &self,
        p1: &Current,
        operator: Operator,
        p2: &PropertyValue,
    ) -> Result<bool, QueryError> {
        let order = || compare(&p1.value, p2, self.binaries);
        let outcome = match operator {
            Operator::Equal => matches(&p1.value, p2, self.binaries),
            Operator::NotEqual => not_matches(&p1.value, p2, self.binaries),
            Operator::GreaterThan => order().map(|order| order == Ordering::Greater),
            Operator::GreaterOrEqual => order().map(|order| order != Ordering::Less),
            Operator::LessThan => order().map(|order| order == Ordering::Less),
            Operator::LessOrEqual => order().map(|order| order != Ordering::Greater),
            Operator::Like => self.like(p1, p2),
        };
        outcome.map_err(ValueError::into_query_error)
    }

    /// `Operator.LIKE`: `new LikePattern(p2.getValue(STRING))` against each
    /// of `p1.getValue(STRINGS)`.
    fn like(&self, p1: &Current, p2: &PropertyValue) -> Result<bool, ValueError> {
        let pattern =
            string_value(p2.value_as(PropertyType::String, Origin::Memory, self.binaries)?);
        let pattern = LikePattern::new(&pattern.units());
        for value in p1
            .value
            .values_as(PropertyType::String, p1.origin, self.binaries)?
        {
            if pattern.matches(&string_value(value).units()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `AstElement.convertValueToType` and `ComparisonImpl.convertToType`:
    /// `ValueConverter.convert` to `target` through the session's mapper,
    /// the value unchanged where that throws an `IllegalArgumentException`
    /// (or `NumberFormatException`). Any other exception propagates
    /// (plan 0013 STATUS, from 1319).
    pub(crate) fn convert_value_to_type(
        &self,
        value: Current,
        target: PropertyType,
    ) -> Result<Current, QueryError> {
        if value.value.property_type == target {
            return Ok(value);
        }
        match convert(
            &value.value,
            Some(target),
            Some(self.mapper),
            value.origin,
            self.binaries,
        ) {
            Ok(converted) => Ok(Current::memory(converted)),
            Err(error) if error.is_illegal_argument() => Ok(value),
            Err(error) => Err(error.into_query_error()),
        }
    }

    /// `PropertyInexistenceImpl.evaluate` (QL §11.4, corrected in the
    /// module docs).
    fn inexistence(
        &self,
        row: &dyn RowNodes,
        selector_name: &str,
        property_name: &JavaText,
    ) -> Result<bool, QueryError> {
        let selector = self.selector(selector_name)?;
        if !property_name.lossy().contains('/') {
            return Ok(self
                .current_named_property(row, selector, property_name, None)?
                .is_none());
        }
        let walk = Walk { row };
        let Some(start) = walk.current_tree(selector) else {
            return Ok(true);
        };
        let property_name = self.oak_property_name(property_name)?;
        let property_name = &lookup_name(&property_name);
        let old = self.settings.use_old_inexistence_check;
        let mut tree = Some(start);
        for element in path_elements(operands::parent_path(property_name)) {
            if !walk.exists(&tree)? {
                return Ok(!old);
            }
            let Some(at) = tree else {
                return Ok(!old);
            };
            tree = Walk::step(&at, element);
        }
        let exists = walk.exists(&tree)?;
        let has = match (&tree, exists) {
            (Some(path), true) => row.node_property(path, path_name(property_name))?.is_some(),
            _ => false,
        };
        Ok(if old { exists && !has } else { !exists || !has })
    }

    /// `FullTextSearchImpl.evaluate` (QL §8.6): under a full-text index
    /// the row is accepted (a named, non-relative property must exist,
    /// except for `NOT CONTAINS`); otherwise rejected unless
    /// `fullTextComparisonWithoutIndex`, in which case the expression is
    /// matched against the `appendString` text.
    fn full_text(
        &self,
        row: &dyn RowNodes,
        selector_name: &str,
        relative_path: Option<&JavaText>,
        property_name: Option<&JavaText>,
        expression: &StaticOperand,
        negated: bool,
    ) -> Result<bool, QueryError> {
        let selector = self.selector(selector_name)?;
        if row.uses_full_text_index(selector) {
            if let (None, Some(property_name)) = (relative_path, property_name) {
                // `enforcePropertyExistence`; `NotFullTextSearchImpl`
                // accepts a node without the property.
                return Ok(negated
                    || self
                        .current_named_property(row, selector, property_name, None)?
                        .is_some());
            }
            return Ok(true);
        }
        if !self.settings.full_text_comparison_without_index {
            return Ok(false);
        }
        let Some(text) = self.full_text_value(row, selector, relative_path, property_name)? else {
            return Ok(false);
        };
        let constraint =
            self.full_text_constraint(relative_path, property_name, expression, negated)?;
        Ok(constraint.evaluate(&text.encode_utf16().collect::<Vec<_>>()))
    }

    /// The text `FullTextSearchImpl.evaluate` matches: each value's STRING
    /// followed by a space (`appendString`, binaries skipped) — of the
    /// named property, or of the node name and the properties of the
    /// (relative) node. `None` where Oak returns `false` first.
    fn full_text_value(
        &self,
        row: &dyn RowNodes,
        selector: usize,
        relative_path: Option<&JavaText>,
        property_name: Option<&JavaText>,
    ) -> Result<Option<String>, QueryError> {
        let mut buffer = String::new();
        if let (None, Some(property_name)) = (relative_path, property_name) {
            let Some(current) = self.current_named_property(row, selector, property_name, None)?
            else {
                return Ok(None);
            };
            self.append_string(&mut buffer, &current)?;
            return Ok(Some(buffer));
        }
        let path = row.selector_path(selector);
        if path != Some("/") {
            let Some(path) = path else {
                return Err(null_string("isEmpty()", "path"));
            };
            let name =
                PropertyValue::single(PropertyType::String, Value::String(path_name(path).into()));
            self.append_string(&mut buffer, &Current::memory(name))?;
        }
        let mut path = path.unwrap_or("/").to_owned();
        if let Some(relative_path) = relative_path {
            // A path holding an unpaired surrogate names no stored node.
            match concat_text(&path.into(), &self.oak_path(relative_path)?)?.into_string() {
                Ok(joined) => path = joined,
                Err(_) => return Ok(None),
            }
        }
        // `selector.getTree(path)`: null for a hidden path; `Root.getTree`
        // reads `.` and `..` as child names, which name no node.
        let walk = Walk { row };
        let tree = (!path_elements(&path).iter().any(|e| *e == "." || *e == "..")).then_some(path);
        if !walk.exists(&tree)? {
            return Ok(None);
        }
        let Some(path) = tree else {
            return Ok(None);
        };
        if let Some(property_name) = property_name {
            let property_name = self.oak_property_name(property_name)?;
            // A stored name holds no unpaired surrogate.
            let Some(property_name) = property_name.as_str() else {
                return Ok(None);
            };
            let Some(value) = row.node_property(&path, property_name)? else {
                return Ok(None);
            };
            self.append_string(&mut buffer, &Current::segment(value))?;
        } else {
            for value in row.node_properties(&path)? {
                self.append_string(&mut buffer, &Current::segment(value))?;
            }
        }
        Ok(Some(buffer))
    }

    /// `FullTextSearchImpl.appendString`: every STRING read and a space;
    /// nothing for a binary (OAK-2050).
    fn append_string(&self, buffer: &mut String, current: &Current) -> Result<(), QueryError> {
        if current.value.property_type == PropertyType::Binary {
            return Ok(());
        }
        let values = if current.value.is_array {
            current
                .value
                .values_as(PropertyType::String, current.origin, self.binaries)
        } else {
            current
                .value
                .value_as(PropertyType::String, current.origin, self.binaries)
                .map(|value| vec![value])
        }
        .map_err(ValueError::into_query_error)?;
        for value in values {
            // A node's property read as STRING: stored text, which holds
            // no unpaired surrogate.
            buffer.push_str(&string_value(value).into_lossy());
            buffer.push(' ');
        }
        Ok(())
    }

    /// `getFullTextConstraint(selector)` while evaluating: the expression's
    /// STRING (rewritten by `NotFullTextSearchImpl.getRawText`) parsed for
    /// `relativePath/propertyName`.
    pub(crate) fn full_text_constraint(
        &self,
        relative_path: Option<&JavaText>,
        property_name: Option<&JavaText>,
        expression: &StaticOperand,
        negated: bool,
    ) -> Result<crate::query::model::ast::FullTextExpression, QueryError> {
        let value = self.static_value(expression)?;
        let property = match relative_path {
            Some(relative_path) => Some(concat_text(
                relative_path,
                property_name.unwrap_or(&JavaText::from("*")),
            )?),
            None => property_name.cloned(),
        };
        let property = property
            .map(|property| self.oak_property_name(&property))
            .transpose()?;
        // A static operand: a literal, or a bind value, which may hold an
        // unpaired surrogate.
        let raw = string_value(
            value
                .value_as(PropertyType::String, Origin::Memory, self.binaries)
                .map_err(ValueError::into_query_error)?,
        );
        let raw = if negated { negated_raw_text(&raw) } else { raw };
        full_text_constraint(
            property.as_ref(),
            &raw,
            &operand_text(expression, &value, self.binaries),
            self.settings,
        )
    }

    /// `SimilarImpl.evaluate`: only under a full-text index, for a
    /// readable path (`selector.getTree(path) != null`) and an existing
    /// named property.
    fn similar(
        &self,
        row: &dyn RowNodes,
        selector_name: &str,
        property_name: Option<&JavaText>,
        path_expression: &StaticOperand,
    ) -> Result<bool, QueryError> {
        let selector = self.selector(selector_name)?;
        if !row.uses_full_text_index(selector) {
            return Ok(false);
        }
        // A static operand, as above.
        let path = string_value(
            self.static_value(path_expression)?
                .value_as(PropertyType::String, Origin::Memory, self.binaries)
                .map_err(ValueError::into_query_error)?,
        )
        .into_lossy();
        if is_hidden_path(&path) {
            return Ok(false);
        }
        if !path.starts_with('/') {
            // `MutableTree.getTree`: `checkArgument(isAbsolute(path))`,
            // without a message.
            return Err(ValueError::java_without_message(ILLEGAL_ARGUMENT).into_query_error());
        }
        match property_name {
            Some(property_name) => Ok(self
                .current_named_property(row, selector, property_name, None)?
                .is_some()),
            None => Ok(true),
        }
    }
}

/// The text of a STRING read.
fn string_value(value: Value) -> JavaText {
    match value {
        Value::String(text) => text,
        _ => unreachable!("a STRING read yields a string"),
    }
}

/// `PathUtils.isAncestor(ancestor, path)` of two non-null paths.
pub(crate) fn is_ancestor(ancestor: &str, path: &str) -> bool {
    if ancestor.is_empty() || path.is_empty() {
        return false;
    }
    if ancestor == "/" {
        return path != "/" && path.starts_with(ancestor);
    }
    path.len() > ancestor.len()
        && path.starts_with(ancestor)
        && path.as_bytes()[ancestor.len()] == b'/'
}

/// The name [`Evaluator::current_oak_property`] reads for an Oak name:
/// the name itself, or, for one holding an unpaired surrogate, each
/// element that holds one made empty. No stored node or property name
/// holds an unpaired surrogate, and an empty element names none either
/// (`getChild("")`), while `..` still walks back from it as from Oak's
/// non-existent `Tree`; an index column is named by no such name.
pub(crate) fn lookup_name(name: &JavaText) -> std::borrow::Cow<'_, str> {
    if let Some(name) = name.as_str() {
        return std::borrow::Cow::Borrowed(name);
    }
    let units = name.units();
    let elements: Vec<String> = units
        .split(|&unit| unit == u16::from(b'/'))
        .map(|element| String::from_utf16(element).unwrap_or_default())
        .collect();
    std::borrow::Cow::Owned(elements.join("/"))
}

/// `PathUtils.concat(parentPath, subPath)` of two non-null paths.
///
/// # Errors
///
/// `IllegalArgumentException("Cannot append absolute path " + subPath)`.
pub(crate) fn concat(parent: &str, sub: &str) -> Result<String, QueryError> {
    if parent.is_empty() {
        return Ok(sub.to_owned());
    }
    if sub.is_empty() {
        return Ok(parent.to_owned());
    }
    if sub.starts_with('/') {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            format!("Cannot append absolute path {sub}"),
        ));
    }
    Ok(if parent == "/" {
        format!("/{sub}")
    } else {
        format!("{parent}/{sub}")
    })
}

/// `NotFullTextSearchImpl.getRawText`: each space-separated word
/// (`split(" ")`, trimmed, empty ones dropped) prefixed with `-` unless it
/// lower-cases to `or`, joined by spaces.
fn negated_raw_text(raw: &JavaText) -> JavaText {
    use crate::query::language::fulltext::parser::java_trim;
    let or: Vec<u16> = "or".encode_utf16().collect();
    let units = raw.units();
    let mut out: Vec<u16> = Vec::new();
    for term in units.split(|&unit| unit == u16::from(b' ')) {
        let term = java_trim(term);
        if term.is_empty() {
            continue;
        }
        if crate::java::to_lower_case(term) != or {
            out.push(u16::from(b'-'));
        }
        out.extend_from_slice(term);
        out.push(u16::from(b' '));
    }
    JavaText::from_units(java_trim(&out))
}

/// `StaticOperandImpl.toString()`, which `Invalid expression: …` names:
/// `$name`, or `LiteralImpl`'s text (`'…'` with `''`, a LONG's digits,
/// otherwise `cast('…' as type)`).
fn operand_text(
    operand: &StaticOperand,
    value: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> JavaText {
    if let StaticOperand::BindVariable(name) = operand {
        return format!("${name}").into();
    }
    let text = value
        .value_as(PropertyType::String, Origin::Memory, binaries)
        .map(string_value)
        .unwrap_or_default();
    let mut quoted = JavaText::from("'");
    for part in text.units().split(|&unit| unit == u16::from(b'\'')).enumerate() {
        if part.0 > 0 {
            quoted.push_str("''");
        }
        quoted.push_text(&JavaText::from_units(part.1));
    }
    quoted.push('\'');
    match (value.property_type, value.values.first()) {
        (PropertyType::String, _) => quoted,
        (PropertyType::Long, Some(Value::Long(long))) => long.to_string().into(),
        (other, _) => {
            let mut cast = JavaText::from("cast(");
            cast.push_text(&quoted);
            cast.push_str(" as ");
            cast.push_str(&other.jcr_name().to_ascii_lowercase());
            cast.push(')');
            cast
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::joins::test_row::{TestRow, long, string, with};
    use super::*;
    use crate::query::model::ast::DynamicOperand;

    pub(super) fn property(name: &str) -> DynamicOperand {
        DynamicOperand::PropertyValue {
            selector_name: "s".into(),
            property_name: name.into(),
            property_type: None,
        }
    }

    pub(super) fn compare(
        operand1: DynamicOperand,
        operator: Operator,
        value: PropertyValue,
    ) -> Constraint {
        Constraint::Comparison {
            operand1,
            operator,
            operand2: StaticOperand::Literal(value),
        }
    }

    pub(super) fn decimal(text: &str) -> PropertyValue {
        let value = crate::query::model::values::JavaBigDecimal::parse(text).expect("a decimal");
        PropertyValue::single(PropertyType::Decimal, Value::Decimal(value))
    }

    /// `constraint` on the S1 node `path` as selector `s`: the outcome,
    /// `evaluateStop()`, or the error's `class: message`.
    pub(super) fn on(
        path: &str,
        settings: &Settings,
        row: impl FnOnce(&mut TestRow),
        constraint: &Constraint,
    ) -> Result<(bool, bool), String> {
        let mut test_row = TestRow::s1(&[Some(path), None]);
        row(&mut test_row);
        with(&["s", "o"], &[], settings, |evaluator| {
            let outcome = evaluator.evaluate(constraint, &test_row);
            let stop = evaluator.evaluate_stop(constraint, &test_row);
            outcome
                .and_then(|outcome| Ok((outcome, stop?)))
                .map_err(|error| format!("{}: {}", error.java_class, error.message.lossy()))
        })
    }

    pub(super) fn holds(path: &str, constraint: &Constraint) -> bool {
        on(path, &Settings::IMAGE, |_| {}, constraint)
            .expect("evaluates")
            .0
    }

    /// QL §14 #8–#10, §11.3: the literal converted to the property's type
    /// (DECIMAL 1.5 → LONG 1), else both to STRING; arrays match by element.
    #[test]
    fn comparisons_convert_as_oak_does() {
        let n_gt = |value| compare(property("n"), Operator::GreaterThan, value);
        assert!(!holds("/content/t/a", &n_gt(decimal("1.5"))));
        assert!(holds("/content/t/b", &n_gt(decimal("1.5"))));
        assert!(holds("/content/t/a", &n_gt(decimal("-1.5"))));
        let date = PropertyValue::single(
            PropertyType::Date,
            Value::Date("2019-01-01T00:00:00.000Z".into()),
        );
        assert!(holds(
            "/content/t/a",
            &compare(property("d"), Operator::GreaterThan, date)
        ));
        assert!(holds(
            "/content/t/a",
            &compare(property("n"), Operator::Equal, string("1"))
        ));
        assert!(!holds(
            "/content/t/a",
            &compare(property("p"), Operator::Equal, long(1))
        ));
        // 'x' is no LONG: the NumberFormatException is caught, both compare
        // as STRING.
        assert!(holds(
            "/content/t/a",
            &compare(property("n"), Operator::LessThan, string("x"))
        ));
        assert!(holds(
            "/content/t/d",
            &compare(property("p"), Operator::Equal, string("c"))
        ));
        assert!(holds(
            "/content/t/d",
            &compare(property("p"), Operator::NotEqual, string("a"))
        ));
        assert!(holds(
            "/content/t/b",
            &compare(property("tags"), Operator::GreaterOrEqual, string("y"))
        ));
        assert!(!holds(
            "/content/t/e",
            &compare(property("p"), Operator::NotEqual, string("a"))
        ));
        // QL §14 #11: a failing CAST throws while evaluating.
        let cast = Constraint::Comparison {
            operand1: property("n"),
            operator: Operator::Equal,
            operand2: StaticOperand::Cast {
                value: string("x"),
                target: Some(PropertyType::Long),
            },
        };
        let error = on("/content/t/a", &Settings::IMAGE, |_| {}, &cast).expect_err("NFE");
        assert_eq!(
            error,
            "java.lang.NumberFormatException: For input string: \"x\""
        );
    }

    /// QL §14 #16–#17 and the module docs: `IS NOT NULL`, `IS NULL`, `IN`.
    #[test]
    fn existence_inexistence_and_lists() {
        let exists = |name: &str| Constraint::PropertyExistence {
            selector_name: "s".into(),
            property_name: name.into(),
        };
        let null = |name: &str| Constraint::PropertyInexistence {
            selector_name: "s".into(),
            property_name: name.into(),
        };
        assert!(holds("/content/t/a", &exists("jcr:content/title")));
        assert!(!holds("/content/t/e", &exists("p")));
        assert!(holds("/content/t/e", &null("p")));
        assert!(!holds("/content/t/a", &null("jcr:content/title")));
        assert!(holds("/content/t/a", &null("jcr:content/nope")));
        // A missing intermediate node: a match, unless the old check is on.
        assert!(holds("/content/t/e", &null("jcr:content/title")));
        assert!(holds("/content/t/a", &null("x/../p")));
        let old = Settings {
            use_old_inexistence_check: true,
            ..Settings::IMAGE
        };
        let under = |path: &str, constraint: &Constraint| {
            on(path, &old, |_| {}, constraint).expect("evaluates").0
        };
        assert!(!under("/content/t/e", &null("jcr:content/title")));
        assert!(!under("/content/t/a", &null("x/../p")));
        assert!(under("/content/t/a", &null("jcr:content/nope")));
        let list = |values: Vec<PropertyValue>| Constraint::In {
            operand1: property("p"),
            operand2: values.into_iter().map(StaticOperand::Literal).collect(),
        };
        assert!(holds("/content/t/d", &list(vec![string("z"), string("a")])));
        assert!(!holds("/content/t/b", &list(vec![string("z"), long(1)])));
        let n_in = Constraint::In {
            operand1: property("n"),
            operand2: vec![StaticOperand::Literal(string("2"))],
        };
        assert!(holds("/content/t/b", &n_in));
    }

    /// QL §8.6, QE §3.3: full text decided by the index; without one,
    /// rejected and stopping, unless compared without an index.
    #[test]
    fn full_text_follows_the_index() {
        let contains = |property: Option<&str>, text: &str, negated| Constraint::FullTextSearch {
            selector_name: "s".into(),
            relative_path: None,
            property_name: (property.map(str::to_owned)).map(crate::java_text::JavaText::from),
            expression: StaticOperand::Literal(string(text)),
            negated,
        };
        let image = &Settings::IMAGE;
        let index = |row: &mut TestRow| row.full_text = true;
        assert_eq!(
            on(
                "/content/t/c",
                image,
                |_| {},
                &contains(None, "hello", false)
            ),
            Ok((false, true))
        );
        assert_eq!(
            on("/content/t/c", image, index, &contains(None, "x", false)),
            Ok((true, false))
        );
        assert_eq!(
            on(
                "/content/t/a",
                image,
                index,
                &contains(Some("title"), "x", false)
            ),
            Ok((false, false))
        );
        assert_eq!(
            on(
                "/content/t/a",
                image,
                index,
                &contains(Some("title"), "x", true)
            ),
            Ok((true, false))
        );
        let without = Settings {
            full_text_comparison_without_index: true,
            ..Settings::IMAGE
        };
        let text = |constraint: &Constraint| {
            on("/content/t/c", &without, |_| {}, constraint).expect("evaluates")
        };
        assert_eq!(text(&contains(None, "hello", false)), (true, false));
        assert_eq!(text(&contains(None, "hello", true)), (false, false));
        assert_eq!(text(&contains(Some("p"), "c", false)), (true, false));
        assert_eq!(text(&contains(None, "wor*", false)), (true, false));
        assert_eq!(negated_raw_text(&"  a or  b ".into()), "-a or -b");
        // AND stops when one child does, OR only when all do.
        let and = Constraint::And(vec![
            contains(None, "x", false),
            compare(property("p"), Operator::Equal, string("c")),
        ]);
        assert_eq!(on("/content/t/c", image, |_| {}, &and), Ok((false, true)));
        let or = Constraint::Or(vec![
            contains(None, "x", false),
            compare(property("p"), Operator::Equal, string("c")),
        ]);
        assert_eq!(on("/content/t/c", image, |_| {}, &or), Ok((true, false)));
        assert!(!holds("/content/t/c", &Constraint::Not(Box::new(or))));
    }
}
