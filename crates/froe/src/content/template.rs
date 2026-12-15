//! Template records: the shared structure of similar nodes.
//!
//! A template captures everything about a node that rarely changes when
//! its values change: the primary type, the mixin types, the property
//! names and types, and whether the node has zero, one, or many child
//! nodes (with the child's name in the single-child case). Nodes reference
//! their template, so the many nodes sharing a structure store it once.
//!
//! `jcr:primaryType` and `jcr:mixinTypes` live in the template head — they
//! are *not* part of the property list, and node records store no values
//! for them.

use std::sync::Arc;

use crate::content::list::uncounted_list_entries;
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::content::value::read_string_with_stored_byte_budget;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;

/// How many child nodes a template's nodes have.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ChildNodeArity {
    /// No child nodes.
    Zero,
    /// Exactly one child node, whose name the template stores.
    One {
        /// The single child's name.
        child_name: String,
    },
    /// More than one child node; the node record points to a child map.
    Many,
}

/// One property slot of a template.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PropertyTemplate {
    /// The property name.
    pub name: String,
    /// The property's type.
    pub property_type: PropertyType,
    /// Whether the property is multi-valued.
    pub is_multiple: bool,
}

/// A parsed template record.
#[derive(Clone, PartialEq, Debug)]
pub struct Template {
    /// The node's `jcr:primaryType` value, when present.
    pub primary_type: Option<String>,
    /// The node's `jcr:mixinTypes` values; empty when absent.
    pub mixin_types: Vec<String>,
    /// Whether the node has a `jcr:mixinTypes` at all: Oak's `Template`
    /// sets the head flag for any `NAMES` `jcr:mixinTypes`, an empty one —
    /// what removing a node's last mixin leaves — included.
    pub has_mixin_types: bool,
    /// The child node arity.
    pub child_arity: ChildNodeArity,
    /// The property slots, in on-disk order. The position of a slot is the
    /// index of its value in the node's property value list.
    pub properties: Vec<PropertyTemplate>,
}

impl Template {
    /// Finds a property slot by name, returning its index and template.
    #[must_use]
    pub fn property_by_name(&self, name: &str) -> Option<(usize, &PropertyTemplate)> {
        self.properties
            .iter()
            .enumerate()
            .find(|(_, property)| property.name == name)
    }
}

/// A cache-owned template with a separate name order for faster wide lookups.
#[derive(Clone)]
pub(crate) struct CachedTemplate {
    pub(crate) template: Arc<Template>,
    pub(crate) property_slots_by_name: Option<Arc<[usize]>>,
}

impl CachedTemplate {
    pub(crate) fn new(template: Template) -> Self {
        const LINEAR_LOOKUP_MAXIMUM: usize = 32;
        let property_slots_by_name =
            (template.properties.len() > LINEAR_LOOKUP_MAXIMUM).then(|| {
                let mut slots: Vec<_> = (0..template.properties.len()).collect();
                // The original slot breaks ties so a duplicate name still selects
                // the first value in the on-disk property list.
                slots.sort_unstable_by(|left, right| {
                    template.properties[*left]
                        .name
                        .cmp(&template.properties[*right].name)
                        .then_with(|| left.cmp(right))
                });
                Arc::from(slots)
            });
        Self {
            template: Arc::new(template),
            property_slots_by_name,
        }
    }

    pub(crate) fn property_slot(&self, name: &str) -> Option<usize> {
        let Some(slots) = &self.property_slots_by_name else {
            return self.template.property_by_name(name).map(|(slot, _)| slot);
        };
        let properties = &self.template.properties;
        let position = slots.partition_point(|&slot| properties[slot].name.as_str() < name);
        slots
            .get(position)
            .copied()
            .filter(|&slot| properties[slot].name == name)
    }
}

