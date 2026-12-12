//! The bounds the `XPath` conversion refuses past (`R-query-stack-depth`,
//! `R-query-heap`), measured in the image by task 1318 (QL §13.5).

use crate::query::QueryError;
use crate::query::language::nesting::Nesting;

/// The refusal past the heap the image's JVM would need.
pub(super) const HEAP: &str = "R-query-heap";

/// The bounds the converter refuses past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Recursion of Oak's parser, per construct ([`PARENS`], [`NOT`],
    /// [`FUNCTION`]): parentheses, `not(…)`, function arguments, and (as
    /// functions) `+n` and nested path unions.
    pub(crate) nesting: Nesting<3>,
    /// Depth of the conditions Oak builds without parser recursion, which
    /// its `optimize`, `toString` and `getCommonLeftPart` then recurse
    /// over, one frame per level: the `and`/`or` operators along a
    /// condition's deepest path. A same-operand `=` chain folded into
    /// `in(…)` is a flat list and never reaches it.
    pub(crate) condition_depth: usize,
    /// Statements of the unions the parser builds, all levels together:
    /// a `|` list or a nesting of path unions, which Oak's converter
    /// recurses over while it builds and optimises them.
    pub(crate) path_statements: usize,
    /// Statements of the converted union, all together, the OR → UNION
    /// splits' included, which Oak's `UnionStatement.toString` and the
    /// SQL-2 parse of the converted text recurse over.
    pub(crate) union_statements: usize,
    /// UTF-16 units of the converted SQL-2 text, all union parts together.
    pub(crate) converted_units: usize,
}

/// [`Limits::nesting`]'s construct: a parenthesised constraint `(…)`.
pub(crate) const PARENS: usize = 0;
/// [`Limits::nesting`]'s construct: `not(…)`.
pub(crate) const NOT: usize = 1;
/// [`Limits::nesting`]'s construct: a function's argument. `+n` and a
/// nested path union, which the image was not measured on alone, count
/// as functions, the costliest construct measured.
pub(crate) const FUNCTION: usize = 2;

/// The bound of [`Limits::nesting`], per construct: the deepest each
/// nests in the image alone across cold and warm runs (QL §13.5).
pub(crate) const NESTING: Nesting<3> = Nesting::new([1750, 1600, 775]);

/// The bound of [`Limits::condition_depth`], in operators.
pub(crate) const CONDITION_DEPTH_LIMIT: usize = 2000;

/// The bound of [`Limits::path_statements`].
pub(crate) const PATH_STATEMENTS_LIMIT: usize = 1024;

/// The bound of [`Limits::union_statements`].
pub(crate) const UNION_STATEMENTS_LIMIT: usize = 1024;

/// The converted-text bound of [`Limits::converted_units`]: Java's array
/// limit, `Integer.MAX_VALUE - 8` chars. The image overflows its stack on
/// nested path unions (1024 statements) before its heap runs out (1318),
/// so under [`UNION_STATEMENTS_LIMIT`] this bound never binds.
pub(crate) const CONVERTED_UNITS_LIMIT: usize = 0x7FFF_FFF7;

/// The refusal past a recursion bound.
const STACK_DEPTH: &str = "R-query-stack-depth";

impl Limits {
    /// The image's bounds.
    pub(crate) const IMAGE: Self = Self {
        nesting: NESTING,
        condition_depth: CONDITION_DEPTH_LIMIT,
        path_statements: PATH_STATEMENTS_LIMIT,
        union_statements: UNION_STATEMENTS_LIMIT,
        converted_units: CONVERTED_UNITS_LIMIT,
    };
}

/// The refusal past [`Limits::condition_depth`].
pub(crate) fn too_deep_condition(limits: &Limits) -> QueryError {
    QueryError::refused(
        STACK_DEPTH,
        format!(
            "the XPath statement builds a condition deeper than {} operators",
            limits.condition_depth
        ),
    )
}

/// The refusal past [`Limits::path_statements`] or
/// [`Limits::union_statements`]: `bound` statements.
pub(crate) fn too_many_statements(bound: usize) -> QueryError {
    QueryError::refused(
        STACK_DEPTH,
        format!("the XPath statement builds a union of more than {bound} statements"),
    )
}

