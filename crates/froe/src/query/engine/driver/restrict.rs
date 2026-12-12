//! What a constraint does to a selector's filter and to the selector
//! itself before any row is read: `ConstraintImpl.restrict(f)`,
//! `restrictPushDown(s)` and `getFullTextConstraint(s)`, with the
//! dynamic operands' `restrict`, `restrictList`, `canRestrictSelector`
//! and `getPropertyType` (QE §4.2–§4.4). What a constraint is made of
//! (its existence conditions, selectors and full-text needs) is in
//! [`super::shape`].
//!
//! Ports the `oak-core` `query/ast/` classes `AndImpl`, `OrImpl`,
//! `NotImpl`, `ComparisonImpl`, `InImpl`, `PropertyExistenceImpl`,
//! `PropertyInexistenceImpl`, `FullTextSearchImpl`,
//! `NotFullTextSearchImpl`, `SameNodeImpl`, `ChildNodeImpl`,
//! `DescendantNodeImpl`, `SpellcheckImpl`, `SuggestImpl`, `SimilarImpl`,
//! `NativeFunctionImpl`, `PropertyValueImpl`, `LengthImpl`,
//! `NodeNameImpl`, `NodeLocalNameImpl`, `LowerCaseImpl`, `UpperCaseImpl`,
//! `PathImpl`, `CoalesceImpl`, `FirstImpl` and `FullTextSearchScoreImpl`
//! of Apache Jackrabbit Oak 1.90.0 (read at the tag).
//!
//! Names and paths are as written: each arm puts them in their Oak form
//! where Oak's does (`normalizePropertyName`, `normalizePath`, QL §10.1),
//! only for the filter's own selector, so an invalid one throws while
//! preparing. An `OR`'s derived existence conditions keep their names as
//! written ([`super::shape`]).

use crate::java_hash::JavaLinkedHashSet;
use crate::query::QueryError;
use crate::query::engine::evaluate::Evaluator;
use crate::query::engine::selection::{FUNCTION_RESTRICTION_PREFIX, operand_function};
use crate::query::language::fulltext::like::LikePattern;
use crate::query::language::xpath::iso9075;
use crate::query::model::ast::{
    Constraint, DynamicOperand, FullTextExpression, Operator, StaticOperand,
};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::values::compare::internal_string;
use crate::query::model::values::conversion::{
    ILLEGAL_ARGUMENT, Origin, ValueError, can_convert, concat, type_name,
};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};
use crate::writer::content_edit::SessionNamespaces;

use super::shape::{constraint_selectors, existence_conditions};

/// `QueryConstants.JCR_PATH`.
const JCR_PATH: &str = "jcr:path";
/// `QueryConstants.JCR_SCORE`.
const JCR_SCORE: &str = "jcr:score";
/// `QueryConstants.RESTRICTION_LOCAL_NAME`.
const RESTRICTION_LOCAL_NAME: &str = ":localname";
/// `NativeFunctionImpl.NATIVE_PREFIX`.
const NATIVE_PREFIX: &str = "native*";
/// `NATIVE_PREFIX + NATIVE_LUCENE_LANGUAGE` of the spellcheck, suggest and
/// similar constraints.
const NATIVE_LUCENE: &str = "native*lucene";
/// `SpellcheckImpl.SPELLCHECK_PREFIX`.
const SPELLCHECK_PREFIX: &str = "spellcheck?term=";
/// `SuggestImpl.SUGGEST_PREFIX`.
const SUGGEST_PREFIX: &str = "suggest?term=";
/// `SimilarImpl.MORE_LIKE_THIS_PREFIX`.
const MORE_LIKE_THIS_PREFIX: &str = "mlt?mlt.fl=:path&mlt.mindf=0&stream.body=";

