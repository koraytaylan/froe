//! Capture a review while both the original and staged records are readable.
//! The normal library edit path pays no cost for this optional report.

mod order;
pub use order::OrderChange;

use std::path::Path;
use std::sync::Arc;

use super::{
    BinaryFiles, DataStore, EditOptions, EditPlan, EditResult, GeneratedValues, Operation,
    PreparedEdit, StagedBatch,
};
use crate::content::{PropertyState, PropertyType, PropertyValues, SegmentProvider};
use crate::sha256::{Sha256, lower_hex};
use crate::tooling::diff::{PropertyChange, visit_property_changes};
use crate::writer::content_edit::{
    ChangeScope, TypedProperty, format::encoded_property_bytes, print_operation, print_property,
    typed_property,
};

/// Select the preview content and replay policy for a reviewed batch.
#[derive(Clone, Copy, Default)]
pub struct ReviewOptions {
    /// Include small, non-binary values. They may contain private information.
    pub show_values: bool,
    /// Require a complete log of generated values, including when empty.
    pub require_complete_log: bool,
}

/// A review of the resolved batch, independent of temporary record identifiers.
pub struct EditReview {
    /// SHA-256 of the head, operations, session settings, input files and draws.
    pub plan_id: String,
    /// In-place property edits in the order of the batch's node changes.
    pub properties: Vec<PropertyEdit>,
    /// Final positions of explicitly reordered children.
    pub order_changes: Vec<OrderChange>,
}

/// A property delta on an existing node. Added and removed subtrees remain
/// single entries in the node change list.
pub struct PropertyEdit {
    /// Node path shared by all property changes on the node.
    pub path: Arc<str>,
    /// JCR property name.
    pub name: String,
    /// Previous shape, absent for an addition.
    pub before: Option<PropertySummary>,
    /// Resulting shape, absent for a removal.
    pub after: Option<PropertySummary>,
}

/// The shape of a property, with bounded opt-in values.
pub struct PropertySummary {
    /// JCR type of each value.
    pub property_type: PropertyType,
    /// Number of elements for arrays, including zero. Scalars have no count.
    pub count: Option<usize>,
    /// Edit-format JSON if requested, non-binary, and at most 512 bytes.
    pub preview: Option<String>,
}

impl ReviewOptions {
    fn mode(self) -> GeneratedValues {
        if self.require_complete_log {
            GeneratedValues::CompleteLog
        } else {
            GeneratedValues::Overrides
        }
    }

    /// Plan read-only and describe the resulting property changes.
    pub fn plan(
        self,
        directory: &Path,
        operations: &[Operation],
        options: &EditOptions,
    ) -> EditResult<(EditPlan, EditReview)> {
        let mut builder = Builder::new(self, operations, options);
        let plan = super::plan(
            directory,
            operations,
            options,
            self.mode(),
            Some(&mut builder),
        )?;
        Ok((plan, builder.finish()))
    }

    /// Plan under the repository lock. Check the review before calling
    /// [`PreparedEdit::apply`]. Dropping the prepared edit cancels it.
    pub fn prepare(
        self,
        directory: &Path,
        operations: Vec<Operation>,
        options: EditOptions,
    ) -> EditResult<(PreparedEdit, EditReview)> {
        let mut builder = Builder::new(self, &operations, &options);
        let prepared = PreparedEdit::prepare_with(
            directory,
            operations,
            options,
            self.mode(),
            Some(&mut builder),
        )?;
        Ok((prepared, builder.finish()))
    }
}

// Length-prefix every field and tag repeated records. Do not use a Rust
// Debug representation, platform hash seed or temporary segment identity.
#[derive(Default)]
struct Fingerprint(Sha256);

impl Fingerprint {
    fn field(&mut self, bytes: impl AsRef<[u8]>) {
        let bytes = bytes.as_ref();
        self.0.update(&(bytes.len() as u64).to_be_bytes());
        self.0.update(bytes);
    }
}

pub(super) struct Builder {
    hash: Fingerprint,
    properties: Vec<PropertyEdit>,
    orders: order::Orders,
    pub(super) show_values: bool,
}

