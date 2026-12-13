//! The string forms of a filter (QE §4.3): `PathRestriction.toString`,
//! `FilterImpl.getPathPlan`, `PropertyRestriction.toString` and
//! `FilterImpl.toString` — the text plans print and the key
//! `PropertyIndex` re-plans on (QI §2.2).
//!
//! Ported from Oak 1.90.0 `oak-query-spi` `spi/query/Filter.java` and
//! `oak-core` `query/index/FilterImpl.java` (Apache-2.0).
//!
//! A restriction prints its values with `PropertyStateValue.toString()`,
//! which reads a stored binary (a join's value, see the module docs of
//! [`super`]), and can hold a lone surrogate (`value_units`), so the
//! restriction and filter forms are fallible and come as Java's UTF-16
//! units ([`PropertyRestriction::java_text`], [`Filter::java_text`]) or as
//! a `String` with U+FFFD for a lone surrogate (`to_java_string`).
//! `PathRestriction` alone is `Display`.

use std::fmt;

use crate::query::QueryError;
use crate::query::model::values::compare::internal_string;
use crate::query::model::values::conversion::{BinaryContent, ValueError};
use crate::query::model::values::{JavaText, PropertyValue};

use super::{Filter, PathRestriction, PropertyRestriction};

impl PathRestriction {
    /// `toString()`: `*`, `/..`, the empty text, `/*` or `//*`.
    pub(crate) fn java_text(self) -> &'static str {
        match self {
            Self::NoRestriction => "*",
            Self::Parent => "/..",
            Self::Exact => "",
            Self::DirectChildren => "/*",
            Self::AllChildren => "//*",
        }
    }
}

impl fmt::Display for PathRestriction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.java_text())
    }
}

/// Appends `text`'s UTF-16 units.
fn push(out: &mut Vec<u16>, text: &str) {
    out.extend(text.encode_utf16());
}

/// `String.trim()`: every unit up to U+0020 removed from both ends.
fn java_trim(units: &[u16]) -> &[u16] {
    let start = units
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |last| last + 1);
    &units[start..end]
}

impl Filter {
    /// `getPathPlan()`: the path (empty for `/`) and its restriction, then
    /// ` && ` and the join placeholders when there are any — `/a//*`, `*`,
    /// `/a/b`.
    pub(crate) fn path_plan_text(&self) -> JavaText {
        let mut text = if self.path == "/" {
            JavaText::default()
        } else {
            self.path.clone()
        };
        text.push_str(self.path_restriction.java_text());
        if let Some(plan) = &self.path_plan {
            text.push_str(" && ");
            text.push_str(plan);
        }
        text
    }

    /// `toString()` as UTF-16: `Filter(always false)`, or
    /// `Filter(query=<statement>[ fullText=<ft>], path=<path plan>[,
    /// property=[<name>=[<restriction>, …], …]])`, names in `TreeMap`
    /// (`String.compareTo`) order and each list as `ArrayList.toString()`.
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary a restriction holds.
    pub(crate) fn java_text(&self, binaries: &dyn BinaryContent) -> Result<Vec<u16>, QueryError> {
        let mut out = Vec::new();
        if self.always_false {
            push(&mut out, "Filter(always false)");
            return Ok(out);
        }
        push(&mut out, "Filter(query=");
        out.extend_from_slice(&self.query_statement.units());
        if let Some(full_text) = &self.full_text_constraint {
            push(&mut out, " fullText=");
            out.extend_from_slice(&full_text.text_form().units());
        }
        push(&mut out, ", path=");
        out.extend_from_slice(&self.path_plan_text().units());
        if !self.property_restrictions.is_empty() {
            push(&mut out, ", property=[");
            let mut entries: Vec<(&JavaText, &[PropertyRestriction])> =
                self.property_restrictions.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (index, (name, list)) in entries.into_iter().enumerate() {
                if index > 0 {
                    push(&mut out, ", ");
                }
                out.extend_from_slice(&name.units());
                push(&mut out, "=[");
                for (position, restriction) in list.iter().enumerate() {
                    if position > 0 {
                        push(&mut out, ", ");
                    }
                    out.extend(restriction.java_text(binaries)?);
                }
                push(&mut out, "]");
            }
            push(&mut out, "]");
        }
        push(&mut out, ")");
        Ok(out)
    }

    /// [`java_text`](Self::java_text) as a `String`, a lone surrogate as
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// As [`java_text`](Self::java_text).
    #[cfg(test)]
    pub(crate) fn to_java_string(
        &self,
        binaries: &dyn BinaryContent,
    ) -> Result<String, QueryError> {
        Ok(String::from_utf16_lossy(&self.java_text(binaries)?))
    }
}