/// What the constraints read while they restrict: the query's evaluator
/// (bind values, settings, binaries, the name mapper) and which selectors
/// are the right-hand side of an outer join.
#[derive(Clone, Copy)]
pub(super) struct Restrictor<'r> {
    /// The query's evaluator.
    pub(super) evaluator: Evaluator<'r>,
    /// `isOuterJoinRightHandSide()` of each selector, in `selectors`
    /// order.
    pub(super) outer_right: &'r [bool],
}

impl Restrictor<'_> {
    /// `isOuterJoinRightHandSide()` of the selector `name`.
    fn is_outer_right(&self, name: &str) -> bool {
        self.evaluator
            .selectors
            .iter()
            .position(|selector| selector == name)
            .and_then(|at| self.outer_right.get(at).copied())
            .unwrap_or(false)
    }

    /// `StaticOperandImpl.currentValue()`.
    fn value(&self, operand: &StaticOperand) -> Result<PropertyValue, QueryError> {
        self.evaluator.static_value(operand)
    }

    /// `value.getValue(Type.STRING)` of a single value: a static
    /// operand's, a literal or bind value the caller gave as Rust text, so
    /// it holds no unpaired surrogate.
    fn string(&self, value: &PropertyValue) -> Result<String, QueryError> {
        match value
            .value_as(
                PropertyType::String,
                Origin::Memory,
                self.evaluator.binaries,
            )
            .map_err(ValueError::into_query_error)?
        {
            Value::String(text) => Ok(text.into_lossy()),
            _ => unreachable!("a STRING read yields a string"),
        }
    }

    /// `ConstraintImpl.restrict(f)`.
    ///
    /// # Errors
    ///
    /// What Oak throws while restricting: an unset bind variable, an
    /// unsupported conversion, a name that is not one, a failed read.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm per constraint class of Oak's `restrict`, kept side by side"
    )]
    pub(super) fn restrict(
        &self,
        constraint: &Constraint,
        f: &mut Filter,
    ) -> Result<(), QueryError> {
        let binaries = self.evaluator.binaries;
        let on = |f: &Filter, selector: &str| f.selector_name == selector;
        match constraint {
            Constraint::And(children) => {
                for child in children {
                    self.restrict(child, f)?;
                }
            }
            Constraint::Or(_) => {
                // `p.restrict(f)` of each: a bound condition restricts with
                // its normal name, a derived one with its name as written.
                for existence in existence_conditions(constraint, &self.evaluator.names())? {
                    if on(f, &existence.selector_name) {
                        f.restrict_property(
                            &existence.key,
                            Operator::NotEqual,
                            None,
                            None,
                            binaries,
                        )?;
                    }
                }
            }
            Constraint::Not(_) => {}
            Constraint::Comparison {
                operand1,
                operator,
                operand2,
            } => {
                let value = self.value(operand2)?;
                check_conversion(Some(value.property_type), operand_type(operand1))?;
                if *operator == Operator::Like {
                    let pattern = self.string(&value)?;
                    let units: Vec<u16> = pattern.encode_utf16().collect();
                    let like = LikePattern::new(&units);
                    match (like.lower_bound(), like.upper_bound()) {
                        (Some(lower), upper) if Some(lower) == upper => {
                            // No wildcards: an equality, on the bound (the
                            // value may hold escaped wildcards). The bound
                            // is Java text: a pattern ending in an escape
                            // of a high surrogate's pair half keeps it.
                            let bound = string_value(JavaText::from_units(lower));
                            self.restrict_operand(operand1, f, Operator::Equal, Some(bound))?;
                        }
                        _ => self.restrict_operand(operand1, f, *operator, Some(value))?,
                    }
                } else {
                    self.restrict_operand(operand1, f, *operator, Some(value))?;
                }
            }
            Constraint::In { operand1, operand2 } => {
                let mut list = Vec::with_capacity(operand2.len());
                for operand in operand2 {
                    let value = self.value(operand)?;
                    check_conversion(Some(value.property_type), operand_type(operand1))?;
                    list.push(value);
                }
                self.restrict_list(operand1, f, list)?;
            }
            Constraint::PropertyExistence {
                selector_name,
                property_name,
            } => {
                if on(f, selector_name) {
                    let name = self.evaluator.oak_property_name(property_name)?;
                    f.restrict_property(&name, Operator::NotEqual, None, None, binaries)?;
                }
            }
            Constraint::PropertyInexistence {
                selector_name,
                property_name,
            } => {
                if !self.is_outer_right(selector_name) && on(f, selector_name) {
                    let name = self.evaluator.oak_property_name(property_name)?;
                    f.restrict_property(&name, Operator::Equal, None, None, binaries)?;
                }
            }
            Constraint::FullTextSearch { expression, .. } => {
                let value = self.value(expression)?;
                f.restrict_fulltext_condition(self.string(&value)?);
            }
            Constraint::SameNode {
                selector_name,
                path,
            } => {
                if on(f, selector_name) {
                    f.restrict_path(
                        Some(&self.evaluator.oak_path(path)?),
                        PathRestriction::Exact,
                    );
                }
            }
            Constraint::ChildNode {
                selector_name,
                path,
            } => {
                if on(f, selector_name) {
                    let path = self.evaluator.oak_path(path)?;
                    f.restrict_path(Some(&path), PathRestriction::DirectChildren);
                }
            }
            Constraint::DescendantNode {
                selector_name,
                path,
            } => {
                if on(f, selector_name) {
                    let path = self.evaluator.oak_path(path)?;
                    f.restrict_path(Some(&path), PathRestriction::AllChildren);
                }
            }
            Constraint::Spellcheck {
                selector_name,
                expression,
            }
            | Constraint::Suggest {
                selector_name,
                expression,
            }
            | Constraint::Similar {
                selector_name,
                path_expression: expression,
                ..
            } => {
                if on(f, selector_name) {
                    let prefix = match constraint {
                        Constraint::Spellcheck { .. } => SPELLCHECK_PREFIX,
                        Constraint::Suggest { .. } => SUGGEST_PREFIX,
                        _ => MORE_LIKE_THIS_PREFIX,
                    };
                    let term = self.string(&self.value(expression)?)?;
                    let value = string_value(format!("{prefix}{term}").into());
                    f.restrict_property(
                        NATIVE_LUCENE,
                        Operator::Equal,
                        Some(value),
                        None,
                        binaries,
                    )?;
                }
            }
            Constraint::Native {
                selector_name,
                language,
                expression,
            } => {
                if on(f, selector_name) {
                    let value = self.value(expression)?;
                    f.restrict_property(
                        &format!("{NATIVE_PREFIX}{language}"),
                        Operator::Equal,
                        Some(value),
                        None,
                        binaries,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// `restrict(f)` of a constraint pushed down to the filter's
    /// selector: an unbound `PropertyExistenceImpl` (an `OR`'s derived
    /// condition) restricts with its name as written, since
    /// `normalizePropertyName` of an element without a query returns it
    /// unchanged; any other as [`Self::restrict`].
    ///
    /// # Errors
    ///
    /// What [`Self::restrict`] raises.
    pub(super) fn restrict_pushed(
        &self,
        pushed: &Pushed,
        f: &mut Filter,
    ) -> Result<(), QueryError> {
        match &pushed.constraint {
            Constraint::PropertyExistence {
                selector_name,
                property_name,
            } if pushed.unbound_existence => {
                if f.selector_name == *selector_name {
                    let binaries = self.evaluator.binaries;
                    f.restrict_property(property_name, Operator::NotEqual, None, None, binaries)?;
                }
                Ok(())
            }
            constraint => self.restrict(constraint, f),
        }
    }

    /// `ConstraintImpl.restrictPushDown(s)`: the constraints that
    /// `s.restrictSelector(…)` adds to the selector `selector`, appended
    /// to `pushed` in Oak's order.
    ///
    /// # Errors
    ///
    /// An unset bind variable (`currentValue()`), or a failed conversion
    /// of a pending `CAST`.
    pub(super) fn push_down(
        &self,
        constraint: &Constraint,
        selector: &str,
        pushed: &mut Vec<Pushed>,
    ) -> Result<(), QueryError> {
        match constraint {
            Constraint::And(children) => {
                for child in children {
                    self.push_down(child, selector, pushed)?;
                }
            }
            Constraint::Or(children) => {
                // `restrictPushDownNotExists`.
                // `PropertyExistenceImpl.restrictPushDown`: a derived
                // condition is never bound to the query, so it restricts
                // with its name as written (review finding E4).
                for existence in existence_conditions(constraint, &self.evaluator.names())? {
                    if existence.selector_name == selector {
                        pushed.push(Pushed {
                            constraint: existence.constraint(),
                            unbound_existence: !existence.bound,
                        });
                    }
                }
                self.push_down_in_list(constraint, children, selector, pushed)?;
            }
            Constraint::Not(_) => {}
            Constraint::Comparison {
                operand1, operand2, ..
            } => {
                self.value(operand2)?;
                if can_restrict_selector(operand1, selector) {
                    pushed.push(Pushed::new(constraint.clone()));
                }
            }
            Constraint::In { operand1, operand2 } => {
                for operand in operand2 {
                    self.value(operand)?;
                }
                if can_restrict_selector(operand1, selector) {
                    pushed.push(Pushed::new(constraint.clone()));
                }
            }
            Constraint::PropertyInexistence { selector_name, .. } => {
                if !self.is_outer_right(selector) && selector_name == selector {
                    pushed.push(Pushed::new(constraint.clone()));
                }
            }
            Constraint::PropertyExistence { selector_name, .. }
            | Constraint::FullTextSearch { selector_name, .. }
            | Constraint::SameNode { selector_name, .. }
            | Constraint::ChildNode { selector_name, .. }
            | Constraint::DescendantNode { selector_name, .. }
            | Constraint::Spellcheck { selector_name, .. }
            | Constraint::Suggest { selector_name, .. }
            | Constraint::Similar { selector_name, .. }
            | Constraint::Native { selector_name, .. } => {
                if selector_name == selector {
                    pushed.push(Pushed::new(constraint.clone()));
                }
            }
        }
        Ok(())
    }

    /// `OrImpl.restrictPushDownInList(s)`: an `OR` of equalities and `IN`s
    /// on one operand of the selector, alone or each inside an `AND`, is
    /// pushed as one `IN` of all the values; an `OR` of such conditions on
    /// different operands, without `AND`s, is pushed whole.
    fn push_down_in_list(
        &self,
        or: &Constraint,
        children: &[Constraint],
        selector: &str,
        pushed: &mut Vec<Pushed>,
    ) -> Result<(), QueryError> {
        let mut operand: Option<&DynamicOperand> = None;
        let mut values: JavaLinkedHashSet<StaticOperand> = JavaLinkedHashSet::new();
        let mut multi_property_or = false;
        let mut ands: Vec<&[Constraint]> = Vec::new();
        let same = |a: &DynamicOperand, b: &DynamicOperand| a.to_string() == b.to_string();
        for child in children {
            let selectors = constraint_selectors(child);
            if selectors.len() != 1 || selectors[0] != selector {
                return Ok(());
            }
            match child {
                Constraint::And(inner) => ands.push(inner),
                Constraint::In { operand1, operand2 } => {
                    if operand.is_none_or(|known| same(known, operand1)) {
                        operand = Some(operand1);
                        add_all(&mut values, operand2);
                    } else {
                        multi_property_or = true;
                    }
                }
                Constraint::Comparison {
                    operand1,
                    operator: Operator::Equal,
                    operand2,
                } => {
                    if operand.is_none_or(|known| same(known, operand1)) {
                        operand = Some(operand1);
                        add_all(&mut values, std::slice::from_ref(operand2));
                    } else {
                        multi_property_or = true;
                    }
                }
                _ => return Ok(()),
            }
        }
        if multi_property_or && ands.is_empty() {
            pushed.push(Pushed::new(or.clone()));
            return Ok(());
        }
        let Some(operand) = operand else {
            return Ok(());
        };
        for and in ands {
            let mut found = false;
            for inner in and {
                match inner {
                    Constraint::In { operand1, operand2 } if same(operand, operand1) => {
                        add_all(&mut values, operand2);
                        found = true;
                        break;
                    }
                    Constraint::Comparison {
                        operand1,
                        operator: Operator::Equal,
                        operand2,
                    } if same(operand, operand1) => {
                        add_all(&mut values, std::slice::from_ref(operand2));
                        found = true;
                        break;
                    }
                    _ => {}
                }
            }
            if !found {
                return Ok(());
            }
        }
        let in_list = Constraint::In {
            operand1: operand.clone(),
            operand2: values.into_keys().collect(),
        };
        self.push_down(&in_list, selector, pushed)
    }

    /// `DynamicOperandImpl.restrict(f, operator, v)`.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm per operand class of Oak's `restrict`, kept side by side"
    )]
    fn restrict_operand(
        &self,
        operand: &DynamicOperand,
        f: &mut Filter,
        operator: Operator,
        value: Option<PropertyValue>,
    ) -> Result<(), QueryError> {
        let binaries = self.evaluator.binaries;
        let names = self.evaluator.names();
        let function = |f: &Filter| operand_function(operand, &f.selector_name, &names);
        let function_name = |fn_name: Option<String>| {
            format!("{FUNCTION_RESTRICTION_PREFIX}{}", java_string(fn_name))
        };
        let not_equal_value = operator == Operator::NotEqual && value.is_some();
        match operand {
            DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                property_type,
            } => {
                if f.selector_name != *selector_name {
                    return Ok(());
                }
                let property_name = &self.evaluator.oak_property_name(property_name)?;
                if property_name == JCR_PATH {
                    if operator == Operator::Equal {
                        let Some(value) = value else {
                            return Err(null_value_string());
                        };
                        f.restrict_path(Some(&self.string(&value)?), PathRestriction::Exact);
                    }
                } else {
                    if not_equal_value {
                        f.restrict_property(
                            property_name,
                            Operator::NotEqual,
                            None,
                            *property_type,
                            binaries,
                        )?;
                    }
                    f.restrict_property(property_name, operator, value, *property_type, binaries)?;
                }
            }
            DynamicOperand::Length(inner) => {
                if let Some(value) = &value
                    && !matches!(
                        value.property_type,
                        PropertyType::Long
                            | PropertyType::Decimal
                            | PropertyType::Double
                            | PropertyType::Binary
                            | PropertyType::String
                            | PropertyType::Date
                    )
                {
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT,
                        concat(
                            &format!(
                                "Can not compare the length with a constant of type {} and value ",
                                type_name(Some(value.property_type)),
                            ),
                            &internal_string(value, binaries)
                                .map_err(ValueError::into_query_error)?,
                            "",
                        ),
                    ));
                }
                self.restrict_operand(inner, f, Operator::NotEqual, None)?;
                if not_equal_value {
                    return Ok(());
                }
                if let Some(name) = function(f)? {
                    f.restrict_property(
                        &function_name(Some(name)),
                        operator,
                        value,
                        Some(PropertyType::Long),
                        binaries,
                    )?;
                }
            }
            DynamicOperand::NodeName(selector_name)
            | DynamicOperand::NodeLocalName(selector_name) => {
                let Some(value) = value else {
                    return Ok(());
                };
                if operator == Operator::NotEqual {
                    return Ok(());
                }
                let name = self.node_name(&value)?;
                if let Some(name) = name
                    && f.selector_name == *selector_name
                {
                    if matches!(operator, Operator::Equal | Operator::Like) {
                        let local = match operand {
                            DynamicOperand::NodeName(_) => name
                                .map_opaque(|name| Some(local_name(name).to_owned()))
                                .unwrap_or_else(|| name.clone()),
                            _ => name.clone(),
                        };
                        f.restrict_property(
                            RESTRICTION_LOCAL_NAME,
                            operator,
                            Some(string_value(local)),
                            None,
                            binaries,
                        )?;
                    }
                    let fn_name = function(f)?;
                    f.restrict_property(
                        &function_name(fn_name),
                        operator,
                        Some(value),
                        Some(PropertyType::String),
                        binaries,
                    )?;
                }
            }
            DynamicOperand::LowerCase(inner) | DynamicOperand::UpperCase(inner) => {
                self.restrict_operand(inner, f, Operator::NotEqual, None)?;
                if not_equal_value {
                    return Ok(());
                }
                if let Some(name) = function(f)? {
                    f.restrict_property(
                        &function_name(Some(name)),
                        operator,
                        value,
                        Some(PropertyType::String),
                        binaries,
                    )?;
                }
            }
            DynamicOperand::Path(selector_name) => {
                let Some(value) = value else {
                    return Ok(());
                };
                if operator == Operator::NotEqual || f.selector_name != *selector_name {
                    return Ok(());
                }
                let path = self.string(&value)?;
                let fn_name = function(f)?;
                f.restrict_property(
                    &function_name(fn_name),
                    operator,
                    Some(string_value(path.into())),
                    None,
                    binaries,
                )?;
            }
            DynamicOperand::Coalesce(..) | DynamicOperand::First(_) => {
                if not_equal_value {
                    return Ok(());
                }
                if let Some(name) = function(f)? {
                    f.restrict_property(
                        &function_name(Some(name)),
                        operator,
                        value,
                        Some(PropertyType::String),
                        binaries,
                    )?;
                }
            }
            DynamicOperand::Score(selector_name) => {
                if f.selector_name == *selector_name && !not_equal_value {
                    f.restrict_property(JCR_SCORE, operator, value, None, binaries)?;
                }
            }
        }
        Ok(())
    }

    /// `DynamicOperandImpl.restrictList(f, list)`.
    fn restrict_list(
        &self,
        operand: &DynamicOperand,
        f: &mut Filter,
        list: Vec<PropertyValue>,
    ) -> Result<(), QueryError> {
        let binaries = self.evaluator.binaries;
        let optimize = self
            .evaluator
            .settings
            .optimize_in_restrictions_for_functions;
        let names = self.evaluator.names();
        let function = |f: &Filter| operand_function(operand, &f.selector_name, &names);
        match operand {
            DynamicOperand::PropertyValue {
                selector_name,
                property_name,
                ..
            } => {
                if f.selector_name == *selector_name {
                    let name = self.evaluator.oak_property_name(property_name)?;
                    f.restrict_property_as_list(&name, list, binaries)?;
                }
            }
            DynamicOperand::Length(_) | DynamicOperand::Score(_) => {}
            DynamicOperand::LowerCase(inner) | DynamicOperand::UpperCase(inner) => {
                self.restrict_operand(inner, f, Operator::NotEqual, None)?;
                if optimize && let Some(name) = function(f)? {
                    f.restrict_property_as_list(
                        &format!("{FUNCTION_RESTRICTION_PREFIX}{name}"),
                        list,
                        binaries,
                    )?;
                }
            }
            DynamicOperand::NodeName(_)
            | DynamicOperand::NodeLocalName(_)
            | DynamicOperand::Path(_) => {
                if optimize && let Some(name) = function(f)? {
                    f.restrict_property_as_list(
                        &format!("{FUNCTION_RESTRICTION_PREFIX}{name}"),
                        list,
                        binaries,
                    )?;
                }
            }
            DynamicOperand::Coalesce(..) | DynamicOperand::First(_) => {
                let name = java_string(function(f)?);
                f.restrict_property_as_list(
                    &format!("{FUNCTION_RESTRICTION_PREFIX}{name}"),
                    list,
                    binaries,
                )?;
            }
        }
        Ok(())
    }

    /// `NodeNameImpl.getName(query, v)`: the Oak name a value compares as,
    /// `None` for a number, a date, a boolean or something that is not a
    /// name.
    fn node_name(&self, value: &PropertyValue) -> Result<Option<JavaText>, QueryError> {
        if matches!(
            value.property_type,
            PropertyType::Date
                | PropertyType::Decimal
                | PropertyType::Double
                | PropertyType::Long
                | PropertyType::Boolean
        ) {
            return Ok(None);
        }
        let Value::String(name) = value
            .value_as(PropertyType::Name, Origin::Memory, self.evaluator.binaries)
            .map_err(ValueError::into_query_error)?
        else {
            unreachable!("a NAME read yields a string")
        };
        // `ISO9075.decode` can leave an unpaired surrogate (`_xD800_`);
        // the mapper and the name checks treat it as any other name
        // character (`JavaText::map_opaque`), and the messages quote it.
        let name = JavaText::from_units(&iso9075::decode(&name.units()));
        let message = |suffix: &str| {
            let mut message = JavaText::from("Not a valid JCR name: ");
            message.push_text(&name);
            message.push_str(suffix);
            message
        };
        let Some(name) = name.map_opaque(|name| self.evaluator.mapper.oak_path(name)) else {
            return Err(QueryError::new(ILLEGAL_ARGUMENT, message("")));
        };
        let text = name.lossy();
        if text.starts_with('/') {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT,
                concat(
                    "Not a valid JCR name: ",
                    &name,
                    " (absolute paths are not names)",
                ),
            ));
        }
        if depth(text) > 1 {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT,
                concat(
                    "Not a valid JCR name: ",
                    &name,
                    " (relative path with depth > 1 are not names)",
                ),
            ));
        }
        let valid = name
            .map_opaque(|name| SessionNamespaces::validate_name(name).then(String::new))
            .is_some();
        if (text.starts_with('[') && !text.ends_with(']')) || !valid {
            return Ok(None);
        }
        Ok(Some(name))
    }

    /// `ConstraintImpl.getFullTextConstraint(s)`: the full-text condition
    /// the selector's index receives, `None` where there is none or an
    /// `OR` mixes it with another condition.
    ///
    /// # Errors
    ///
    /// What parsing the expression raises.
    pub(super) fn full_text_constraint(
        &self,
        constraint: &Constraint,
        selector: &str,
    ) -> Result<Option<FullTextExpression>, QueryError> {
        match constraint {
            Constraint::And(children) => {
                let mut list = Vec::new();
                for child in children {
                    if let Some(expression) = self.full_text_constraint(child, selector)? {
                        list.push(expression);
                    }
                }
                Ok(match list.len() {
                    0 => None,
                    1 => list.pop(),
                    _ => Some(FullTextExpression::And(list)),
                })
            }
            Constraint::Or(children) => {
                let mut list = Vec::new();
                for child in children {
                    match self.full_text_constraint(child, selector)? {
                        Some(expression) => list.push(expression),
                        None => return Ok(None),
                    }
                }
                Ok(Some(FullTextExpression::Or(list)))
            }
            Constraint::FullTextSearch {
                selector_name,
                relative_path,
                property_name,
                expression,
                negated,
            } => {
                if selector_name != selector {
                    return Ok(None);
                }
                self.evaluator
                    .full_text_constraint(
                        relative_path.as_deref(),
                        property_name.as_deref(),
                        expression,
                        *negated,
                    )
                    .map(Some)
            }
            _ => Ok(None),
        }
    }
}

