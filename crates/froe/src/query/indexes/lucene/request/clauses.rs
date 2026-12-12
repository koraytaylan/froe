//! `addNonFullTextConstraints` and the queries it builds: the node-type
//! clause, the path clause, and one query per property restriction
//! (`createQuery`, `createLikeQuery`, `createNodeNameQuery`,
//! `addReferenceConstraint`) — QI §3.5.1–§3.5.4.
//!
//! Every value is read as Oak's `PropertyValue.getValue(Type)` reads the
//! state it is ([`PropertyRestriction::origin`]): in memory for literals,
//! bind values and their conversions; a segment state for a join's value
//! from the other side's row. The two reads differ only in a DATE read of
//! a non-DATE value (the stored text against `ISO8601.format`).

use super::{RequestPlan, RequestProperty, RequestReader, add_clause, boolean};
use crate::index::IndexError;
use crate::index::lucene::analysis::field_names::ANCESTORS;
use crate::index::lucene::analysis::numeric::date_to_long;
use crate::index::lucene::search::api::{NumericBounds, Occur, Query, SearchError, Term};
use crate::index::lucene::search::reader::segment::index_error;
use crate::query::QueryError;
use crate::query::indexes::property::{NULL_POINTER_EXCEPTION, parent_path, relativize};
use crate::query::indexes::type_registry::{TypeSet, with_null};
use crate::query::model::filter::{PathRestriction, PropertyRestriction};
use crate::query::model::index_api::IndexPlan;
use crate::query::model::values::conversion::{
    BinaryContent, ILLEGAL_STATE, NULL_POINTER, Origin, ValueError,
};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

/// `FieldNames.PATH`.
pub(crate) const PATH: &str = ":path";
/// `FieldNames.PATH_DEPTH`.
pub(crate) const PATH_DEPTH: &str = ":depth";
/// `FieldNames.NULL_PROPS`.
pub(crate) const NULL_PROPS: &str = ":nullProps";
/// `FieldNames.NOT_NULL_PROPS`.
pub(crate) const NOT_NULL_PROPS: &str = ":notNullProps";
/// `FieldNames.NODE_NAME`.
pub(crate) const NODE_NAME: &str = ":nodeName";
/// `JcrConstants.JCR_PRIMARYTYPE`.
const JCR_PRIMARY_TYPE: &str = "jcr:primaryType";
/// `JcrConstants.JCR_MIXINTYPES`.
const JCR_MIXIN_TYPES: &str = "jcr:mixinTypes";
/// `JcrConstants.JCR_PATH`.
const JCR_PATH: &str = "jcr:path";
/// `QueryConstants.REP_EXCERPT`, `OAK_SCORE_EXPLANATION`, `REP_FACET`,
/// and `IndexConstants.INDEX_TAG_OPTION`, `INDEX_NAME_OPTION`: the
/// restrictions the loop skips.
const SKIPPED: [&str; 5] = [
    "rep:excerpt",
    "oak:scoreExplanation",
    "rep:facet",
    ":indexTag",
    ":indexName",
];
/// `QueryConstants.RESTRICTION_LOCAL_NAME`.
const LOCAL_NAME: &str = ":localname";
/// `NumericUtils.PRECISION_STEP_DEFAULT`.
const PRECISION_STEP: i32 = 4;
/// `java.lang.RuntimeException`.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// `addNonFullTextConstraints(qs, plan, reader)` (QI §3.5.1): the node-type
/// clause, the path clause, then a query per property restriction in the
/// filter's `ArrayListValuedHashMap` order.
///
/// # Errors
///
/// `getPathRestriction`'s `relativize`, every error of the queries
/// built, and `TooManyClauses` from any `BooleanQuery.add` past `limit`,
/// raised where Oak's add throws it.
pub(crate) fn add_non_full_text_constraints(
    qs: &mut Vec<Query>,
    plan: &IndexPlan,
    plan_result: &dyn RequestPlan,
    reader: Option<RequestReader<'_, '_>>,
    binaries: &dyn BinaryContent,
    limit: usize,
) -> Result<(), QueryError> {
    let filter = &plan.filter;
    if !filter.matches_all_types {
        add_node_type_constraints(qs, plan, plan_result, limit)?;
    }
    add_path_constraint(qs, plan, plan_result, limit)?;

    for restriction in filter.property_restrictions.values() {
        // A name holding an unpaired surrogate is none of the names below
        // and has no definition: no stored name holds one.
        let Some(name) = restriction.property_name.as_str() else {
            continue;
        };
        if SKIPPED[..3].contains(&name) {
            continue;
        }
        if name == LOCAL_NAME {
            if plan_result.evaluate_node_name_restriction() {
                qs.push(create_node_name_query(restriction, binaries)?);
            }
            continue;
        }
        if SKIPPED[3..].contains(&name) {
            continue;
        }
        if let Some(first) = equality_value(restriction) {
            let first: Vec<u16> =
                string_units(first, restriction.value_units.as_deref(), binaries)?
                    .into_iter()
                    .filter(|&unit| unit != u16::from(b'\\'))
                    .collect();
            if name == JCR_PATH {
                qs.push(term_query(new_path_term(&first)));
                continue;
            } else if name == "*" {
                qs.push(reference_constraint(&first, reader, limit)?);
                continue;
            }
        }
        let Some(definition) = plan_result.property_definition(name) else {
            continue;
        };
        qs.push(create_query(
            plan_result.property_name(name),
            restriction,
            definition,
            binaries,
            limit,
        )?);
    }
    Ok(())
}

