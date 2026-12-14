//! How conditions reach a filter: `FilterImpl.restrictProperty`,
//! `restrictPropertyAsList`, `addRestriction` with
//! `PropertyRestriction.equals`, `restrictPath`, the full-text setters
//! (QE §4.3), and the fake restrictions `SelectorImpl.createFilter` adds
//! for auxiliary columns and query options (QE §4.2 steps 2 and 5,
//! QI §6.1).
//!
//! Ported from Oak 1.90.0 `oak-core` `query/index/FilterImpl.java`,
//! `query/ast/SelectorImpl.java` and `oak-query-spi`
//! `spi/query/Filter.java` (Apache-2.0).

use std::collections::{HashMap, HashSet};

use crate::query::QueryError;
use crate::query::model::ast::{Column, FullTextExpression, Operator};
use crate::query::model::values::compare::equal;
use crate::query::model::values::conversion::{BinaryContent, NO_STORE, ValueError};
use crate::query::model::values::{JavaBigDecimal, JavaText, PropertyType, PropertyValue, Value};

use super::{Filter, PathRestriction, PropertyRestriction, is_ancestor, parent_path};

/// Per-property deduplication side index for [`Filter::add_restriction`].
#[derive(Debug, Clone, Default)]
pub(crate) struct RestrictionIndex {
    per_property: HashMap<JavaText, PropertyDeduper>,
}

impl RestrictionIndex {
    pub(super) fn clear(&mut self) {
        self.per_property.clear();
    }

    fn entry_for(
        &mut self,
        property_name: &JavaText,
        existing: &[PropertyRestriction],
    ) -> &mut PropertyDeduper {
        let deduper = self.per_property.entry(property_name.clone()).or_default();
        if deduper.indexed_len != existing.len() {
            deduper.rebuild(existing);
        }
        deduper
    }
}

#[derive(Debug, Clone, Default)]
struct PropertyDeduper {
    indexed_len: usize,
    keys: HashSet<RestrictionKey>,
    fallback: Vec<usize>,
    has_unusual_units: bool,
}