/// `ValueConverter.canConvert(operand2 type, operand1 type)` or Oak's
/// `IllegalArgumentException`.
fn check_conversion(
    source: Option<PropertyType>,
    target: Option<PropertyType>,
) -> Result<(), QueryError> {
    if can_convert(source, target) {
        return Ok(());
    }
    Err(QueryError::new(
        ILLEGAL_ARGUMENT,
        format!(
            "Unsupported conversion from property type {} to property type {}",
            type_name(source),
            type_name(target)
        ),
    ))
}

/// `PropertyValues.newString(text)`.
fn string_value(text: JavaText) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text))
}

/// Java's `"" + s` of a nullable string.
fn java_string(text: Option<String>) -> String {
    text.unwrap_or_else(|| "null".to_owned())
}

/// The `NullPointerException` of `v.getValue(Type.STRING)` on a null
/// value; unreachable from a comparison, whose value is never null.
fn null_value_string() -> QueryError {
    QueryError::new(
        crate::query::model::values::conversion::NULL_POINTER,
        "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyValue.getValue(org.apache.\
         jackrabbit.oak.api.Type)\" because \"v\" is null",
    )
}

/// `NodeLocalNameImpl.getLocalName(name)`: after the first `:`.
fn local_name(name: &str) -> &str {
    name.find(':').map_or(name, |colon| &name[colon + 1..])
}