/// The image JDK's helpful message for Lucene 4.7.2's
/// `BytesRef.copyChars(text)` over `null` (`text.length()`), the form the
/// image's other helpful messages take; derived from the Lucene source,
/// as no caller shows it.
const TERM_NULL_MESSAGE: &str =
    "Cannot invoke \"java.lang.CharSequence.length()\" because \"text\" is null";

/// `addNodeTypeConstraints`: a `SHOULD` term per primary type when the
/// rule indexes `jcr:primaryType`, then per mixin when it indexes
/// `jcr:mixinTypes`, each in the filter's `HashSet` order; nothing when
/// neither adds a clause.
fn add_node_type_constraints(
    qs: &mut Vec<Query>,
    plan: &IndexPlan,
    plan_result: &dyn RequestPlan,
    limit: usize,
) -> Result<(), QueryError> {
    let filter = &plan.filter;
    let mut clauses = Vec::new();
    for (indexed, field, set) in [
        (
            plan_result.primary_type_indexed(),
            JCR_PRIMARY_TYPE,
            TypeSet::PrimaryTypes,
        ),
        (
            plan_result.mixin_types_indexed(),
            JCR_MIXIN_TYPES,
            TypeSet::MixinTypes,
        ),
    ] {
        if !indexed {
            continue;
        }
        let names = match set {
            TypeSet::PrimaryTypes => &filter.primary_types,
            _ => &filter.mixin_types,
        };
        for name in with_null(names, filter.null_in(set)) {
            // `new Term(field, null)`: Lucene's `BytesRef(CharSequence)`
            // reads `text.length()` (task 1375's F7b). `loadDocs` catches
            // it (no rows); a plan text fails on the selector's own `null`
            // name first, so its message is never shown.
            let Some(name) = name else {
                return Err(QueryError::new(NULL_POINTER_EXCEPTION, TERM_NULL_MESSAGE));
            };
            let query = text_term_query(field, &name);
            add_clause(&mut clauses, query, Occur::Should, limit)?;
        }
    }
    if !clauses.is_empty() {
        qs.push(boolean(clauses));
    }
    Ok(())
}

/// The path clause of `addNonFullTextConstraints` (QI §3.5.1 step 2).
fn add_path_constraint(
    qs: &mut Vec<Query>,
    plan: &IndexPlan,
    plan_result: &dyn RequestPlan,
    limit: usize,
) -> Result<(), QueryError> {
    let filter = &plan.filter;
    let path = path_restriction(plan)?;
    let units: Vec<u16> = path.encode_utf16().collect();
    match filter.path_restriction {
        PathRestriction::AllChildren => {
            if plan_result.evaluate_path_restrictions() && path != "/" {
                qs.push(term_query(new_ancestor_term(&units)));
            }
        }
        PathRestriction::DirectChildren => {
            if plan_result.evaluate_path_restrictions() {
                let depth = path_depth(&path)
                    .wrapping_add(plan_result.parent_depth())
                    .wrapping_add(1);
                let mut clauses = Vec::with_capacity(2);
                let ancestor = term_query(new_ancestor_term(&units));
                add_clause(&mut clauses, ancestor, Occur::Must, limit)?;
                add_clause(
                    &mut clauses,
                    int_range(PATH_DEPTH, depth),
                    Occur::Must,
                    limit,
                )?;
                qs.push(boolean(clauses));
            }
        }
        PathRestriction::Exact => push_path_term(qs, &path, plan_result),
        PathRestriction::Parent => {
            if path == "/" {
                // No parent of the root: a path no document has.
                qs.push(text_term_query(PATH, "///"));
            } else {
                push_path_term(qs, parent_path(&path), plan_result);
            }
        }
        PathRestriction::NoRestriction => {}
    }
    Ok(())
}

