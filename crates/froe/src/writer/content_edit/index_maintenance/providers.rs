//! S6, `provider.getIndexEditor(type, definition, root, callback)`, for
//! the five providers the pinned image registers
//! (`write-index-lifecycle.md` §1.2, §2.3): what each builds, what each
//! writes before any branch is taken, and how each fails.
//!
//! An `IllegalStateException` inside a provider is caught by `IndexUpdate`
//! and the definition is skipped for the commit ([`Provided::Skipped`]);
//! any other exception fails the commit (F-6, F-7, F-12). `ordered`,
//! `disabled` and every type without a provider have no editor
//! ([`Provided::Missing`]).

use crate::content::node::{NodeState, PropertyValues};
use crate::index::converting_long;
use crate::index::definition::IndexDefinition;
use crate::index::property::type_predicate::TypePredicate;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;

use super::{
    Cycle, NewWriter, disabler, fulltext, hybrid, oak_failure, record_action, write_property,
};
use crate::writer::record_writer::SegmentSink;

/// `NodeCounterEditor.DEFAULT_RESOLUTION`.
const DEFAULT_RESOLUTION: i64 = 1000;

/// What S6 is judging: one definition at its owner.
pub(super) struct Definition<'context, 'provider> {
    pub(super) index_path: &'context str,
    pub(super) segments: &'context [String],
    pub(super) node: &'context NodeState<'provider>,
    /// The `type`, as S2 read it.
    pub(super) type_name: &'context str,
    /// Whether S4 decided to reindex it.
    pub(super) reindex: bool,
}

/// A property-family editor: the definition read as the editor reads it,
/// and its node-type predicate over the repository root.
pub(super) struct PropertyEditor {
    pub(super) definition: IndexDefinition,
    pub(super) predicate: TypePredicate,
}

/// The editor a definition's type gets.
pub(super) enum Editor {
    /// `PropertyIndexEditor`: mirror or unique.
    Property(Box<PropertyEditor>),
    /// `ReferenceEditor`.
    Reference,
    /// `NodeCounterEditor`, with the seed and resolution this commit
    /// hashes with.
    Counter {
        /// The seed: the stored one narrowed, or the full 64 bits drawn.
        seed: i64,
        /// `resolution`, narrowed to an `int`.
        resolution: i64,
    },
    /// A Lucene definition without `async`, rebuilt whole by plan 0010.
    SyncFulltext(Box<fulltext::FulltextEditor>),
    /// A Lucene definition whose `async` holds `nrt` or `sync`.
    Hybrid(Box<hybrid::HybridEditor>),
}

/// What S6 produced.
pub(super) enum Provided {
    /// An editor.
    Editor(Editor),
    /// The provider threw `IllegalStateException`: skipped for this
    /// commit.
    Skipped,
    /// No provider for the type, or one returning no editor.
    Missing,
}

/// The exception `IndexUpdate` catches around `getIndexEditor`.
pub(super) const ILLEGAL_STATE_EXCEPTION: &str = "IllegalStateException";

/// S6.
pub(super) fn editor<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    definition: &Definition<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<Provided> {
    match definition.type_name {
        "property" => property_editor(cycle, definition),
        "reference" => Ok(Provided::Editor(Editor::Reference)),
        "counter" => counter_editor(cycle, definition),
        "lucene" if definition.node.property("async")?.is_some() => {
            hybrid::hybrid_editor(cycle, definition, new_writer)
        }
        "lucene" => fulltext::fulltext_editor(cycle, definition, new_writer),
        _ => Ok(Provided::Missing),
    }
}