/// One of a selector's `selectorConstraints`: a constraint pushed down
/// to it.
#[derive(Debug, Clone)]
pub(super) struct Pushed {
    /// The constraint.
    pub(super) constraint: Constraint,
    /// Whether it is an `OR`'s derived `PropertyExistenceImpl`, which no
    /// query binds ([`Restrictor::restrict_pushed`]).
    pub(super) unbound_existence: bool,
}

impl Pushed {
    /// A constraint of the statement, bound to the query.
    fn new(constraint: Constraint) -> Self {
        Self {
            constraint,
            unbound_existence: false,
        }
    }
}

/// `PathUtils.getDepth(path)`: the number of elements.
fn depth(path: &str) -> usize {
    if path.is_empty() || path == "/" {
        return 0;
    }
    path.split('/')
        .filter(|element| !element.is_empty())
        .count()
}

/// `LinkedHashSet<StaticOperandImpl>.addAll`: each operand not already
/// present by Oak's `equals` (a literal's `PropertyStateValue`: hash and
/// `compareTo`, so `-0.0` and `0.0` differ and two `NaN`s are one), in
/// order.
fn add_all(values: &mut JavaLinkedHashSet<StaticOperand>, operands: &[StaticOperand]) {
    for operand in operands {
        values.insert(operand.clone());
    }
}