/// `TermQuery(newPathTerm(path))`, or for a transformed plan
/// `newPathTerm(path + parentPathSegment)` unless the segment has a `*`
/// element, when nothing is added.
fn push_path_term(qs: &mut Vec<Query>, path: &str, plan_result: &dyn RequestPlan) {
    if plan_result.is_path_transformed() {
        let segment = plan_result.parent_path_segment();
        if !segment.split('/').any(|element| element == "*") {
            let full: Vec<u16> = path.encode_utf16().chain(segment.encode_utf16()).collect();
            qs.push(term_query(new_path_term(&full)));
        }
    } else {
        let units: Vec<u16> = path.encode_utf16().collect();
        qs.push(term_query(new_path_term(&units)));
    }
}

/// `FulltextIndex.getPathRestriction(plan)`: the filter's path, or
/// `"/" + relativize(pathPrefix, path)` for a plan with a path prefix.
///
/// # Errors
///
/// `relativize`'s `IllegalArgumentException` for a path outside the
/// prefix.
///
/// A path holding an unpaired surrogate is read as U+FFFD, as the path
/// term's UTF-8 bytes read it.
pub(crate) fn path_restriction(plan: &IndexPlan) -> Result<String, QueryError> {
    let path = plan.filter.path.lossy();
    if plan.path_prefix.is_empty() {
        return Ok(path.to_owned());
    }
    Ok(format!("/{}", relativize(&plan.path_prefix, path)?))
}

/// `PathUtils.getDepth(path)`: 0 for `""` and `/`, else the number of
/// elements.
fn path_depth(path: &str) -> i32 {
    if path.is_empty() || path == "/" {
        return 0;
    }
    let body = path.strip_prefix('/').unwrap_or(path);
    let slashes = body.bytes().filter(|&byte| byte == b'/').count();
    i32::try_from(slashes).map_or(i32::MAX, |count| count.wrapping_add(1))
}

/// The `first` of an inclusive equality: `pr.first != null &&
/// pr.first.equals(pr.last) && pr.firstIncluding && pr.lastIncluding`.
/// Only `EQUAL` sets both bounds, to one value object, so `equals` is its
/// reference test and holds whenever both are set (`PropertyRestriction`'s
/// docs, task 1321).
fn equality_value(restriction: &PropertyRestriction) -> Option<&PropertyValue> {
    match (&restriction.first, &restriction.last) {
        (Some(first), Some(_)) if restriction.first_including && restriction.last_including => {
            Some(first)
        }
        _ => None,
    }
}