impl PropertyRestriction {
    /// `toString()` as UTF-16: `(<from-to> + " " + <list>).trim()`.
    ///
    /// The from-to part is `is null`, `is not null`, the one text when
    /// `first` and `last` print alike (absent prints empty, so a
    /// `NOT_EQUAL` with a value prints nothing), or the bounds as
    /// `[first..last]`, with `(` or `)` for an exclusive bound and no
    /// bracket beside an absent one. The list part is `in(v1, v2)`.
    /// `isNot`, `not` and `isLike` print nothing.
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary.
    pub(crate) fn java_text(&self, binaries: &dyn BinaryContent) -> Result<Vec<u16>, QueryError> {
        let mut out = self.range_text(binaries)?;
        out.push(u16::from(b' '));
        if let Some(list) = &self.list {
            push(&mut out, "in(");
            for (index, value) in list.iter().enumerate() {
                if index > 0 {
                    push(&mut out, ", ");
                }
                out.extend(value_text(value, None, binaries)?);
            }
            push(&mut out, ")");
        }
        Ok(java_trim(&out).to_vec())
    }

    /// [`java_text`](Self::java_text) as a `String`, a lone surrogate as
    /// U+FFFD.
    ///
    /// # Errors
    ///
    /// As [`java_text`](Self::java_text).
    pub(crate) fn to_java_string(
        &self,
        binaries: &dyn BinaryContent,
    ) -> Result<String, QueryError> {
        Ok(String::from_utf16_lossy(&self.java_text(binaries)?))
    }

    /// `toStringFromTo()`.
    fn range_text(&self, binaries: &dyn BinaryContent) -> Result<Vec<u16>, QueryError> {
        if self.is_null_restriction() {
            return Ok("is null".encode_utf16().collect());
        }
        if self.is_not_null_restriction() {
            return Ok("is not null".encode_utf16().collect());
        }
        let units = self.value_units.as_deref();
        let first = match &self.first {
            Some(value) => value_text(value, units, binaries)?,
            None => Vec::new(),
        };
        let last = match &self.last {
            Some(value) => value_text(value, units, binaries)?,
            None => Vec::new(),
        };
        if first == last {
            return Ok(first);
        }
        let mut out = Vec::new();
        match (&self.first, self.first_including) {
            (None, _) => {}
            (Some(_), true) => push(&mut out, "["),
            (Some(_), false) => push(&mut out, "("),
        }
        out.extend(first);
        push(&mut out, "..");
        out.extend(last);
        match (&self.last, self.last_including) {
            (None, _) => {}
            (Some(_), true) => push(&mut out, "]"),
            (Some(_), false) => push(&mut out, ")"),
        }
        Ok(out)
    }
}