/// `DynamicOperandImpl.getPropertyType()`: `None` is `UNDEFINED`.
pub(super) fn operand_type(operand: &DynamicOperand) -> Option<PropertyType> {
    match operand {
        DynamicOperand::PropertyValue { property_type, .. } => *property_type,
        DynamicOperand::Length(_) => Some(PropertyType::Long),
        DynamicOperand::NodeName(_) => Some(PropertyType::Name),
        DynamicOperand::Score(_) => Some(PropertyType::Double),
        DynamicOperand::NodeLocalName(_)
        | DynamicOperand::LowerCase(_)
        | DynamicOperand::UpperCase(_)
        | DynamicOperand::Path(_)
        | DynamicOperand::Coalesce(..)
        | DynamicOperand::First(_) => Some(PropertyType::String),
    }
}

/// `DynamicOperandImpl.canRestrictSelector(s)`.
fn can_restrict_selector(operand: &DynamicOperand, selector: &str) -> bool {
    match operand {
        DynamicOperand::PropertyValue { selector_name, .. } => selector_name == selector,
        DynamicOperand::NodeName(name)
        | DynamicOperand::NodeLocalName(name)
        | DynamicOperand::Path(name)
        | DynamicOperand::Score(name) => name == selector,
        DynamicOperand::Length(inner)
        | DynamicOperand::LowerCase(inner)
        | DynamicOperand::UpperCase(inner)
        | DynamicOperand::First(inner) => can_restrict_selector(inner, selector),
        DynamicOperand::Coalesce(first, second) => {
            can_restrict_selector(first, selector) && can_restrict_selector(second, selector)
        }
    }
}