/// `value.getValue(Type.STRING)` as UTF-16: the restriction's exact units
/// when it carries them, else the value's text.
///
/// # Errors
///
/// The conversion's exception (an array read as one value).
fn string_units(
    value: &PropertyValue,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Vec<u16>, QueryError> {
    if let Some(units) = units
        && value.property_type == PropertyType::String
        && !value.is_array
    {
        return Ok(units.to_vec());
    }
    match value
        .value_as(PropertyType::String, Origin::Memory, binaries)
        .map_err(ValueError::into_query_error)?
    {
        Value::String(text) => Ok(text.units().into_owned()),
        _ => unreachable!("a STRING read gives a string"),
    }
}

/// `new Term(field, text)`: the bytes `UnicodeUtil.UTF16toUTF8` writes,
/// U+FFFD for a lone surrogate.
fn term(field: &str, units: &[u16]) -> Term {
    Term {
        field: field.into(),
        bytes: String::from_utf16_lossy(units).into_bytes(),
    }
}

/// `new TermQuery(term)`.
fn term_query(term: Term) -> Query {
    Query::Term { term, boost: 1.0 }
}

/// `new TermQuery(new Term(field, text))` for a text with no lone
/// surrogate.
fn text_term_query(field: &str, text: &str) -> Query {
    term_query(Term {
        field: field.into(),
        bytes: text.as_bytes().to_vec(),
    })
}

/// `TermFactory.preparePath`: `/` prefixed unless the path is `/` or
/// starts with it.
fn prepare_path(path: &[u16]) -> Vec<u16> {
    let slash = u16::from(b'/');
    if path.first() == Some(&slash) {
        return path.to_vec();
    }
    std::iter::once(slash).chain(path.iter().copied()).collect()
}

/// `TermFactory.newPathTerm`.
fn new_path_term(path: &[u16]) -> Term {
    term(PATH, &prepare_path(path))
}

/// `TermFactory.newAncestorTerm`.
fn new_ancestor_term(path: &[u16]) -> Term {
    term(ANCESTORS, &prepare_path(path))
}

/// `NumericRangeQuery.newIntRange(field, value, value, true, true)`.
fn int_range(field: &str, value: i32) -> Query {
    numeric(
        field,
        NumericBounds::Int {
            min: Some(value),
            max: Some(value),
        },
        true,
        true,
    )
}

/// A `NumericRangeQuery` at precision step 4.
fn numeric(field: &str, bounds: NumericBounds, min_inclusive: bool, max_inclusive: bool) -> Query {
    Query::NumericRange {
        field: field.to_owned(),
        precision_step: PRECISION_STEP,
        bounds,
        min_inclusive,
        max_inclusive,
        boost: 1.0,
    }
}

/// `NumericRangeQuery.newLongRange`.
fn long_range(field: &str, min: Option<i64>, max: Option<i64>, low: bool, high: bool) -> Query {
    numeric(field, NumericBounds::Long { min, max }, low, high)
}

/// `NumericRangeQuery.newDoubleRange`.
fn double_range(field: &str, min: Option<f64>, max: Option<f64>, low: bool, high: bool) -> Query {
    numeric(field, NumericBounds::Double { min, max }, low, high)
}

/// `TermRangeQuery(field, lower, upper, …)`.
fn term_range(
    field: &str,
    lower: Option<&[u16]>,
    upper: Option<&[u16]>,
    include_lower: bool,
    include_upper: bool,
) -> Query {
    let bytes = |units: &[u16]| String::from_utf16_lossy(units).into_bytes();
    Query::TermRange {
        field: field.into(),
        lower: lower.map(bytes),
        upper: upper.map(bytes),
        include_lower,
        include_upper,
        boost: 1.0,
    }
}

/// `FulltextIndex.determinePropertyType(defn, pr)`: the definition's type
/// when defined, else the restriction's `propertyType`, else the type of
/// `first`, `last` or the list's first value; `None` is `UNDEFINED`.
fn determine_property_type(
    definition: &RequestProperty,
    restriction: &PropertyRestriction,
) -> Option<PropertyType> {
    let from_restriction = restriction.property_type.or_else(|| {
        restriction
            .first
            .as_ref()
            .or(restriction.last.as_ref())
            .or_else(|| restriction.list.as_ref().and_then(|list| list.first()))
            .map(|value| value.property_type)
    });
    definition.property_type.or(from_restriction)
}

/// `value.getValue(type)` of the state `origin`.
fn read(
    value: &PropertyValue,
    target: PropertyType,
    origin: Origin,
    binaries: &dyn BinaryContent,
) -> Result<Value, QueryError> {
    value
        .value_as(target, origin, binaries)
        .map_err(ValueError::into_query_error)
}

/// `value.getValue(Type.LONG)`.
fn long_value(
    value: &PropertyValue,
    origin: Origin,
    binaries: &dyn BinaryContent,
) -> Result<i64, QueryError> {
    let Value::Long(number) = read(value, PropertyType::Long, origin, binaries)? else {
        unreachable!("a LONG read gives a long")
    };
    Ok(number)
}

/// `value.getValue(Type.DOUBLE)`.
fn double_value(
    value: &PropertyValue,
    origin: Origin,
    binaries: &dyn BinaryContent,
) -> Result<f64, QueryError> {
    let Value::Double(number) = read(value, PropertyType::Double, origin, binaries)? else {
        unreachable!("a DOUBLE read gives a double")
    };
    Ok(number)
}

/// `FieldFactory.dateToLong(value.getValue(Type.DATE))`, with its
/// `RuntimeException` for a date Jackrabbit's `ISO8601.parse` refuses.
fn date_value(
    value: &PropertyValue,
    origin: Origin,
    binaries: &dyn BinaryContent,
) -> Result<i64, QueryError> {
    let Value::Date(text) = read(value, PropertyType::Date, origin, binaries)? else {
        unreachable!("a DATE read gives a date")
    };
    date_to_long(&text).map_err(|_| {
        QueryError::new(
            RUNTIME_EXCEPTION,
            format!(
                "Unable to parse the provided date field : {text} to convert to millis. \
                 Supported format is ±YYYY-MM-DDThh:mm:ss.SSSTZD"
            ),
        )
    })
}

/// How one numeric column of `createQuery` reads and queries its values.
struct NumericColumn<T> {
    /// `getValue(…)` of the column's type.
    convert: fn(&PropertyValue, Origin, &dyn BinaryContent) -> Result<T, QueryError>,
    /// `NumericRangeQuery.newLongRange` or `newDoubleRange`.
    range: fn(&str, Option<T>, Option<T>, bool, bool) -> Query,
    /// The not-null range: `Long.MIN_VALUE..Long.MAX_VALUE`, or
    /// `Double.MIN_VALUE..Double.MAX_VALUE`.
    everything: (T, T),
    /// DATE converts `not` with the bounds, before choosing a row; LONG
    /// and DOUBLE only in the `!=` row.
    eager_not: bool,
}

/// `createQuery(propertyName, pr, defn)` (QI §3.5.2): one restriction's
/// query on the field `property_name`.
///
/// # Errors
///
/// A bound that does not convert to the property's type (QI §8.2 #17), a
/// stored binary that cannot be read, and `TooManyClauses` from an `IN`
/// list's add past `limit` (each value is converted before its add).
pub(crate) fn create_query(
    property_name: &str,
    restriction: &PropertyRestriction,
    definition: &RequestProperty,
    binaries: &dyn BinaryContent,
    limit: usize,
) -> Result<Query, QueryError> {
    let property_type = determine_property_type(definition, restriction);
    if restriction.is_null_restriction() {
        return Ok(text_term_query(NULL_PROPS, &definition.name));
    }
    if restriction.is_not_null_restriction() && definition.not_null_check_enabled {
        return Ok(text_term_query(NOT_NULL_PROPS, &definition.name));
    }
    let query = match property_type {
        Some(PropertyType::Date) => numeric_query(
            property_name,
            restriction,
            &NumericColumn {
                convert: date_value,
                range: long_range,
                everything: (i64::MIN, i64::MAX),
                eager_not: true,
            },
            binaries,
            limit,
        )?,
        Some(PropertyType::Double) => numeric_query(
            property_name,
            restriction,
            // `Double.MIN_VALUE` is the smallest positive double: zero,
            // negatives and the infinities are not matched (QI §3.5.2).
            &NumericColumn {
                convert: double_value,
                range: double_range,
                everything: (f64::from_bits(1), f64::MAX),
                eager_not: false,
            },
            binaries,
            limit,
        )?,
        Some(PropertyType::Long) => numeric_query(
            property_name,
            restriction,
            &NumericColumn {
                convert: long_value,
                range: long_range,
                everything: (i64::MIN, i64::MAX),
                eager_not: false,
            },
            binaries,
            limit,
        )?,
        _ => string_query(property_name, restriction, binaries, limit)?,
    };
    query.ok_or_else(|| not_handled(restriction, definition, binaries))
}

/// The DATE, DOUBLE and LONG columns of `createQuery`, in Oak's row order;
/// `None` where no row applies. `isLike` is not tested: a LIKE pattern is
/// converted as a lower bound and fails (QI §3.5.2).
fn numeric_query<T: Copy>(
    field: &str,
    pr: &PropertyRestriction,
    column: &NumericColumn<T>,
    binaries: &dyn BinaryContent,
    limit: usize,
) -> Result<Option<Query>, QueryError> {
    let convert = |value: &PropertyValue| (column.convert)(value, pr.origin, binaries);
    let first = pr.first.as_ref().map(convert).transpose()?;
    let last = pr.last.as_ref().map(convert).transpose()?;
    let eager_not = if column.eager_not {
        pr.not.as_ref().map(convert).transpose()?
    } else {
        None
    };
    let range = column.range;
    Ok(if equality_value(pr).is_some() {
        Some(range(field, first, first, true, true))
    } else if first.is_some() && last.is_some() {
        Some(range(
            field,
            first,
            last,
            pr.first_including,
            pr.last_including,
        ))
    } else if first.is_some() {
        Some(range(field, first, None, pr.first_including, true))
    } else if last.is_some() {
        Some(range(field, None, last, true, pr.last_including))
    } else if let Some(list) = &pr.list {
        let mut clauses = Vec::with_capacity(list.len());
        for value in list {
            let number = Some(convert(value)?);
            let query = range(field, number, number, true, true);
            add_clause(&mut clauses, query, Occur::Should, limit)?;
        }
        Some(boolean(clauses))
    } else if pr.is_not_null_restriction() {
        let (low, high) = column.everything;
        Some(range(field, Some(low), Some(high), true, true))
    } else if let (true, Some(not)) = (pr.is_not, &pr.not) {
        let number = match eager_not {
            Some(number) => number,
            None => convert(not)?,
        };
        let number = Some(number);
        let mut clauses = Vec::with_capacity(1);
        let query = range(field, number, number, true, true);
        add_clause(&mut clauses, query, Occur::MustNot, limit)?;
        Some(boolean(clauses))
    } else {
        None
    })
}

/// The STRING (default) column of `createQuery`: `isLike` first, then the
/// rows of QI §3.5.2 over the values' text.
fn string_query(
    property_name: &str,
    pr: &PropertyRestriction,
    binaries: &dyn BinaryContent,
    limit: usize,
) -> Result<Option<Query>, QueryError> {
    let units = pr.value_units.as_deref();
    if pr.is_like {
        let Some(first) = &pr.first else {
            return Err(QueryError::new(NULL_POINTER, String::new()));
        };
        return Ok(Some(create_like_query(
            property_name,
            &string_units(first, units, binaries)?,
        )));
    }
    let first = pr
        .first
        .as_ref()
        .map(|v| string_units(v, units, binaries))
        .transpose()?;
    let last = pr
        .last
        .as_ref()
        .map(|v| string_units(v, units, binaries))
        .transpose()?;
    Ok(if equality_value(pr).is_some() {
        first.map(|first| term_query(term(property_name, &first)))
    } else if first.is_some() && last.is_some() {
        Some(term_range(
            property_name,
            first.as_deref(),
            last.as_deref(),
            pr.first_including,
            pr.last_including,
        ))
    } else if first.is_some() {
        Some(term_range(
            property_name,
            first.as_deref(),
            None,
            pr.first_including,
            true,
        ))
    } else if last.is_some() {
        Some(term_range(
            property_name,
            None,
            last.as_deref(),
            true,
            pr.last_including,
        ))
    } else if let Some(list) = &pr.list {
        let mut clauses = Vec::with_capacity(list.len());
        for value in list {
            let text = string_units(value, None, binaries)?;
            let query = term_query(term(property_name, &text));
            add_clause(&mut clauses, query, Occur::Should, limit)?;
        }
        Some(boolean(clauses))
    } else if pr.is_not_null_restriction() {
        Some(term_range(property_name, None, None, true, true))
    } else if let (true, Some(not)) = (pr.is_not, &pr.not) {
        let text = string_units(not, units, binaries)?;
        let mut clauses = Vec::with_capacity(1);
        let query = term_query(term(property_name, &text));
        add_clause(&mut clauses, query, Occur::MustNot, limit)?;
        Some(boolean(clauses))
    } else {
        None
    })
}

/// The `IllegalStateException("PropertyRestriction not handled …")` that
/// ends `createQuery`.
///
/// Unreachable for every restriction Oak's engine builds: it needs a
/// restriction with no bound, no list and no `NOT_EQUAL` value whose two
/// `including` flags differ, which only `restrictProperty(>=, null)` or
/// `(<=, null)` would make, and `ComparisonImpl.restrict` never restricts
/// with a `null` value. Oak appends `PropertyDefinition.toString()`, every
/// field of the definition; froe names the definition instead.
fn not_handled(
    pr: &PropertyRestriction,
    definition: &RequestProperty,
    binaries: &dyn BinaryContent,
) -> QueryError {
    let text = pr.to_java_string(binaries).unwrap_or_default();
    QueryError::new(
        ILLEGAL_STATE,
        format!(
            "PropertyRestriction not handled {text} for index PropertyDefinition{{name='{}', …}}",
            definition.name
        ),
    )
}

/// `QueryUtils.sqlLikeToLuceneWildcardQuery`: each `%` and `_` preceded by
/// an even number of `\` becomes `*` and `?`; the backslashes stay.
pub(crate) fn sql_like_to_lucene_wildcard(pattern: &[u16]) -> Vec<u16> {
    let backslash = u16::from(b'\\');
    let mut out = pattern.to_vec();
    for position in 0..out.len() {
        for (old, new) in [(b'%', b'*'), (b'_', b'?')] {
            if out[position] == u16::from(old) {
                let escapes = out[..position]
                    .iter()
                    .rev()
                    .take_while(|&&unit| unit == backslash)
                    .count();
                if escapes % 2 == 0 {
                    out[position] = u16::from(new);
                }
            }
        }
    }
    out
}

/// `createLikeQuery(name, first)` (QI §3.5.3): always a `WildcardQuery` —
/// Oak's `PrefixQuery` branch tests `indexOf(…) == length`, which
/// `String.indexOf` never returns — on `:path` (with `newPathTerm`'s `/`)
/// for `jcr:path`.
fn create_like_query(name: &str, first: &[u16]) -> Query {
    let pattern = sql_like_to_lucene_wildcard(first);
    let term = if name == JCR_PATH {
        new_path_term(&pattern)
    } else {
        term(name, &pattern)
    };
    Query::Wildcard { term, boost: 1.0 }
}

/// `createNodeNameQuery(pr)`: `:nodeName` equality or LIKE, else Oak's
/// `IllegalStateException`.
fn create_node_name_query(
    pr: &PropertyRestriction,
    binaries: &dyn BinaryContent,
) -> Result<Query, QueryError> {
    let units = pr.value_units.as_deref();
    let first = pr
        .first
        .as_ref()
        .map(|v| string_units(v, units, binaries))
        .transpose()?;
    if equality_value(pr).is_some()
        && let Some(first) = &first
    {
        return Ok(term_query(term(NODE_NAME, first)));
    }
    if pr.is_like {
        let Some(first) = &first else {
            return Err(QueryError::new(NULL_POINTER, String::new()));
        };
        return Ok(create_like_query(NODE_NAME, first));
    }
    let text = pr.to_java_string(binaries)?;
    Err(QueryError::new(
        ILLEGAL_STATE,
        format!("For nodeName queries only EQUALS and LIKE are supported {text}"),
    ))
}

/// `addReferenceConstraint(uuid, qs, reader)` (QI §3.5.4): while planning
/// `TermQuery(*:uuid)`; while executing a `BooleanQuery` of a `SHOULD`
/// term per indexed field, in `MultiFields.getIndexedFields`' `HashSet`
/// order (`IndexReaderView::indexed_fields`, task 1342).
fn reference_constraint(
    uuid: &[u16],
    reader: Option<RequestReader<'_, '_>>,
    limit: usize,
) -> Result<Query, QueryError> {
    let Some(reader) = reader else {
        return Ok(term_query(term("*", uuid)));
    };
    let fields = reader
        .view
        .indexed_fields()
        .map_err(|error| search_error(&error))?;
    let mut clauses = Vec::new();
    for field in fields.iter() {
        add_clause(
            &mut clauses,
            term_query(term(field, uuid)),
            Occur::Should,
            limit,
        )?;
    }
    Ok(boolean(clauses))
}

/// A reader failure as the query error: a refusal stays one (task 1348's
/// `SearchError::Refused`, and an index file froe refuses to read); any
/// other is the exception `loadDocs` catches. Oak's `getIndexedFields`
/// reads field infos already open and cannot fail; froe reads them here.
fn search_error(error: &SearchError) -> QueryError {
    if let SearchError::Refused { rule, message } = error {
        return QueryError::refused(rule, message.clone());
    }
    if let Some(IndexError::Refused { rule, reason, .. }) = index_error(error) {
        return QueryError::refused(rule, reason.clone());
    }
    QueryError::new(RUNTIME_EXCEPTION, error.to_string())
}
