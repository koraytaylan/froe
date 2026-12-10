//! `IndexUpdate.collectIndexEditors` for one owner: the per-definition
//! procedure S1–S9 of `write-index-lifecycle.md` §2, the missing-provider
//! flag (§2.4) and the reindex branch's definition rewrite (§2.5).
//!
//! Each definition reads its own state in `after`, plus whatever the
//! disabler wrote into it earlier in this commit (§2.6). The procedure's
//! own reads keep Oak's strictness: `type` strictly as a `STRING` and the
//! primary type strictly as a `NAME` to be selected, then `type` and
//! `reindex` converting inside `shouldReindex`, `reindex-async` strictly,
//! `reindexCount` converting to `LONG`, `corrupt` as a `DATE`.

use crate::content::PropertyValue;
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::PropertyType;
use crate::index::{converting_boolean, converting_long, converting_strings, strict_boolean};
use crate::index::{strict_name, strict_string};
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::internal::{present_child_names_at, remove_child_at};

use super::providers::{self, Editor, Provided};
use super::{Cycle, NewWriter, Owner, disabler, oak_failure, record_action, write_property};
use crate::writer::record_writer::SegmentSink;

/// `IndexConstants.INDEX_DEFINITIONS_NODE_TYPE`.
const DEFINITION_TYPE: &str = "oak:QueryIndexDefinition";

/// `IndexConstants.ASYNC_REINDEX_VALUE`.
const ASYNC_REINDEX_LANE: &str = "async-reindex";

/// `IndexConstants.REINDEX_RETAIN`.
const RETAIN_IN_REINDEX: &str = "retainNodeInReindex";

/// A definition the procedure selected, with its editor and its branch.
pub(super) struct Judgement<'provider> {
    /// The definition's absolute path, `indexPath`.
    pub(super) index_path: String,
    /// The definition's overlay segments below the content root.
    pub(super) segments: Vec<String>,
    /// The definition in `after`.
    pub(super) node: NodeState<'provider>,
    /// The editor S6 built.
    pub(super) editor: Editor,
    /// Whether the reindex branch (S8) took it.
    pub(super) reindex: bool,
}

/// Judges every definition of `owner`'s `oak:index`, in its stored order.
pub(super) fn judge_owner<'provider, Sink: SegmentSink>(
    cycle: &mut Cycle<'_, 'provider>,
    owner: &Owner<'provider>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<Vec<Judgement<'provider>>> {
    let Some(index) = owner.after.child_node("oak:index")? else {
        return Ok(Vec::new());
    };
    let mut judged = Vec::new();
    for (name, node) in index.child_node_entries()? {
        if let Some(judgement) = judge(cycle, owner, &name, node, new_writer)? {
            judged.push(judgement);
        }
    }
    Ok(judged)
}

/// S1 to S9 for one definition.
fn judge<'provider, Sink: SegmentSink>(
    cycle: &mut Cycle<'_, 'provider>,
    owner: &Owner<'provider>,
    name: &str,
    node: NodeState<'provider>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<Option<Judgement<'provider>>> {
    let index_path = owner.index_path(name);
    let segments = owner.definition_segments(name);
    let lanes = node.property("async")?;
    // S1: `isIncluded(null, definition)`.
    if let Some(lanes) = &lanes {
        let values = converting_strings(Some(lanes));
        if let Some(lane) = values.iter().find(|lane| *lane != "nrt" && *lane != "sync") {
            cycle
                .report
                .on_lane
                .push((index_path.clone(), lane.clone()));
        }
        if !crate::writer::content_edit::index_selection::is_included(&node)? {
            return Ok(None);
        }
    }
    // S2: `type`, strictly a STRING — as the disabler may have rewritten it.
    let type_name = if disabler::is_disabled(cycle, &index_path) {
        "disabled".to_owned()
    } else {
        match strict_string(node.property("type")?.as_ref()) {
            Some(type_name) => type_name.to_owned(),
            None => return Ok(None),
        }
    };
    // S3: the primary type, strictly a NAME.
    if strict_name(node.property("jcr:primaryType")?.as_ref()) != Some(DEFINITION_TYPE) {
        return Ok(None);
    }
    // S4.
    let reindex = should_reindex(&node, &type_name, lanes.is_some(), owner, name, &index_path)?;
    // S5.
    if !reindex && let Some(corrupt) = node.property("corrupt")? {
        corrupt_date(&corrupt, &index_path)?;
        cycle.report.skipped.push(index_path);
        return Ok(None);
    }
    // S6.
    let context = providers::Definition {
        index_path: &index_path,
        segments: &segments,
        node: &node,
        type_name: &type_name,
        reindex,
    };
    let editor = match providers::editor(cycle, &context, new_writer)? {
        Provided::Editor(editor) => editor,
        Provided::Skipped => {
            cycle.report.skipped.push(index_path);
            return Ok(None);
        }
        Provided::Missing => {
            // S7.
            if lanes.is_none() {
                missing_provider(cycle, &context)?;
            }
            return Ok(None);
        }
    };
    if reindex {
        // S8.
        return reindex_branch(cycle, &context, editor);
    }
    // S9: the lane name first, then the disabler for a synchronous one.
    match &lanes {
        Some(lanes) => lane_name(lanes, &index_path, &node, cycle.values.data_store())?,
        None => disabler::disable_old_indexes(cycle, &index_path, &segments, &node)?,
    }
    Ok(Some(Judgement {
        index_path,
        segments,
        node,
        editor,
        reindex: false,
    }))
}

