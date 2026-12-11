//! The bounds the `XPath` conversion refuses past (`R-query-stack-depth`,
//! `R-query-heap`), measured in the image by task 1318 (QL §13.5).

use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// The refusal past the heap the image's JVM would need.
pub(super) const HEAP: &str = "R-query-heap";

/// The bounds the converter refuses past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// Recursion of Oak's parser, in nesting levels: parentheses, `not(…)`,
    /// function arguments, `+n` and nested path unions (`Settings`'
    /// `nesting_depth_limit`).
    pub(crate) parse_depth: usize,
    /// Depth of the trees Oak builds without parser recursion, which its
    /// `optimize`, `toString` and `getCommonLeftPart` then recurse over,
    /// one frame per level: the `and`/`or` operators along a condition's
    /// deepest path, and the statements of a `|` list, a path-union
    /// nesting or an OR → UNION split. A same-operand `=` chain folded
    /// into `in(…)` is a flat list and never reaches it.
    pub(crate) tree_depth: usize,
    /// UTF-16 units of the converted SQL-2 text, all union parts together.
    pub(crate) converted_units: usize,
}

/// The tree-depth bound of [`Limits::tree_depth`], measured in the image
/// (task 1318, QL §13.5) on its default 1 MiB request stack: an `or` chain
/// over distinct properties and a `|` list answered at 500 and overflowed
/// at 1000, an `and` chain at 1000 / 2000, nested path unions at 256 / 1024
/// statements. 250 stays safely below each. An `or` chain over one
/// property, which Oak folds into `in(…)`, answered at 32000 terms and is
/// not bounded.
pub(crate) const TREE_DEPTH_LIMIT: usize = 250;

/// The converted-text bound of [`Limits::converted_units`]: Java's array
/// limit, `Integer.MAX_VALUE - 8` chars. The image overflows its stack on
/// nested path unions (1024 statements) before its heap runs out (1318),
/// so under [`TREE_DEPTH_LIMIT`] this bound never binds.
pub(crate) const CONVERTED_UNITS_LIMIT: usize = 0x7FFF_FFF7;

impl Limits {
    /// The image's bounds.
    pub(crate) fn image(settings: &Settings) -> Self {
        Self {
            parse_depth: settings.nesting_depth_limit,
            tree_depth: TREE_DEPTH_LIMIT,
            converted_units: CONVERTED_UNITS_LIMIT,
        }
    }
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
        let limit = Settings::IMAGE.nesting_depth_limit;
        let nested = format!("//*[{}@a{}]", "(".repeat(limit + 1), ")".repeat(limit + 1));
        let refused = error(&nested);
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        let at_limit = format!("//*[{}@a{}]", "(".repeat(limit), ")".repeat(limit));
        assert!(sql(&at_limit).contains("where [a] is not null"));
        let unions = "/(a|b)".repeat(limit + 1);
        assert_eq!(
            error(&format!("/jcr:root{unions}")).refusal,
            Some("R-query-stack-depth")
        );
        // Tree depth: chains past their own bound in operators (n terms
        // have n - 1), `|` lists and splits past it in statements.
        let tight = Limits {
            tree_depth: 50,
            ..Limits::image(&Settings::IMAGE)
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
        // Oak recurses once per term over these and overflows the image's
        // stack past a few hundred (1318); froe converts up to the bound.
        let limit = TREE_DEPTH_LIMIT;
        let terms: Vec<String> = (0..limit - 2).map(|i| format!("@p{i}")).collect();
        let text = sql(&format!("//*[{}]", terms.join(" and ")));
        assert!(text.contains("[p0] is not null and [p1] is not null"));
        assert!(text.contains(&format!("and [p{}] is not null /* xpath", limit - 3)));
        // an `or` chain splits into a union (QL §7.8.2)
        let text = sql(&format!("//*[{}]", terms.join(" or ")));
        assert_eq!(text.matches(" union ").count(), limit - 3);
        assert!(text.contains(&format!(" where [p{}] is not null /* xpath", limit - 3)));
        let parts: Vec<String> = (0..limit).map(|i| format!("a{i}")).collect();
        let text = sql(&format!("/jcr:root/({})", parts.join("|")));
        assert_eq!(text.matches(" union ").count(), limit - 1);
        let parts: Vec<String> = (0..1000).map(|i| format!("a{i}")).collect();
        let refused = error(&format!("/jcr:root/({})", parts.join("|")));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
        let terms: Vec<String> = (0..1000).map(|i| format!("@p{i}")).collect();
        let refused = error(&format!("//*[{}]", terms.join(" or ")));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn path_unions_are_capped_by_count() {
        // Seven unions in a row convert 128 statements, within the bound.
        let text = sql(&format!("/jcr:root{}", "/(a|b)".repeat(7)));
        assert_eq!(text.matches(" union ").count(), 127);
        assert!(text.starts_with(
            "select [jcr:path], [jcr:score], * from [nt:base] as a where issamenode(a, '/a/a/a/a/a/a/a')"
        ));
        // Ten overflow the image (1024 statements); froe refuses them.
        let refused = error(&format!("/jcr:root{}", "/(a|b)".repeat(10)));
        assert_eq!(refused.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn the_converted_text_is_bounded_by_size() {
        let statement = format!("/jcr:root{}", "/(a|b)".repeat(6));
        let full = sql(&statement).encode_utf16().count();
        let at = |units: usize| Limits {
            converted_units: units,
            ..Limits::image(&Settings::IMAGE)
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
        // as an `or` chain over distinct properties, and are bounded alike.
        let limit = TREE_DEPTH_LIMIT;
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
        // QL §13.5's XPath shapes, as measured. Parser recursion: Oak
        // answered at 1750 parentheses and `not(…)`, 750 functions.
        let nesting = Settings::IMAGE.nesting_depth_limit;
        let nested: [fn(usize) -> String; 3] = [
            |n| measured(&format!("{}@x = 1{}", "(".repeat(n), ")".repeat(n))),
            |n| measured(&format!("{}@x = 1{}", "not(".repeat(n), ")".repeat(n))),
            |n| {
                let open = "fn:lower-case(".repeat(n);
                measured(&format!("{open}@x{} = 'a'", ")".repeat(n)))
            },
        ];
        for build in nested {
            assert_answered(&build(nesting), true);
            assert_answered(&build(nesting + 1), false);
        }
        // Trees: Oak answered at 1000 `and` terms, 500 `or` terms over
        // distinct properties and 500 `|` parts.
        let tree: [fn(usize) -> String; 3] = [
            |n| measured(&vec!["@x = 1"; n].join(" and ")),
            |n| measured(&joined((0..n).map(|i| format!("@p{i} = 1")), " or ")),
            |n| {
                format!(
                    "/jcr:root/froe-none/({})",
                    joined((0..n).map(|i| format!("a{i}")), "|")
                )
            },
        ];
        for build in tree {
            assert_answered(&build(TREE_DEPTH_LIMIT), true);
            assert_answered(&build(TREE_DEPTH_LIMIT + 1), false);
        }
        // Nested path unions, in statements: 2^7 within the bound, 2^8 past.
        assert_answered(&format!("/jcr:root/froe-none{}", "/(a|b)".repeat(7)), true);
        assert_answered(&format!("/jcr:root/froe-none{}", "/(a|b)".repeat(8)), false);
    }
}
