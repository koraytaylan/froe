//! The property index's plan text (QI §2.2.5, QE §6.2.4):
//! `PropertyIndexPlan.toString()` and `PropertyIndex.getPlan`'s answer
//! without a plan, ported from Oak 1.90.0 (Apache-2.0), with
//! `SQL2Parser.escapeStringLiteral`.

use crate::content::property::double_to_text;

use super::PropertyIndexPlan;

/// `PropertyIndex.getPlan` without a plan.
pub(crate) const NOT_APPLICABLE: &str = "property index not applicable";

/// `PropertyIndexPlan.toString()`: four lines, each ending in `\n`; the
/// values are the encoded keys in their set's order, each as a SQL-2
/// string literal, and the cost is Java's `Double.toString`.
pub(crate) fn plan_text(plan: &PropertyIndexPlan) -> String {
    let values = match &plan.values {
        None => "all values in the index (warning: may be slow)".to_owned(),
        Some(values) if values.is_empty() => "not applicable".to_owned(),
        Some(values) => values
            .iter()
            .map(|value| escape_string_literal(value))
            .collect::<Vec<_>>()
            .join(", "),
    };
    format!(
        "property {name}\n    indexDefinition: /oak:index/{name}\n    values: {values}\n    \
         estimatedCost: {cost}\n",
        name = plan.name,
        cost = double_to_text(plan.cost),
    )
}

/// `SQL2Parser.escapeStringLiteral(value)`: `'`, the value with each `'`
/// doubled, `'`.
pub(crate) fn escape_string_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::{escape_string_literal, plan_text};
    use crate::query::indexes::property::plan::PropertyIndexPlan;

    fn plan(values: Option<&[&str]>, cost: f64) -> PropertyIndexPlan {
        PropertyIndexPlan {
            name: "foo".to_owned(),
            unique: false,
            deprecated: false,
            cost,
            values: values.map(|values| values.iter().map(|value| (*value).to_owned()).collect()),
            depth: 1,
        }
    }

    /// QI §2.2.5: the three forms of `values:` and `Double.toString`.
    #[test]
    fn the_plan_text_is_oak_s() {
        assert_eq!(
            plan_text(&plan(Some(&["x"]), 3.0)),
            "property foo\n    indexDefinition: /oak:index/foo\n    values: 'x'\n    \
             estimatedCost: 3.0\n"
        );
        assert_eq!(
            plan_text(&plan(Some(&["x", "it''s", ":"]), 1.0e7)),
            "property foo\n    indexDefinition: /oak:index/foo\n    values: 'x', 'it''''s', \
             ':'\n    estimatedCost: 1.0E7\n"
        );
        assert!(plan_text(&plan(None, 1_000_002.0)).contains(
            "values: all values in the index (warning: may be slow)\n    estimatedCost: 1000002.0\n"
        ));
        assert!(plan_text(&plan(Some(&[]), 2.0)).contains("values: not applicable\n"));
        assert_eq!(escape_string_literal("a'b"), "'a''b'");
    }
}