/// `IndexUpdate.shouldReindex` (ID §5.1): two gates, then the `reindex`
/// flag, then newness — absent by name from the owner's `oak:index` in
/// the base, with no hidden child but ones flagged to survive a reindex.
fn should_reindex(
    node: &NodeState<'_>,
    type_name: &str,
    has_lanes: bool,
    owner: &Owner<'_>,
    name: &str,
    index_path: &str,
) -> EditResult<bool> {
    if type_name == "disabled" {
        return Ok(false);
    }
    if type_name != "elasticsearch" && has_lanes {
        return Ok(false);
    }
    if let Some(flag) = node.property("reindex")? {
        if matches!(flag.values, PropertyValues::Multiple(_)) {
            return Err(oak_failure(
                index_path,
                "IllegalStateException",
                "reindex is multi-valued, and shouldReindex reads it as one BOOLEAN",
            ));
        }
        if converting_boolean(Some(&flag)) {
            return Ok(true);
        }
    }
    if type_name == "elasticsearch" {
        // "Found a new elastic index node … set the reindex flag": never
        // rebuilt by newness.
        return Ok(false);
    }
    let existed = match &owner.before {
        Some(before) => match before.child_node("oak:index")? {
            Some(index) => index.child_node(name)?.is_some(),
            None => false,
        },
        None => false,
    };
    Ok(!existed && !has_any_hidden_nodes(node)?)
}