/// Reads the template record at `identifier`.
///
/// Layout: a 32-bit head (flag bits 31–28, ten bits of mixin count, and
/// eighteen bits of property count), then in order: the primary type name
/// identifier (bit 31), the mixin name identifiers (bit 30), the single
/// child name identifier (bits 29 and 28 both clear), the property name
/// list identifier and one signed type byte per property (property count
/// above zero). Negative type bytes mark multi-valued properties.
pub fn read_template(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
) -> Result<Template> {
    read_template_internal(provider, identifier, None).map(|(template, _)| template)
}

/// Reads a template after bounding its property-slot vector and the
/// cumulative stored bytes of every name it materializes.
///
/// The returned byte count is the cumulative stored size of the primary
/// type, mixin, single-child, and property names read for this template.
/// Callers that need cache-independent resource accounting can charge that
/// count in addition to their record-lookup work.
pub fn read_template_with_limits(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    maximum_properties: u64,
    maximum_stored_name_bytes: u64,
) -> Result<(Template, u64)> {
    read_template_internal(
        provider,
        identifier,
        Some((maximum_properties, maximum_stored_name_bytes)),
    )
}

/// Logical record lookups performed while resolving a template's names.
///
/// This is computed from the already-read template head so a bounded caller
/// can reserve the complete lookup charge before following any of the name
/// records. One unit is charged for each decoded name and for each property
/// name-list entry selected by the parser.
pub(crate) fn template_name_lookup_work(head: u32) -> u64 {
    let has_primary_type = head & (1 << 31) != 0;
    let has_mixin_types = head & (1 << 30) != 0;
    let zero_child_nodes = head & (1 << 29) != 0;
    let many_child_nodes = head & (1 << 28) != 0;
    let mixin_count = u64::from((head >> 18) & 0x3ff);
    let property_count = u64::from(head & 0x3ffff);

    u64::from(has_primary_type)
        .saturating_add(if has_mixin_types { mixin_count } else { 0 })
        .saturating_add(u64::from(!zero_child_nodes && !many_child_nodes))
        .saturating_add(property_count.saturating_mul(2))
}

fn read_template_internal(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    limits: Option<(u64, u64)>,
) -> Result<(Template, u64)> {
    let view = provider.segment(identifier.segment)?;
    let record_number = identifier.record_number;
    let head = view.read_u32(record_number, 0)?;
    let has_primary_type = head & (1 << 31) != 0;
    let has_mixin_types = head & (1 << 30) != 0;
    let zero_child_nodes = head & (1 << 29) != 0;
    let many_child_nodes = head & (1 << 28) != 0;
    let mixin_count = ((head >> 18) & 0x3FF) as usize;
    let property_count = (head & 0x3FFFF) as usize;
    if let Some((maximum_properties, _)) = limits
        && property_count as u64 > maximum_properties
    {
        return Err(Error::TemplatePropertyBudgetExceeded {
            maximum_properties,
            attempted_properties: property_count as u64,
        });
    }
    let mut stored_name_bytes = 0;

    let mut cursor = 4usize;
    let read_identifier = |cursor: &mut usize| -> Result<RecordIdentifier> {
        let identifier = view.read_record_identifier(record_number, *cursor, 0)?;
        *cursor += 6;
        Ok(identifier)
    };

    let primary_type = if has_primary_type {
        let name_identifier = read_identifier(&mut cursor)?;
        Some(read_template_name(
            provider,
            name_identifier,
            limits,
            &mut stored_name_bytes,
        )?)
    } else {
        None
    };

    let mut mixin_types = Vec::new();
    if has_mixin_types {
        for _ in 0..mixin_count {
            let name_identifier = read_identifier(&mut cursor)?;
            mixin_types.push(read_template_name(
                provider,
                name_identifier,
                limits,
                &mut stored_name_bytes,
            )?);
        }
    }

    // The readers check the many-children bit first; well-formed data
    // never has both arity bits set.
    let child_arity = if many_child_nodes {
        ChildNodeArity::Many
    } else if zero_child_nodes {
        ChildNodeArity::Zero
    } else {
        let name_identifier = read_identifier(&mut cursor)?;
        ChildNodeArity::One {
            child_name: read_template_name(
                provider,
                name_identifier,
                limits,
                &mut stored_name_bytes,
            )?,
        }
    };

    let mut properties = Vec::with_capacity(property_count.min(1024));
    if property_count > 0 {
        let name_list_identifier = read_identifier(&mut cursor)?;
        let type_bytes = view.read_bytes(record_number, cursor, property_count)?;
        let name_identifiers =
            uncounted_list_entries(provider, name_list_identifier, property_count as u64)?;
        for (&raw_type_byte, name_identifier) in type_bytes.iter().zip(name_identifiers) {
            let type_byte = raw_type_byte as i8;
            let tag = type_byte.unsigned_abs();
            let property_type =
                PropertyType::from_tag(tag).ok_or_else(|| Error::InvalidFormat {
                    details: format!(
                        "template {identifier} declares invalid property type tag {type_byte}"
                    ),
                })?;
            properties.push(PropertyTemplate {
                name: read_template_name(
                    provider,
                    name_identifier,
                    limits,
                    &mut stored_name_bytes,
                )?,
                property_type,
                is_multiple: type_byte < 0,
            });
        }
    }

    Ok((
        Template {
            primary_type,
            mixin_types,
            has_mixin_types,
            child_arity,
            properties,
        },
        stored_name_bytes,
    ))
}