impl Builder {
    fn new(review: ReviewOptions, operations: &[Operation], options: &EditOptions) -> Self {
        let mut hash = Fingerprint::default();
        hash.field("froe-edit-v1");
        hash.field(&options.user);
        hash.field(options.time_zone_offset_minutes.to_be_bytes());
        hash.field([u8::from(options.auto_version)]);
        // The host clock itself changes between runs. Its actual effects
        // are bound below by the generated log.
        if let Some(now) = options.now {
            hash.field(now.to_be_bytes());
        } else {
            hash.field([]);
        }
        if let Some(store) = &options.data_store {
            hash.field("data-store");
            hash.field(store.min_record_length.to_be_bytes());
            hash.field([u8::from(store.length_in_id)]);
        }
        let mut orders = order::Orders::default();
        for operation in operations {
            orders.request(operation);
            hash.field("op");
            hash.field(print_operation(operation));
        }
        Self {
            hash,
            properties: Vec::new(),
            orders,
            show_values: review.show_values,
        }
    }

    pub(super) fn capture(
        &mut self,
        provider: &dyn SegmentProvider,
        staged: &StagedBatch,
        files: &BinaryFiles,
        store: Option<&DataStore>,
    ) -> EditResult<()> {
        self.hash.field("head");
        self.hash.field(staged.head_before.to_string());
        if let Some(store) = store {
            self.hash.field("root");
            self.hash
                .field(store.directory().as_os_str().as_encoded_bytes());
        }
        files.visit_digests(|path, digest| {
            self.hash.field("file");
            self.hash.field(path.as_os_str().as_encoded_bytes());
            self.hash.field(digest);
        });
        for value in &staged.generated {
            self.hash.field("draw");
            self.hash.field(value.path.as_str());
            self.hash.field(&value.property);
            self.hash.field(value.kind.name());
            self.hash.field(&value.value);
        }
        for change in &staged.changes {
            if let (ChangeScope::Node, Some(before), Some(after)) =
                (change.scope, change.before, change.after)
            {
                let mut path = None;
                let mut order_delta = None;
                visit_property_changes(provider, before, after, |delta| {
                    let (before, after) = match delta {
                        PropertyChange::Added(after) => (None, Some(after)),
                        PropertyChange::Removed(before) => (Some(before), None),
                        PropertyChange::Changed { before, after } => (Some(before), Some(after)),
                    };
                    let name = after
                        .as_ref()
                        .or(before.as_ref())
                        .expect("at least one side")
                        .name
                        .clone();
                    if name == crate::writer::content_edit::tree::CHILD_ORDER {
                        order_delta = Some((before, after));
                    } else if !name.starts_with(':') {
                        let summarize = |property| PropertySummary::new(property, self.show_values);
                        self.properties.push(PropertyEdit {
                            path: Arc::clone(
                                path.get_or_insert_with(|| Arc::from(change.path.as_str())),
                            ),
                            name,
                            before: before.map(summarize),
                            after: after.map(summarize),
                        });
                    }
                })?;
                if let Some((old, new)) = order_delta {
                    self.orders.capture(
                        &change.path,
                        crate::content::NodeState::new(provider, before),
                        crate::content::NodeState::new(provider, after),
                        old.as_ref(),
                        new.as_ref(),
                    )?;
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> EditReview {
        EditReview {
            plan_id: lower_hex(&self.hash.0.finish()),
            properties: self.properties,
            order_changes: self.orders.changes,
        }
    }
}

impl PropertySummary {
    fn new(property: PropertyState, show: bool) -> Self {
        let property_type = property.property_type;
        let count = match &property.values {
            PropertyValues::Single(_) => None,
            PropertyValues::Multiple(values) => Some(values.len()),
        };
        let preview = if show && property_type != PropertyType::Binary && count.unwrap_or(1) <= 512
        {
            bounded_preview(&typed_property(property))
        } else {
            None
        };
        Self {
            property_type,
            count,
            preview,
        }
    }
}

fn bounded_preview(property: &TypedProperty) -> Option<String> {
    (encoded_property_bytes(property) <= 512).then(|| print_property(property))
}

impl TypedProperty {
    fn test_description(&self, show: bool) -> String {
        let kind = self.property_type().jcr_name();
        if show
            && self.property_type() != PropertyType::Binary
            && self.values().len() <= 512
            && let Some(preview) = bounded_preview(self)
        {
            return preview;
        }
        if self.is_multiple() {
            format!("{kind}[{}]", self.values().len())
        } else {
            kind.to_owned()
        }
    }

    pub(in crate::writer::content_edit) fn mismatch(
        &self,
        name: &str,
        expected: &Self,
        show: bool,
    ) -> String {
        let actual = self.test_description(show);
        let wanted = expected.test_description(show);
        if actual == wanted {
            format!("property {name} ({actual}) has a different value")
        } else {
            format!("property {name} is {actual}, expected {wanted}")
        }
    }
}