/// `PropertyIndexEditorProvider`: `propertyNames` read unguarded (F-6),
/// the path filter (its `IllegalStateException` caught), the value
/// pattern compiled (F-7).
fn property_editor(
    cycle: &mut Cycle<'_, '_>,
    definition: &Definition<'_, '_>,
) -> EditResult<Provided> {
    let index_path = definition.index_path;
    if definition.node.property("propertyNames")?.is_none() {
        return Err(oak_failure(
            index_path,
            "NullPointerException",
            "the property definition has no propertyNames, which Oak 1.90.0's \
             PropertyIndexEditor reads unguarded",
        ));
    }
    let (mut read, deferred) =
        IndexDefinition::read_deferring_failures(definition.node, index_path)
            .map_err(|error| index_failure(index_path, &error))?;
    if deferred.path_filter.is_some() {
        return Ok(Provided::Skipped);
    }
    if let Some(error) = read.property.value_pattern.compile_error() {
        return Err(oak_failure(index_path, "PatternSyntaxException", error));
    }
    if let Some(written) = disabler::declaring_node_types(cycle, index_path) {
        read.property.declaring_node_types = written.to_vec();
    }
    let predicate = TypePredicate::new(
        &cycle.commit.after_root,
        &read.property.declaring_node_types,
    )
    .map_err(|error| index_failure(index_path, &error))?;
    Ok(Provided::Editor(Editor::Property(Box::new(
        PropertyEditor {
            definition: read,
            predicate,
        },
    ))))
}

/// An index read that fails as Oak's would: a store error stays one, any
/// other is the definition Oak cannot build.
pub(super) fn index_failure(
    index_path: &str,
    error: &crate::index::IndexError,
) -> crate::writer::content_edit::problem::EditError {
    match error {
        crate::index::IndexError::Record(source) => {
            crate::writer::content_edit::problem::EditError::Store(clone_error(source))
        }
        other => oak_failure(index_path, "IllegalArgumentException", other),
    }
}

/// A store error, re-raised by description: `crate::Error` is not `Clone`.
fn clone_error(error: &crate::Error) -> crate::Error {
    crate::Error::InvalidFormat {
        details: error.to_string(),
    }
}

/// One `int` setting of a counter definition, read as
/// `getValue(Type.LONG).intValue()`: `Ok(None)` when absent, `Err(None)`
/// for the caught `IllegalStateException` of a multi-valued one.
fn counter_setting(
    node: &NodeState<'_>,
    name: &str,
    index_path: &str,
) -> EditResult<Result<Option<i64>, ()>> {
    let Some(property) = node.property(name)? else {
        return Ok(Ok(None));
    };
    if matches!(property.values, PropertyValues::Multiple(_)) {
        return Ok(Err(()));
    }
    let value = converting_long(Some(&property)).ok_or_else(|| {
        oak_failure(
            index_path,
            "NumberFormatException",
            format!("the counter's {name} does not convert to a LONG"),
        )
    })?;
    Ok(Ok(Some(value)))
}

/// `NodeCounterEditorProvider` (IPS §9.1): `resolution`, then `seed` — a
/// drawn one written as a `LONG` and used whole by this commit.
fn counter_editor(
    cycle: &mut Cycle<'_, '_>,
    definition: &Definition<'_, '_>,
) -> EditResult<Provided> {
    let index_path = definition.index_path;
    let Ok(resolution) = counter_setting(definition.node, "resolution", index_path)? else {
        return Ok(Provided::Skipped);
    };
    let resolution = resolution.map_or(DEFAULT_RESOLUTION, |value| i64::from(value as i32));
    let Ok(stored) = counter_setting(definition.node, "seed", index_path)? else {
        return Ok(Provided::Skipped);
    };
    let seed = if let Some(stored) = stored {
        i64::from(stored as i32)
    } else {
        let path = crate::writer::content_edit::model::ContentPath::parse(index_path)
            .unwrap_or_else(|_| crate::writer::content_edit::model::ContentPath::root());
        let drawn = cycle.values.seed(&path, "seed")?;
        write_property(
            &mut cycle.tree,
            definition.segments,
            "seed",
            Some(TypedProperty::single(TypedValue::Long(drawn))),
        )?;
        record_action(cycle, index_path, format!("seed = {drawn}, drawn"));
        drawn
    };
    Ok(Provided::Editor(Editor::Counter { seed, resolution }))
}