/// `PropertyStateValue.toString()` as UTF-16, or the exact `units` a
/// restriction carries for it.
fn value_text(
    value: &PropertyValue,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Vec<u16>, QueryError> {
    if let Some(units) = units {
        return Ok(units.to_vec());
    }
    Ok(internal_string(value, binaries)
        .map_err(ValueError::into_query_error)?
        .units()
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::model::ast::{FullTextExpression, Operator, QueryOptions, Selector};
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{PropertyType, Value};

    fn filter(statement: &str) -> Filter {
        let selector = Selector {
            node_type: "nt:base".to_owned(),
            node_type_name: Some("nt:base".to_owned()),
            is_mixin: false,
            selector_name: "a".to_owned(),
            matches_all_types: true,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        };
        Filter::new(&selector, statement.to_owned(), QueryOptions::default())
    }

    fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    fn long(number: i64) -> PropertyValue {
        PropertyValue::single(PropertyType::Long, Value::Long(number))
    }

    fn restriction_text(operator: Operator, value: Option<PropertyValue>) -> String {
        let mut filter = filter("q");
        filter
            .restrict_property("p", operator, value, None, NO_STORE)
            .expect("in memory");
        filter.property_restrictions_of("p")[0]
            .to_java_string(NO_STORE)
            .expect("in memory")
    }

    #[test]
    fn path_restrictions_print_their_suffixes() {
        let texts: Vec<String> = [
            PathRestriction::NoRestriction,
            PathRestriction::Parent,
            PathRestriction::Exact,
            PathRestriction::DirectChildren,
            PathRestriction::AllChildren,
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        assert_eq!(texts, ["*", "/..", "", "/*", "//*"]);
    }

    #[test]
    fn the_path_plan_drops_the_root_and_appends_join_placeholders() {
        let mut filter = filter("q");
        assert_eq!(filter.path_plan_text(), "*");
        filter.restrict_path(Some("/content"), PathRestriction::AllChildren);
        assert_eq!(filter.path_plan_text(), "/content//*");
        filter.restrict_path(Some("/content/a/b"), PathRestriction::Exact);
        assert_eq!(filter.path_plan_text(), "/content/a/b");
        filter.restrict_path(Some("//b"), PathRestriction::DirectChildren);
        assert_eq!(filter.path_plan_text(), "/content/a/b && //b/*");
        let mut root = self::filter("q");
        root.restrict_path(Some("/"), PathRestriction::Exact);
        assert_eq!(root.path_plan_text(), "");
    }

    #[test]
    fn restrictions_print_as_oak_prints_them() {
        assert_eq!(restriction_text(Operator::Equal, Some(string("x"))), "x");
        assert_eq!(restriction_text(Operator::Equal, None), "is null");
        assert_eq!(restriction_text(Operator::NotEqual, None), "is not null");
        assert_eq!(restriction_text(Operator::NotEqual, Some(string("x"))), "");
        assert_eq!(
            restriction_text(Operator::GreaterThan, Some(long(1))),
            "(1.."
        );
        assert_eq!(
            restriction_text(Operator::GreaterOrEqual, Some(long(1))),
            "[1.."
        );
        assert_eq!(restriction_text(Operator::LessThan, Some(long(9))), "..9)");
        assert_eq!(
            restriction_text(Operator::LessOrEqual, Some(long(9))),
            "..9]"
        );
        assert_eq!(
            restriction_text(Operator::Like, Some(string("a%"))),
            "(a%.."
        );
        // `trim()` takes the value's own edge spaces and controls too.
        assert_eq!(
            restriction_text(Operator::Equal, Some(string(" \tx "))),
            "x"
        );
        // An empty bound prints like an absent one.
        assert_eq!(
            restriction_text(Operator::GreaterThan, Some(string(""))),
            ""
        );
        let array = PropertyValue::array(
            PropertyType::String,
            vec![Value::String("a".into()), Value::String("b".into())],
        );
        assert_eq!(restriction_text(Operator::Equal, Some(array)), "a,b");
        let mut both = PropertyRestriction::new("p".to_owned());
        both.first = Some(long(1));
        both.first_including = true;
        both.last = Some(long(9));
        assert_eq!(both.to_java_string(NO_STORE).expect("in memory"), "[1..9)");
    }

    #[test]
    fn lists_print_after_the_range() {
        let mut filter = filter("q");
        filter
            .restrict_property_as_list("p", vec![string("a"), long(2)], NO_STORE)
            .expect("in memory");
        let list = &filter.property_restrictions_of("p")[0];
        assert_eq!(
            list.to_java_string(NO_STORE).expect("in memory"),
            "in(a, 2)"
        );
        let mut ranged = list.clone();
        ranged.first = Some(long(0));
        assert_eq!(
            ranged.to_java_string(NO_STORE).expect("in memory"),
            "(0.. in(a, 2)"
        );
        let mut null = list.clone();
        null.first_including = true;
        null.last_including = true;
        null.list = Some(Vec::new());
        assert_eq!(null.to_java_string(NO_STORE).expect("in memory"), "in()");
    }

    #[test]
    fn a_lone_surrogate_prints_exactly() {
        let mut filter = filter("q");
        let lone = [u16::from(b'a'), 0xD800];
        filter
            .restrict_property_units("p", Operator::LessThan, &lone, None, NO_STORE)
            .expect("in memory");
        let restriction = &filter.property_restrictions_of("p")[0];
        let expected: Vec<u16> = [&[0x2E, 0x2E][..], &lone, &[0x29]].concat();
        assert_eq!(
            restriction.java_text(NO_STORE).expect("in memory"),
            expected
        );
        assert_eq!(
            restriction.to_java_string(NO_STORE).expect("in memory"),
            "..a\u{FFFD})"
        );
    }

    #[test]
    fn filters_print_sorted_properties_and_the_full_text() {
        let mut filter = filter("select * from [nt:base]");
        assert_eq!(
            filter.to_java_string(NO_STORE).expect("in memory"),
            "Filter(query=select * from [nt:base], path=*)"
        );
        filter.restrict_path(Some("/a"), PathRestriction::AllChildren);
        for (name, operator, value) in [
            ("b", Operator::Equal, Some(string("x"))),
            ("a", Operator::GreaterThan, Some(long(1))),
            ("b", Operator::NotEqual, None),
            ("Z", Operator::Equal, None),
        ] {
            filter
                .restrict_property(name, operator, value, None, NO_STORE)
                .expect("in memory");
        }
        filter.set_full_text_constraint(Some(FullTextExpression::Term {
            property: None,
            text: "t".into(),
            not: false,
            escaped: false,
            boost: None,
        }));
        assert_eq!(
            filter.to_java_string(NO_STORE).expect("in memory"),
            "Filter(query=select * from [nt:base] fullText=\"t\", path=/a//*, \
             property=[Z=[is null], a=[(1..], b=[x, is not null]])"
        );
        filter.set_always_false();
        assert_eq!(
            filter.to_java_string(NO_STORE).expect("in memory"),
            "Filter(always false)"
        );
    }

    #[test]
    fn a_stored_binary_fails_where_oak_reads_it() {
        use crate::content::value::BinaryValue;
        use crate::query::model::values::BinaryReference;
        let mut filter = filter("q");
        let stored = PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Stored(BinaryValue::External {
                blob_identifier: "id".to_owned(),
            })),
        );
        filter
            .restrict_property("p", Operator::Equal, Some(stored.clone()), None, NO_STORE)
            .expect("nothing to compare");
        // A second binary is compared by content: the read fails.
        assert!(
            filter
                .restrict_property("p", Operator::Equal, Some(stored), None, NO_STORE)
                .is_err()
        );
        assert!(filter.to_java_string(NO_STORE).is_err());
    }
}
