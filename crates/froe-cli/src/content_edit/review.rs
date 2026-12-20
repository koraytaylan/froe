//! Show the same property deltas during review, confirmation and reporting.

use std::fmt;

use froe::writer::content_edit::{
    EditError, EditProblem, EditReview, PropertyEdit, PropertySummary,
};

use super::json_report::quoted_json;
use super::{Report, sanitize_terminal_text};

pub(super) fn check(review: &EditReview, expected: Option<&str>) -> Result<(), EditError> {
    if expected.is_some_and(|expected| expected != review.plan_id) {
        return Err(EditError::refused(EditProblem::PreconditionFailed {
            path: "/".to_owned(),
            details: format!(
                "--expect-plan does not match the resolved plan {}. Review a fresh dry run and reuse its generated values with --generated",
                review.plan_id
            ),
        }));
    }
    Ok(())
}

fn describe(summary: &PropertySummary) -> String {
    if let Some(preview) = &summary.preview {
        return sanitize_terminal_text(preview);
    }
    let name = summary.property_type.jcr_name();
    match summary.count {
        None => name.to_owned(),
        Some(count) => format!("{name}[{count}]"),
    }
}

pub(super) fn text(edit: &PropertyEdit, report: &mut Report) {
    let name = sanitize_terminal_text(&edit.name);
    match (&edit.before, &edit.after) {
        (Some(old), Some(new)) => {
            let old = describe(old);
            let new = describe(new);
            if old == new {
                report.line(format_args!("  ~ {name}  {new}"));
            } else {
                report.line(format_args!("  ~ {name}  {old} -> {new}"));
            }
        }
        (None, Some(new)) => report.line(format_args!("  + {name}  {}", describe(new))),
        (Some(old), None) => report.line(format_args!("  - {name}  {}", describe(old))),
        (None, None) => unreachable!("property delta has at least one side"),
    }
}

fn summary_json(json: &mut fmt::Formatter<'_>, summary: Option<&PropertySummary>) -> fmt::Result {
    let Some(summary) = summary else {
        return json.write_str("null");
    };
    write!(
        json,
        "{{\"type\":\"{}\",\"multiple\":{},\"count\":{}",
        summary.property_type.jcr_name(),
        summary.count.is_some(),
        summary.count.unwrap_or(1)
    )?;
    if let Some(preview) = &summary.preview {
        write!(json, ",\"preview\":{preview}")?;
    }
    json.write_str("}")
}

pub(super) fn json(json: &mut fmt::Formatter<'_>, review: &EditReview) -> fmt::Result {
    write!(
        json,
        ",\"plan_id\":\"{}\",\"property_changes\":[",
        review.plan_id
    )?;
    for (i, edit) in review.properties.iter().enumerate() {
        if i != 0 {
            json.write_str(",")?;
        }
        write!(
            json,
            "{{\"path\":{},\"property\":{},\"before\":",
            quoted_json(&edit.path),
            quoted_json(&edit.name)
        )?;
        summary_json(json, edit.before.as_ref())?;
        json.write_str(",\"after\":")?;
        summary_json(json, edit.after.as_ref())?;
        json.write_str("}")?;
    }
    json.write_str("],\"order_changes\":[")?;
    for (index, order) in review.order_changes.iter().enumerate() {
        if index > 0 {
            json.write_str(",")?;
        }
        write!(
            json,
            "{{\"path\":{},\"child\":{},\"before\":",
            quoted_json(&order.path),
            quoted_json(&order.child)
        )?;
        if let Some(next) = &order.before {
            write!(json, "{}", quoted_json(next))?;
        } else {
            json.write_str("null")?;
        }
        json.write_str("}")?;
    }
    json.write_str("]")
}