/// `hasAnyHiddenNodes`: a hidden child whose `retainNodeInReindex` is not
/// strictly the `BOOLEAN` true.
fn has_any_hidden_nodes(node: &NodeState<'_>) -> EditResult<bool> {
    for (name, child) in node.child_node_entries()? {
        if name.starts_with(':') && !strict_boolean(child.property(RETAIN_IN_REINDEX)?.as_ref()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `corrupt.getValue(Type.DATE)` (S5 and §2.5): a single value that
/// converts to a date, or the commit fails (F-2).
pub(super) fn corrupt_date(property: &PropertyState, index_path: &str) -> EditResult<()> {
    let value = match &property.values {
        PropertyValues::Single(value) => value,
        PropertyValues::Multiple(_) => {
            return Err(oak_failure(
                index_path,
                "IllegalStateException",
                "corrupt is multi-valued, and IndexUpdate reads it as one DATE",
            ));
        }
    };
    let parses = match value {
        PropertyValue::Date(_)
        | PropertyValue::Long(_)
        | PropertyValue::Double(_)
        | PropertyValue::Binary(_) => true,
        other => other
            .as_text()
            .is_some_and(|text| crate::java::parse_with_offset(&text).is_some()),
    };
    if parses || property.property_type == PropertyType::Decimal {
        return Ok(());
    }
    Err(oak_failure(
        index_path,
        "IllegalArgumentException",
        format!("Not a date string: {}", value.as_text().unwrap_or_default()),
    ))
}

/// `IndexUtils.getAsyncLaneName` at S9: exactly one value besides `nrt`
/// and `sync`, or the commit fails (F-3).
///
/// The message ends `", definition %s"` with `definition.getNodeState()`:
/// the definition as `after` stores it, printed by
/// `AbstractNodeState.toString` ([`node_text`](super::node_text)).
fn lane_name(
    lanes: &PropertyState,
    index_path: &str,
    definition: &NodeState<'_>,
    data_store: Option<&crate::writer::content_edit::tree::DataStore>,
) -> EditResult<()> {
    let mut names: Vec<String> = converting_strings(Some(lanes))
        .into_iter()
        .filter(|lane| lane != "nrt" && lane != "sync")
        .collect();
    names.sort();
    names.dedup();
    let message = match names.len() {
        1 => return Ok(()),
        0 => "No valid async name found for",
        _ => "Multiple async names found for",
    };
    let definition = super::node_text::node_state_text(definition, data_store, index_path)?;
    Err(oak_failure(
        index_path,
        "IllegalArgumentException",
        format!("{message} index [{index_path}], definition {definition}"),
    ))
}

/// `MissingIndexProviderStrategy.onMissingIndex` (§2.4): flag the
/// definition for reindex, once.
fn missing_provider(
    cycle: &mut Cycle<'_, '_>,
    context: &providers::Definition<'_, '_>,
) -> EditResult<()> {
    if matches!(context.type_name, "disabled" | "ordered") {
        return Ok(());
    }
    if converting_boolean(context.node.property("reindex")?.as_ref()) {
        return Ok(());
    }
    write_property(
        &mut cycle.tree,
        context.segments,
        "reindex",
        Some(TypedProperty::single(TypedValue::Boolean(true))),
    )?;
    record_action(
        cycle,
        context.index_path,
        format!(
            "reindex = true: no index editor provider for type {}",
            context.type_name
        ),
    );
    Ok(())
}

/// S8 (§2.5): the `async-reindex` switch, or the definition rewrite before
/// the rebuild — and in both, the disabler's flag.
fn reindex_branch<'provider>(
    cycle: &mut Cycle<'_, 'provider>,
    context: &providers::Definition<'_, 'provider>,
    editor: Editor,
) -> EditResult<Option<Judgement<'provider>>> {
    let node = context.node;
    if strict_boolean(node.property("reindex-async")?.as_ref())
        && strict_string(node.property("async")?.as_ref()).is_none()
    {
        write_property(
            &mut cycle.tree,
            context.segments,
            "async",
            Some(TypedProperty::single(TypedValue::String(
                ASYNC_REINDEX_LANE.to_owned(),
            ))),
        )?;
        record_action(
            cycle,
            context.index_path,
            "async = async-reindex: the rebuild moves to the async-reindex lane",
        );
        disabler::mark_disable_flag_if_required(cycle, context.index_path, context.segments, node)?;
        return Ok(None);
    }
    write_property(
        &mut cycle.tree,
        context.segments,
        "reindex",
        Some(TypedProperty::single(TypedValue::Boolean(false))),
    )?;
    let count = reindex_count(node, context.index_path)?;
    write_property(
        &mut cycle.tree,
        context.segments,
        "reindexCount",
        Some(TypedProperty::single(TypedValue::Long(
            count.wrapping_add(1),
        ))),
    )?;
    remove_index_state(cycle, context.segments)?;
    if let Some(corrupt) = node.property("corrupt")? {
        corrupt_date(&corrupt, context.index_path)?;
        write_property(&mut cycle.tree, context.segments, "corrupt", None)?;
    }
    disabler::mark_disable_flag_if_required(cycle, context.index_path, context.segments, node)?;
    Ok(Some(Judgement {
        index_path: context.index_path.to_owned(),
        segments: context.segments.to_vec(),
        node: *node,
        editor,
        reindex: true,
    }))
}

/// `incrementReIndexCount`'s read: `reindexCount` converting to `LONG`,
/// zero when absent (F-1 otherwise).
fn reindex_count(node: &NodeState<'_>, index_path: &str) -> EditResult<i64> {
    let Some(count) = node.property("reindexCount")? else {
        return Ok(0);
    };
    if matches!(count.values, PropertyValues::Multiple(_)) {
        return Err(oak_failure(
            index_path,
            "IllegalStateException",
            "reindexCount is multi-valued, and the reindex reads it as one LONG",
        ));
    }
    converting_long(Some(&count)).ok_or_else(|| {
        oak_failure(
            index_path,
            "NumberFormatException",
            "reindexCount does not convert to a LONG",
        )
    })
}

/// `removeIndexState`: every hidden child of the definition — those the
/// earlier steps of this commit added included — whose
/// `retainNodeInReindex` is not strictly true (§2.5, §7).
fn remove_index_state(cycle: &mut Cycle<'_, '_>, segments: &[String]) -> EditResult<()> {
    let names = present_child_names_at(&mut cycle.tree, segments)?;
    for name in names {
        if !name.starts_with(':') {
            continue;
        }
        let mut child = segments.to_vec();
        child.push(name.clone());
        let retained = match crate::writer::content_edit::tree::internal::property_at(
            &mut cycle.tree,
            &child,
            RETAIN_IN_REINDEX,
        )? {
            Some(property) => {
                matches!(property.values(), [TypedValue::Boolean(true)])
                    && property.property_type() == PropertyType::Boolean
                    && !property.is_multiple()
            }
            None => false,
        };
        if !retained {
            remove_child_at(&mut cycle.tree, segments, &name)?;
        }
    }
    Ok(())
}