/// The refusal past [`Limits::converted_units`].
pub(crate) fn too_large(limits: &Limits) -> QueryError {
    QueryError::refused(
        HEAP,
        format!(
            "the XPath statement converts to more than {} units of SQL-2",
            limits.converted_units
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{convert, convert_with};
    use super::*;
    use crate::query::model::settings::Settings;

    /// `convert`, as Rust text.
    fn sql(xpath: &str) -> String {
        let converted =
            convert(xpath, &Settings::IMAGE).unwrap_or_else(|error| panic!("{xpath}: {error}"));
        String::from_utf16(&converted).unwrap()
    }

    /// The error `convert` raises.
    fn error(xpath: &str) -> QueryError {
        convert(xpath, &Settings::IMAGE).expect_err("refused")
    }

    #[test]
    fn deep_nesting_is_refused_by_name() {
        // Parser recursion: parentheses and nested path unions.
        let limit = NESTING.bound(PARENS);
        let nested = format!("//*[{}@a{}]", "(".repeat(limit + 1), ")".repeat(limit + 1));
        let refused = error(&nested);
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        let at_limit = format!("//*[{}@a{}]", "(".repeat(limit), ")".repeat(limit));
        assert!(sql(&at_limit).contains("where [a] is not null"));
        let unions = "/(a|b)".repeat(NESTING.bound(FUNCTION) + 1);
        assert_eq!(
            error(&format!("/jcr:root{unions}")).refusal,
            Some("R-query-stack-depth")
        );
        // Tree depth: chains past their own bound in operators (n terms
        // have n - 1), `|` lists and splits past it in statements.
        let tight = Limits {
            condition_depth: 50,
            path_statements: 50,
            union_statements: 50,
            ..Limits::IMAGE
        };
        let chain = |n: usize, op: &str| {
            let terms: Vec<String> = (0..n).map(|i| format!("@p{i}")).collect();
            format!("//*[{}]", terms.join(op))
        };
        let refused = convert_with(&chain(52, " and "), &Settings::IMAGE, tight).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        assert!(convert_with(&chain(51, " and "), &Settings::IMAGE, tight).is_ok());
        let refused = convert_with(&chain(51, " or "), &Settings::IMAGE, tight).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        assert!(convert_with(&chain(50, " or "), &Settings::IMAGE, tight).is_ok());
        let parts: Vec<String> = (0..60).map(|i| format!("a{i}")).collect();
        let list = format!("/jcr:root/({})", parts.join("|"));
        let refused = convert_with(&list, &Settings::IMAGE, tight).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn long_chains_and_lists_convert_up_to_the_measured_bound() {
        // Oak recurses once per term over these and overflows past its
        // stack (QL §13.5); froe converts up to the measured bounds.
        let terms: Vec<String> = (0..=CONDITION_DEPTH_LIMIT)
            .map(|i| format!("@p{i}"))
            .collect();
        let text = sql(&format!("//*[{}]", terms.join(" and ")));
        assert!(text.contains("[p0] is not null and [p1] is not null"));
        assert!(text.contains(&format!(
            "and [p{CONDITION_DEPTH_LIMIT}] is not null /* xpath"
        )));
        let over_and: Vec<String> = (0..CONDITION_DEPTH_LIMIT + 2)
            .map(|i| format!("@p{i}"))
            .collect();
        assert_eq!(
            error(&format!("//*[{}]", over_and.join(" and "))).refusal,
            Some("R-query-stack-depth")
        );

        // An `or` chain up to `max_union + 1` (= 1001) splits into a union
        // (QL §7.8.2) within `UNION_STATEMENTS_LIMIT` (1024).
        let split_count = Settings::IMAGE.max_union + 1;
        let or_split: Vec<String> = (0..split_count).map(|i| format!("@p{i}")).collect();
        let text = sql(&format!("//*[{}]", or_split.join(" or ")));
        assert_eq!(text.matches(" union ").count(), split_count - 1);
        assert!(text.contains(&format!(
            " where [p{}] is not null /* xpath",
            split_count - 1
        )));

        // A `|` path list converts up to `PATH_STATEMENTS_LIMIT` (1024)
        // statements and is refused past it.
        let parts: Vec<String> = (0..PATH_STATEMENTS_LIMIT)
            .map(|i| format!("a{i}"))
            .collect();
        let text = sql(&format!("/jcr:root/({})", parts.join("|")));
        assert_eq!(text.matches(" union ").count(), PATH_STATEMENTS_LIMIT - 1);
        let over_parts: Vec<String> = (0..=PATH_STATEMENTS_LIMIT)
            .map(|i| format!("a{i}"))
            .collect();
        let refused = error(&format!("/jcr:root/({})", over_parts.join("|")));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn path_unions_are_capped_by_count() {
        // Ten nested binary unions in a row convert 1024 statements, within the bound.
        let text = sql(&format!("/jcr:root{}", "/(a|b)".repeat(10)));
        assert_eq!(text.matches(" union ").count(), 1023);
        assert!(text.starts_with(
            "select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/a/a/a/a/a/a/a/a/a/a')"
        ));
        // Eleven overflow the image (2048 statements); froe refuses them.
        let refused = error(&format!("/jcr:root{}", "/(a|b)".repeat(11)));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn the_converted_text_is_bounded_by_size() {
        let statement = format!("/jcr:root{}", "/(a|b)".repeat(6));
        let full = sql(&statement).encode_utf16().count();
        let at = |units: usize| Limits {
            converted_units: units,
            ..Limits::IMAGE
        };
        let converted = convert_with(&statement, &Settings::IMAGE, at(full)).unwrap();
        assert_eq!(converted.len(), full);
        let refused = convert_with(&statement, &Settings::IMAGE, at(full - 1)).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-heap"));
        assert_eq!(
            refused.message,
            format!(
                "the XPath statement converts to more than {} units of SQL-2",
                full - 1
            )
        );
        // A plain statement is bounded too.
        let refused = convert_with("//*[@a]", &Settings::IMAGE, at(10)).unwrap_err();
        assert_eq!(refused.refusal, Some("R-query-heap"));
    }

    /// `/jcr:root/froe-none/*[condition]`: the form QL §13.5 measured
    /// each condition shape in (`oracle.rs` `nesting_bounds`).
    fn measured(condition: &str) -> String {
        format!("/jcr:root/froe-none/*[{condition}]")
    }

    /// `terms` joined by `separator`.
    fn joined(terms: impl Iterator<Item = String>, separator: &str) -> String {
        terms.collect::<Vec<_>>().join(separator)
    }

    /// Asserts `statement` converts, or is refused as
    /// `R-query-stack-depth`.
    fn assert_answered(statement: &str, answered: bool) {
        match convert(statement, &Settings::IMAGE) {
            Ok(_) => assert!(answered, "{statement:.80}… converted"),
            Err(refused) => {
                assert!(!answered, "{statement:.80}…: {refused}");
                assert_eq!(refused.refusal, Some("R-query-stack-depth"), "{refused}");
            }
        }
    }

    #[test]
    fn a_same_property_or_chain_folds_into_one_list_at_any_length() {
        // QL §7.8 step 2, §13.5: Oak folds it into `in(…)` every 100 terms
        // and answers at 32000; nothing deep is built.
        let values: Vec<String> = (0..32_000).map(|i| i.to_string()).collect();
        let statement = measured(&joined(values.iter().map(|v| format!("@x = {v}")), " or "));
        assert_eq!(
            sql(&statement),
            format!(
                "select [jcr:path], [jcr:score], * from [nt:base] as a \
                 where [x] in({}) and ischildnode(a, '/froe-none') /* xpath: {statement} */",
                values.join(", ")
            )
        );
        // One term of another property, anywhere, leaves the lists flat.
        let x = |range: std::ops::Range<usize>| joined(range.map(|i| format!("@x = {i}")), " or ");
        let first = sql(&format!("//*[@y = 0 or {}]", x(0..32_000)));
        assert!(first.starts_with(
            "select [jcr:path], [jcr:score], * from [nt:base] as a where [y] = 0 \
             union select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(0, 1, 2, "
        ));
        let middle = sql(&format!(
            "//*[{} or @y = 0 or {}]",
            x(0..16_000),
            x(16_000..32_000)
        ));
        assert_eq!(middle.matches("select ").count(), 3);
        assert!(
            middle.contains(" where [x] in(16000, 16001, "),
            "{middle:.200}"
        );
        let last = sql(&format!("//*[{} or @y = 0]", x(0..32_000)));
        assert_eq!(last.matches("select ").count(), 2);
        let and = sql(&format!("//*[({}) and @y = 0]", x(0..32_000)));
        assert!(and.contains(", 31999) and [y] = 0 /* xpath: //*[(@x = 0 or @x = 1 or"));
    }

    #[test]
    fn the_tree_bound_applies_to_the_or_chains_oak_keeps_deep() {
        // Only `=` comparisons fold (`getCommonLeftPart`), and never on
        // `jcr:primaryType` (`NODETYPE_UNION`): those chains stay as deep
        // as an `or` chain over distinct properties, and past `max_union`
        // they remain whole under `CONDITION_DEPTH_LIMIT`.
        let limit = CONDITION_DEPTH_LIMIT;
        let shapes: [fn(usize) -> String; 4] = [
            |n| measured(&vec!["@x"; n].join(" or ")),
            |n| measured(&vec!["@x != 1"; n].join(" or ")),
            |n| measured(&vec!["@jcr:primaryType = 'nt:base'"; n].join(" or ")),
            |n| {
                let terms = (0..n).map(|i| format!("@{} = {i}", ["x", "y"][i % 2]));
                measured(&joined(terms, " or "))
            },
        ];
        for build in shapes {
            assert_answered(&build(limit), true);
            assert_answered(&build(limit + 1), false);
        }
    }

    #[test]
    fn every_measured_shape_answers_at_its_bound_and_is_refused_past_it() {
        // QL §13.5's XPath shapes, as measured. Parser recursion: each
        // construct answers at its own bound and is refused one past it.
        type Shape = (usize, fn(usize) -> String);
        let nested: [Shape; 3] = [
            (NESTING.bound(PARENS), |n| {
                measured(&format!("{}@x = 1{}", "(".repeat(n), ")".repeat(n)))
            }),
            (NESTING.bound(NOT), |n| {
                measured(&format!("{}@x = 1{}", "not(".repeat(n), ")".repeat(n)))
            }),
            (NESTING.bound(FUNCTION), |n| {
                let open = "fn:lower-case(".repeat(n);
                measured(&format!("{open}@x{} = 'a'", ")".repeat(n)))
            }),
        ];
        for (limit, build) in nested {
            assert_answered(&build(limit), true);
            assert_answered(&build(limit + 1), false);
        }
        // Trees: `and` chains at `CONDITION_DEPTH_LIMIT`, `or` chains at
        // `max_union + 1` (split) and `CONDITION_DEPTH_LIMIT` (whole), `|`
        // lists at `PATH_STATEMENTS_LIMIT`.
        assert_answered(
            &measured(&vec!["@x = 1"; CONDITION_DEPTH_LIMIT].join(" and ")),
            true,
        );
        assert_answered(
            &measured(&vec!["@x = 1"; CONDITION_DEPTH_LIMIT + 1].join(" and ")),
            false,
        );
        assert_answered(
            &measured(&joined((0..1001).map(|i| format!("@p{i} = 1")), " or ")),
            true,
        );
        assert_answered(
            &measured(&joined(
                (0..CONDITION_DEPTH_LIMIT).map(|i| format!("@p{i} = 1")),
                " or ",
            )),
            true,
        );
        assert_answered(
            &measured(&joined(
                (0..=CONDITION_DEPTH_LIMIT).map(|i| format!("@p{i} = 1")),
                " or ",
            )),
            false,
        );
        let list = |n: usize| {
            format!(
                "/jcr:root/froe-none/({})",
                joined((0..n).map(|i| format!("a{i}")), "|")
            )
        };
        assert_answered(&list(PATH_STATEMENTS_LIMIT), true);
        assert_answered(&list(PATH_STATEMENTS_LIMIT + 1), false);
        // Nested path unions, in statements: 2^10 within the bound, 2^11 past.
        assert_answered(&format!("/jcr:root/froe-none{}", "/(a|b)".repeat(10)), true);
        assert_answered(
            &format!("/jcr:root/froe-none{}", "/(a|b)".repeat(11)),
            false,
        );
    }
}