impl PropertyDeduper {
    fn rebuild(&mut self, existing: &[PropertyRestriction]) {
        self.keys.clear();
        self.fallback.clear();
        self.has_unusual_units = false;
        for (idx, restriction) in existing.iter().enumerate() {
            if let Some(key) = RestrictionKey::try_from_restriction(restriction) {
                self.keys.insert(key);
            } else {
                if restriction_has_unusual_units(restriction) {
                    self.has_unusual_units = true;
                }
                self.fallback.push(idx);
            }
        }
        self.indexed_len = existing.len();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RestrictionKey {
    first: Option<CanonicalValue>,
    last: Option<CanonicalValue>,
    not: Option<CanonicalValue>,
    in_list: Option<Vec<CanonicalValue>>,
    property_type: Option<PropertyType>,
    /// Bitmask of `(first_including, is_like, last_including, is_not)`.
    flags: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CanonicalValue {
    Booleans(Vec<bool>),
    Longs(Vec<i64>),
    Doubles(Vec<u64>),
    Decimals(Vec<(bool, String, i64)>),
    Texts(PropertyType, Vec<Vec<u16>>),
}

impl RestrictionKey {
    fn try_from_restriction(restriction: &PropertyRestriction) -> Option<Self> {
        let units = restriction.value_units.as_deref();
        let first = match &restriction.first {
            None => None,
            Some(v) => Some(canonical_value(v, units)?),
        };
        let last = match &restriction.last {
            None => None,
            Some(v) => Some(canonical_value(v, units)?),
        };
        let not = match &restriction.not {
            None => None,
            Some(v) => Some(canonical_value(v, units)?),
        };
        let in_list = match &restriction.list {
            None => None,
            Some(items) => Some(
                items
                    .iter()
                    .map(|v| canonical_value(v, None))
                    .collect::<Option<Vec<_>>>()?,
            ),
        };
        let flags = u8::from(restriction.first_including)
            | (u8::from(restriction.is_like) << 1)
            | (u8::from(restriction.last_including) << 2)
            | (u8::from(restriction.is_not) << 3);
        Some(Self {
            first,
            last,
            not,
            in_list,
            property_type: restriction.property_type,
            flags,
        })
    }
}

fn has_unusual_units(value: Option<&PropertyValue>, units: Option<&[u16]>) -> bool {
    units.is_some()
        && value.is_some_and(|v| v.property_type != PropertyType::String || v.values.len() != 1)
}

fn restriction_has_unusual_units(restriction: &PropertyRestriction) -> bool {
    let units = restriction.value_units.as_deref();
    has_unusual_units(restriction.first.as_ref(), units)
        || has_unusual_units(restriction.last.as_ref(), units)
        || has_unusual_units(restriction.not.as_ref(), units)
}

fn canonical_decimal(decimal: &JavaBigDecimal) -> (bool, String, i64) {
    if decimal.signum() == 0 {
        return (false, String::new(), 0);
    }
    let text = decimal.to_string();
    let (negative, rest) = text
        .strip_prefix('-')
        .map_or((false, text.as_str()), |r| (true, r));
    let (mantissa, exp_part) = rest.split_once('E').unwrap_or((rest, "0"));
    let exp: i64 = exp_part.parse().unwrap_or(0);
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    let leading = digits.bytes().take_while(|&b| b == b'0').count();
    let mut digits = digits[leading..].to_owned();
    let trailing = digits.bytes().rev().take_while(|&b| b == b'0').count();
    digits.truncate(digits.len() - trailing);
    let adjusted_exp = exp + int_part.len() as i64 - leading as i64 - 1;
    (negative, digits, adjusted_exp)
}

fn canonical_value(value: &PropertyValue, units: Option<&[u16]>) -> Option<CanonicalValue> {
    if let Some(units) = units {
        if value.property_type == PropertyType::String && value.values.len() == 1 {
            return Some(CanonicalValue::Texts(
                PropertyType::String,
                vec![units.to_vec()],
            ));
        }
        return None;
    }
    match value.property_type {
        PropertyType::Boolean => value
            .values
            .iter()
            .map(|v| match v {
                Value::Boolean(b) => Some(*b),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(CanonicalValue::Booleans),
        PropertyType::Long => value
            .values
            .iter()
            .map(|v| match v {
                Value::Long(l) => Some(*l),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(CanonicalValue::Longs),
        PropertyType::Double => value
            .values
            .iter()
            .map(|v| match v {
                Value::Double(d) => Some(if d.is_nan() {
                    0x7ff8_0000_0000_0000_u64
                } else {
                    d.to_bits()
                }),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(CanonicalValue::Doubles),
        PropertyType::Decimal => value
            .values
            .iter()
            .map(|v| match v {
                Value::Decimal(d) => Some(canonical_decimal(d)),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(CanonicalValue::Decimals),
        PropertyType::String
        | PropertyType::Name
        | PropertyType::Path
        | PropertyType::Reference
        | PropertyType::WeakReference
        | PropertyType::Uri => value
            .values
            .iter()
            .map(|v| match v {
                Value::String(t) => Some(t.units().into_owned()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|items| CanonicalValue::Texts(value.property_type, items)),
        // Binary (needs BinaryContent), Date (zone/parse rules & short-text errors),
        // and StoredDecimal/Undefined fall back cleanly to `java_equals`.
        _ => None,
    }
}

/// `JoinConditionImpl.SPECIAL_PATH_PREFIX`: a join's placeholder path,
/// known only at run time (QE §8.2).
const SPECIAL_PATH_PREFIX: &str = "//";

/// `QueryConstants.OAK_SCORE_EXPLANATION`.
const OAK_SCORE_EXPLANATION: &str = "oak:scoreExplanation";

/// `QueryConstants.REP_EXCERPT`.
const REP_EXCERPT: &str = "rep:excerpt";

/// `QueryConstants.REP_FACET`.
const REP_FACET: &str = "rep:facet";

/// `IndexConstants.INDEX_NAME_OPTION`: `OPTION(INDEX NAME x)`.
const INDEX_NAME_OPTION: &str = ":indexName";

/// `IndexConstants.INDEX_TAG_OPTION`: `OPTION(INDEX TAG x)`.
const INDEX_TAG_OPTION: &str = ":indexTag";

impl Filter {
    /// `restrictProperty(name, op, v, propertyType)`: one restriction from
    /// one operator (QE §4.3), added unless an `equals` one is already in
    /// the property's list. `value` `None` is Java's `null`;
    /// `property_type` `None` is `UNDEFINED` (the three-argument overload).
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary `equals` compares.
    pub(crate) fn restrict_property(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        value: Option<PropertyValue>,
        property_type: Option<PropertyType>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let restriction = build(property_name, operator, value, None, property_type);
        self.add_restriction(restriction, binaries)
    }

    /// [`restrict_property`](Self::restrict_property) of a value read
    /// from the property state `origin` (a join's, [`PropertyRestriction::origin`]).
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    pub(crate) fn restrict_property_from(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        value: Option<PropertyValue>,
        origin: crate::query::model::values::conversion::Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let mut restriction = build(property_name, operator, value, None, None);
        restriction.origin = origin;
        self.add_restriction(restriction, binaries)
    }

    /// [`restrict_property`](Self::restrict_property) with
    /// `PropertyValues.newString(units)`: a STRING value given as Java's
    /// UTF-16 units, kept exactly when they hold a lone surrogate (a
    /// `LikePattern` bound, QL §8.4) in the restriction's `value_units`.
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    #[cfg(test)]
    pub(crate) fn restrict_property_units(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        units: &[u16],
        property_type: Option<PropertyType>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let value = PropertyValue::single(PropertyType::String, Value::String(units.into()));
        let restriction = build(property_name, operator, Some(value), None, property_type);
        self.add_restriction(restriction, binaries)
    }

    /// `restrictPropertyAsList(name, list)`: an `IN` restriction, type
    /// `UNDEFINED`, added unless an `equals` one exists.
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    pub(crate) fn restrict_property_as_list(
        &mut self,
        property_name: impl Into<JavaText>,
        list: Vec<PropertyValue>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let mut restriction = PropertyRestriction::new(property_name.into());
        restriction.list = Some(list);
        self.add_restriction(restriction, binaries)
    }

    /// `addRestriction`: appended to the property's list (the key enters
    /// the `HashMap` with its first restriction) unless one already there
    /// `equals` it, compared in list order.
    fn add_restriction(
        &mut self,
        restriction: PropertyRestriction,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let existing = self.property_restrictions.get(&restriction.property_name);
        let deduper = self
            .restriction_index
            .entry_for(&restriction.property_name, existing);
        if let Some(key) = RestrictionKey::try_from_restriction(&restriction)
            && !deduper.has_unusual_units
        {
            if !deduper.keys.insert(key) {
                return Ok(());
            }
            deduper.indexed_len += 1;
            self.property_restrictions
                .put(restriction.property_name.clone(), restriction);
            return Ok(());
        }
        let unusual = restriction_has_unusual_units(&restriction);
        if deduper.has_unusual_units || unusual {
            for old in existing {
                if old.java_equals(&restriction, binaries)? {
                    return Ok(());
                }
            }
        } else {
            for &idx in &deduper.fallback {
                if existing[idx].java_equals(&restriction, binaries)? {
                    return Ok(());
                }
            }
        }
        if unusual {
            deduper.has_unusual_units = true;
        }
        deduper.fallback.push(existing.len());
        deduper.indexed_len += 1;
        self.property_restrictions
            .put(restriction.property_name.clone(), restriction);
        Ok(())
    }

    /// `restrictPath(addedPath, addedPathRestriction)`: intersect with the
    /// current path restriction (the table of QE §4.3). `None` is `/` (a
    /// path unknown while preparing). A `//…` path, a join's placeholder,
    /// only extends `pathPlan` with `<path><restriction>`.
    ///
    /// Where the intersection is empty the filter is
    /// [`set_always_false`](Self::set_always_false), and Oak's assignments
    /// after that call still run: a `PARENT` or `EXACT` path then replaces
    /// the root `EXACT` it left.
    pub(crate) fn restrict_path(
        &mut self,
        added_path: Option<impl Into<JavaText>>,
        added: PathRestriction,
    ) {
        let added_path = &added_path.map_or_else(|| JavaText::from("/"), Into::into);
        if added_path.lossy().starts_with(SPECIAL_PATH_PREFIX) {
            // A join's placeholder, which froe writes as Rust text.
            let mut plan = match self.path_plan.take() {
                None => String::new(),
                Some(plan) => plan + " && ",
            };
            plan.push_str(added_path.lossy());
            plan.push_str(added.java_text());
            self.path_plan = Some(plan);
            return;
        }
        let current = self.path_restriction;
        let path = &self.path.clone();
        match added {
            PathRestriction::NoRestriction => {}
            PathRestriction::Parent => {
                // PARENT after PARENT is ignored (it is fast anyway).
                if matches!(
                    current,
                    PathRestriction::Exact
                        | PathRestriction::AllChildren
                        | PathRestriction::DirectChildren
                ) && !is_ancestor(path, added_path)
                {
                    self.set_always_false();
                }
                self.path_restriction = PathRestriction::Parent;
                self.path = added_path.clone();
            }
            PathRestriction::Exact => {
                let empty = match current {
                    PathRestriction::NoRestriction => false,
                    PathRestriction::Parent => !is_ancestor(added_path, path),
                    PathRestriction::Exact => added_path != path,
                    PathRestriction::AllChildren => !is_ancestor(path, added_path),
                    PathRestriction::DirectChildren => parent_path(added_path) != *path,
                };
                if empty {
                    self.set_always_false();
                }
                self.path = added_path.clone();
                self.path_restriction = PathRestriction::Exact;
            }
            PathRestriction::AllChildren => match current {
                PathRestriction::NoRestriction => {
                    self.path = added_path.clone();
                    self.path_restriction = PathRestriction::AllChildren;
                }
                PathRestriction::Parent | PathRestriction::Exact => {
                    if !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::AllChildren => {
                    if is_ancestor(path, added_path) {
                        self.path = added_path.clone();
                    } else if path != added_path && !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::DirectChildren => {
                    if path != added_path && !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
            },
            PathRestriction::DirectChildren => match current {
                PathRestriction::NoRestriction => {
                    self.path = added_path.clone();
                    self.path_restriction = PathRestriction::DirectChildren;
                }
                PathRestriction::Parent => {
                    if !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::Exact => {
                    if parent_path(path) != *added_path {
                        self.set_always_false();
                    }
                }
                PathRestriction::AllChildren => {
                    if path != added_path && !is_ancestor(path, added_path) {
                        self.set_always_false();
                    } else {
                        self.path = added_path.clone();
                        self.path_restriction = PathRestriction::DirectChildren;
                    }
                }
                PathRestriction::DirectChildren => {
                    if path != added_path {
                        self.set_always_false();
                    }
                }
            },
        }
    }

    /// `restrictFulltextCondition(condition)`: appends to the deprecated
    /// list.
    pub(crate) fn restrict_fulltext_condition(&mut self, condition: String) {
        self.fulltext_conditions.push(condition);
    }

    /// `setFullTextConstraint(constraint)`.
    pub(crate) fn set_full_text_constraint(&mut self, constraint: Option<FullTextExpression>) {
        self.full_text_constraint = constraint;
    }

    /// `createFilter` step 2 (QE §4.2, QI §6.1): for each of the query's
    /// columns on this selector, by column name, `oak:scoreExplanation`
    /// adds `oak:scoreExplanation IS NOT NULL`, a name starting with
    /// `rep:excerpt` adds `rep:excerpt = '<name>'` and one starting with
    /// `rep:facet` adds `rep:facet = '<name>'`.
    ///
    /// # Errors
    ///
    /// None in practice: the values are strings, which `equals` compares
    /// without reading a binary.
    pub(crate) fn restrict_columns(&mut self, columns: &[Column]) -> Result<(), QueryError> {
        for column in columns {
            if column.selector_name != self.selector_name {
                continue;
            }
            let name = &column.column_name;
            if *name == OAK_SCORE_EXPLANATION {
                self.restrict_property(name, Operator::NotEqual, None, None, NO_STORE)?;
            } else if name.lossy().starts_with(REP_EXCERPT) {
                self.restrict_property(
                    REP_EXCERPT,
                    Operator::Equal,
                    Some(string(name.clone())),
                    None,
                    NO_STORE,
                )?;
            } else if name.lossy().starts_with(REP_FACET) {
                self.restrict_property(
                    REP_FACET,
                    Operator::Equal,
                    Some(string(name.clone())),
                    None,
                    NO_STORE,
                )?;
            }
        }
        Ok(())
    }

    /// `createFilter` step 5 (QE §4.2): `OPTION(INDEX NAME x)` adds
    /// `:indexName = 'x'`, then `OPTION(INDEX TAG t)` adds
    /// `:indexTag = 't'`.
    ///
    /// # Errors
    ///
    /// As [`restrict_columns`](Self::restrict_columns).
    pub(crate) fn restrict_options(&mut self) -> Result<(), QueryError> {
        if let Some(name) = self.query_options.index_name.clone() {
            self.restrict_property(
                INDEX_NAME_OPTION,
                Operator::Equal,
                Some(string(name.into())),
                None,
                NO_STORE,
            )?;
        }
        if let Some(tag) = self.query_options.index_tag.clone() {
            self.restrict_property(
                INDEX_TAG_OPTION,
                Operator::Equal,
                Some(string(tag.into())),
                None,
                NO_STORE,
            )?;
        }
        Ok(())
    }
}

/// `PropertyValues.newString(text)`.
fn string(text: JavaText) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text))
}

/// The units of a single STRING value that holds an unpaired surrogate,
/// which the restriction keeps in its `value_units`.
fn unpaired_units(value: Option<&PropertyValue>) -> Option<Vec<u16>> {
    match value?.values.as_slice() {
        [Value::String(text)] if text.has_unpaired_surrogate() => Some(text.units().into_owned()),
        _ => None,
    }
}

/// The restriction `restrictProperty` builds for `operator` (QE §4.3).
/// A STRING value holding an unpaired surrogate also sets `value_units`.
fn build(
    property_name: impl Into<JavaText>,
    operator: Operator,
    value: Option<PropertyValue>,
    value_units: Option<Vec<u16>>,
    property_type: Option<PropertyType>,
) -> PropertyRestriction {
    let value_units = value_units.or_else(|| unpaired_units(value.as_ref()));
    let mut restriction = PropertyRestriction::new(property_name.into());
    restriction.property_type = property_type;
    match operator {
        Operator::Equal => {
            restriction.first.clone_from(&value);
            restriction.last = value;
            restriction.first_including = true;
            restriction.last_including = true;
        }
        Operator::NotEqual => {
            // A null value leaves the "is not null" restriction.
            if value.is_some() {
                restriction.is_not = true;
                restriction.not = value;
            }
        }
        Operator::GreaterThan => restriction.first = value,
        Operator::GreaterOrEqual => {
            restriction.first = value;
            restriction.first_including = true;
        }
        Operator::LessThan => restriction.last = value,
        Operator::LessOrEqual => {
            restriction.last = value;
            restriction.last_including = true;
        }
        Operator::Like => {
            restriction.is_like = true;
            restriction.first = value;
        }
    }
    if restriction.first.is_some() || restriction.last.is_some() || restriction.not.is_some() {
        restriction.value_units = value_units;
    }
    restriction
}

impl PropertyRestriction {
    /// `equals` (Eclipse-generated): `first`, `firstIncluding`, `isLike`,
    /// `last`, `lastIncluding`, `isNot`, `not`, `list`, `propertyName` and
    /// `propertyType`, in that order, the first difference deciding. Values
    /// are equal when `compareTo` is 0 (`PropertyStateValue.equals`), so
    /// DECIMAL `1.0` equals `1.00`; a value carrying exact units compares
    /// them as `String.compareTo` would.
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary compared.
    pub(crate) fn java_equals(
        &self,
        other: &Self,
        binaries: &dyn BinaryContent,
    ) -> Result<bool, QueryError> {
        let mine = self.value_units.as_deref();
        let theirs = other.value_units.as_deref();
        Ok(optional_equal(
            self.first.as_ref(),
            mine,
            other.first.as_ref(),
            theirs,
            binaries,
        )? && self.first_including == other.first_including
            && self.is_like == other.is_like
            && optional_equal(
                self.last.as_ref(),
                mine,
                other.last.as_ref(),
                theirs,
                binaries,
            )?
            && self.last_including == other.last_including
            && self.is_not == other.is_not
            && optional_equal(
                self.not.as_ref(),
                mine,
                other.not.as_ref(),
                theirs,
                binaries,
            )?
            && lists_equal(self.list.as_deref(), other.list.as_deref(), binaries)?
            && self.property_name == other.property_name
            && self.property_type == other.property_type)
    }
}

/// `a == null ? b == null : a.equals(b)`.
fn optional_equal(
    first: Option<&PropertyValue>,
    first_units: Option<&[u16]>,
    second: Option<&PropertyValue>,
    second_units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    match (first, second) {
        (None, None) => Ok(true),
        (Some(first), Some(second)) => {
            if first_units.is_none() && second_units.is_none() {
                return equal(first, second, binaries).map_err(ValueError::into_query_error);
            }
            // `compareTo` of two single STRING values compares their units;
            // any other shape differs from a STRING with exact units.
            Ok(
                match (
                    string_units(first, first_units),
                    string_units(second, second_units),
                ) {
                    (Some(first), Some(second)) => first == second,
                    _ => false,
                },
            )
        }
        _ => Ok(false),
    }
}

/// The units of a single STRING value: `units` when it carries them.
fn string_units(value: &PropertyValue, units: Option<&[u16]>) -> Option<Vec<u16>> {
    if value.property_type != PropertyType::String || value.values.len() != 1 {
        return None;
    }
    if let Some(units) = units {
        return Some(units.to_vec());
    }
    match value.values.first() {
        Some(Value::String(text)) => Some(text.units().into_owned()),
        _ => None,
    }
}

/// `ArrayList.equals` under the null test: the same length and each pair
/// `equals`.
fn lists_equal(
    first: Option<&[PropertyValue]>,
    second: Option<&[PropertyValue]>,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    match (first, second) {
        (None, None) => Ok(true),
        (Some(first), Some(second)) => {
            if first.len() != second.len() {
                return Ok(false);
            }
            for (a, b) in first.iter().zip(second) {
                if !equal(a, b, binaries).map_err(ValueError::into_query_error)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
#[path = "restrict_tests.rs"]
mod tests;