fn read_template_name(
    provider: &dyn SegmentProvider,
    identifier: RecordIdentifier,
    limits: Option<(u64, u64)>,
    stored_name_bytes: &mut u64,
) -> Result<String> {
    match limits {
        Some((_, maximum_stored_name_bytes)) => read_string_with_stored_byte_budget(
            provider,
            identifier,
            maximum_stored_name_bytes,
            stored_name_bytes,
        ),
        None => Ok(provider.string(identifier)?.as_ref().to_owned()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        ChildNodeArity, read_template, read_template_with_limits, template_name_lookup_work,
    };
    use crate::content::property::PropertyType;
    use crate::content::provider::tests::{CountingSegmentProvider, MemorySegmentProvider};
    use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
    use crate::segment::record::RecordIdentifier;

    fn small_string_record(text: &str) -> Vec<u8> {
        let mut bytes = vec![text.len() as u8];
        bytes.extend_from_slice(text.as_bytes());
        bytes
    }

    fn identifier_bytes(record_number: u32) -> [u8; 6] {
        let mut bytes = [0u8; 6];
        bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
        bytes
    }

    /// Builds a template record. Name arguments are record numbers of
    /// string records in the same segment.
    pub(crate) fn template_record(
        primary_type_record: Option<u32>,
        mixin_records: &[u32],
        arity: &TemplateArity,
        property_name_list_record: Option<u32>,
        property_types: &[i8],
    ) -> Vec<u8> {
        let mut head = 0u32;
        if primary_type_record.is_some() {
            head |= 1 << 31;
        }
        if !mixin_records.is_empty() {
            head |= 1 << 30;
            head |= (mixin_records.len() as u32) << 18;
        }
        match arity {
            TemplateArity::Zero => head |= 1 << 29,
            TemplateArity::Many => head |= 1 << 28,
            TemplateArity::One(_) => {}
        }
        head |= property_types.len() as u32;

        let mut bytes = head.to_be_bytes().to_vec();
        if let Some(record) = primary_type_record {
            bytes.extend_from_slice(&identifier_bytes(record));
        }
        for record in mixin_records {
            bytes.extend_from_slice(&identifier_bytes(*record));
        }
        if let TemplateArity::One(child_name_record) = arity {
            bytes.extend_from_slice(&identifier_bytes(*child_name_record));
        }
        if let Some(record) = property_name_list_record {
            bytes.extend_from_slice(&identifier_bytes(record));
        }
        for type_byte in property_types {
            bytes.push(*type_byte as u8);
        }
        bytes
    }

    pub(crate) enum TemplateArity {
        Zero,
        One(u32),
        #[allow(
            dead_code,
            reason = "exercised once node tests build many-children fixtures"
        )]
        Many,
    }

    #[test]
    fn reads_a_full_template() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        // Strings: 1 = primary type, 2 = mixin, 3-4 = property names.
        // Record 10: bucket of the two property name identifiers.
        // Record 20: the template.
        let mut property_name_bucket = Vec::new();
        property_name_bucket.extend_from_slice(&identifier_bytes(3));
        property_name_bucket.extend_from_slice(&identifier_bytes(4));
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("nt:file")),
                    (2, 4, small_string_record("mix:versionable")),
                    (3, 4, small_string_record("jcr:created")),
                    (4, 4, small_string_record("jcr:predecessors")),
                    (10, 2, property_name_bucket),
                    (
                        20,
                        6,
                        template_record(
                            Some(1),
                            &[2],
                            &TemplateArity::Zero,
                            Some(10),
                            &[5, -9], // single DATE, multi-valued REFERENCE
                        ),
                    ),
                ],
            ),
        );

        let template =
            read_template(&provider, RecordIdentifier::new(segment, 20)).expect("template");
        assert_eq!(template.primary_type.as_deref(), Some("nt:file"));
        assert_eq!(template.mixin_types, vec!["mix:versionable"]);
        assert_eq!(template.child_arity, ChildNodeArity::Zero);
        assert_eq!(template.properties.len(), 2);
        assert_eq!(template.properties[0].name, "jcr:created");
        assert_eq!(template.properties[0].property_type, PropertyType::Date);
        assert!(!template.properties[0].is_multiple);
        assert_eq!(template.properties[1].name, "jcr:predecessors");
        assert_eq!(
            template.properties[1].property_type,
            PropertyType::Reference
        );
        assert!(template.properties[1].is_multiple);

        let (index, property) = template
            .property_by_name("jcr:predecessors")
            .expect("found");
        assert_eq!(index, 1);
        assert!(property.is_multiple);
        assert!(template.property_by_name("missing").is_none());
    }

    #[test]
    fn reads_single_child_templates() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("jcr:content")),
                    (
                        20,
                        6,
                        template_record(None, &[], &TemplateArity::One(1), None, &[]),
                    ),
                ],
            ),
        );
        let template =
            read_template(&provider, RecordIdentifier::new(segment, 20)).expect("template");
        assert_eq!(template.primary_type, None);
        assert_eq!(template.mixin_types, Vec::<String>::new());
        assert_eq!(
            template.child_arity,
            ChildNodeArity::One {
                child_name: "jcr:content".to_owned()
            }
        );
        assert_eq!(template.properties, Vec::new());
    }

    #[test]
    fn ordinary_template_parsing_uses_the_provider_string_surface() {
        let segment = data_segment_identifier(2);
        let mut inner = MemorySegmentProvider::default();
        inner.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("child")),
                    (
                        20,
                        6,
                        template_record(None, &[], &TemplateArity::One(1), None, &[]),
                    ),
                ],
            ),
        );
        let provider = CountingSegmentProvider::new(&inner);

        let template =
            read_template(&provider, RecordIdentifier::new(segment, 20)).expect("template");
        assert_eq!(
            template.child_arity,
            ChildNodeArity::One {
                child_name: "child".to_owned()
            }
        );
        assert_eq!(provider.string_reads(), 1);
    }

    #[test]
    fn rejects_invalid_property_type_tags() {
        let segment = data_segment_identifier(1);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("broken")),
                    (
                        20,
                        6,
                        template_record(None, &[], &TemplateArity::Zero, Some(1), &[13]),
                    ),
                ],
            ),
        );
        assert!(read_template(&provider, RecordIdentifier::new(segment, 20)).is_err());
    }

    #[test]
    fn bounded_template_refuses_property_slots_at_the_exact_boundary() {
        let segment = data_segment_identifier(3);
        let mut property_name_bucket = Vec::new();
        property_name_bucket.extend_from_slice(&identifier_bytes(1));
        property_name_bucket.extend_from_slice(&identifier_bytes(2));
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("first")),
                    (2, 4, small_string_record("second")),
                    (10, 2, property_name_bucket),
                    (
                        20,
                        6,
                        template_record(None, &[], &TemplateArity::Zero, Some(10), &[1, 1]),
                    ),
                ],
            ),
        );
        let identifier = RecordIdentifier::new(segment, 20);

        assert!(matches!(
            read_template_with_limits(&provider, identifier, 1, u64::MAX),
            Err(crate::Error::TemplatePropertyBudgetExceeded {
                maximum_properties: 1,
                attempted_properties: 2,
            })
        ));
        let (template, stored_name_bytes) = read_template_with_limits(&provider, identifier, 2, 11)
            .expect("the exact property and name-byte limits fit");
        assert_eq!(template.properties.len(), 2);
        assert_eq!(stored_name_bytes, 11);
    }

    #[test]
    fn bounded_template_refuses_a_name_before_materializing_it() {
        let segment = data_segment_identifier(4);
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, small_string_record("child")),
                    (
                        20,
                        6,
                        template_record(None, &[], &TemplateArity::One(1), None, &[]),
                    ),
                ],
            ),
        );
        let identifier = RecordIdentifier::new(segment, 20);

        assert!(matches!(
            read_template_with_limits(&provider, identifier, 0, 4),
            Err(crate::Error::StringMaterializationBudgetExceeded {
                maximum_stored_bytes: 4,
                attempted_stored_bytes: 5,
                value_identifier,
            }) if value_identifier == RecordIdentifier::new(segment, 1)
        ));
        assert_eq!(
            read_template_with_limits(&provider, identifier, 0, 5)
                .expect("the exact name-byte limit fits")
                .1,
            5
        );
    }

    #[test]
    fn template_lookup_work_counts_every_name_and_property_list_entry() {
        let head = (1 << 31) // primary type
            | (1 << 30) // mixins
            | (3 << 18) // three mixins
            | 2; // two properties; neither child-arity bit means one child
        assert_eq!(template_name_lookup_work(head), 9);
        assert_eq!(template_name_lookup_work(1 << 29), 0);
    }

    #[test]
    fn corrupt_four_byte_template_with_max_property_count_fails_cleanly() {
        let segment = data_segment_identifier(5);
        let mut provider = MemorySegmentProvider::default();
        // 4-byte corrupt template: zero-child flag + property_count = 262_143 (0x3ffff).
        let head = ((1u32 << 29) | 262_143u32).to_be_bytes().to_vec();
        provider.insert(segment, synthetic_data_segment(&[], &[(20, 6, head)]));
        let error = read_template(&provider, RecordIdentifier::new(segment, 20))
            .expect_err("truncated template declaring 262143 properties must fail");
        assert!(matches!(error, crate::Error::InvalidFormat { .. }));
    }

    #[test]
    fn truncated_template_missing_property_type_bytes_fails_before_reading_list() {
        let segment = data_segment_identifier(6);
        let mut provider = MemorySegmentProvider::default();
        // Header + 6-byte name_list_identifier (pointing to nonexistent record 99)
        // declaring 262_143 properties, with 0 trailing property type bytes.
        let head = (1u32 << 29) | 262_143u32;
        let mut bytes = head.to_be_bytes().to_vec();
        bytes.extend_from_slice(&identifier_bytes(99));
        provider.insert(segment, synthetic_data_segment(&[], &[(20, 6, bytes)]));
        let error = read_template(&provider, RecordIdentifier::new(segment, 20))
            .expect_err("template missing trailing property type bytes must fail");
        assert!(matches!(error, crate::Error::InvalidFormat { .. }));
    }
}
