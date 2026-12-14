//! Orphaned version histories: `nt:versionHistory` nodes under
//! `/jcr:system/jcr:versionStorage` whose `jcr:versionableUuid` no longer
//! matches any live `jcr:uuid` outside version storage.
//!
//! Structurally these are reachable content — no generation sweep may touch
//! them — but semantically they are garbage the moment their versionable is
//! gone, and on a long-lived store they pin the version payloads and inline
//! binaries of everything ever deleted. The planner therefore detects them
//! on every run and reports what they hold; removing them is a separate,
//! explicitly confirmed decision the caller selects, because a versionable
//! recreated with its old identifier — a content package reinstall —
//! re-attaches the surviving history, and purging forfeits that.
//!
//! Detection is two ordered passes so the memory bound never depends on
//! tree-visit order: a pre-scan of the version-storage subtree collects
//! every history's facts, and the main verification walk then matches live
//! identifiers against that set, removing each match — so resident memory
//! is bounded by the history count, never by the store's referenceable-node
//! count.

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::provider::SegmentProvider;
use crate::content::value::BinaryValue;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;
use std::collections::{HashMap, HashSet};

/// Everything the pre-scan established about one version history.
pub(crate) struct HistoryFacts {
    /// The `nt:versionHistory` node record — the subtree root a purge omits.
    pub(crate) record: RecordIdentifier,
    /// The history's path relative to the version-storage root.
    pub(crate) path: String,
    /// Nodes in the history's subtree, the history node included.
    pub(crate) nodes: u64,
    /// Inline binary bytes stored in the subtree's properties.
    pub(crate) inline_binary_bytes: u64,
    /// External binary references stored in the subtree's properties.
    pub(crate) external_references: u64,
    /// Bulk segments the subtree's long inline binaries occupy.
    pub(crate) bulk_segments: HashSet<SegmentIdentifier>,
    /// The newest `jcr:created` among the subtree's `nt:version` nodes, as
    /// seconds since the Unix epoch, when one parsed.
    pub(crate) newest_version_created: Option<i64>,
    /// Whether any frozen node froze an `nt:configuration` — such histories
    /// belong to configuration versioning and are excluded from purging.
    pub(crate) freezes_a_configuration: bool,
    /// `jcr:uuid` values inside the subtree — the history's own, its
    /// versions' — for the advisory inbound-reference pass. Collected only
    /// when a purge is selected, because only that pass reads them.
    pub(crate) internal_identifiers: Vec<u128>,
}

/// What the version-storage pre-scan collects and the main walk resolves.
#[derive(Default)]
pub(crate) struct VersionStorageCensus {
    /// `jcr:versionableUuid` to facts (a list so duplicate version histories
    /// sharing one versionable identifier are all retained rather than
    /// dropping earlier facts or bulk segments). The main walk removes each
    /// entry a live `jcr:uuid` matches, so what remains afterwards is the
    /// orphans.
    histories: HashMap<u128, Vec<HistoryFacts>>,
    /// Bulk segments of histories whose versionables turned out alive,
    /// merged here as their facts are released.
    pub(crate) live_history_bulk: HashSet<SegmentIdentifier>,
    /// Intermediate directory nodes (`xx/yy/zz`) by relative path.
    pub(crate) intermediates: Vec<(String, RecordIdentifier)>,
    /// Histories under each intermediate path, so pruning can prove an
    /// intermediate keeps no history.
    pub(crate) histories_under_intermediate: HashMap<String, u64>,
    /// `jcr:versionableUuid` values that did not parse as identifiers.
    pub(crate) malformed_identifiers: u64,
    /// Histories in total, before any matching.
    pub(crate) total_histories: u64,
    /// Every live `jcr:uuid` the content walk reported. Kept as a set
    /// rather than resolved immediately, because the content walk runs
    /// *before* the pre-scan registers any history: a removal at report
    /// time would find nothing to remove.
    live_identifiers: HashSet<u128>,
}

impl VersionStorageCensus {
    /// Records one live identifier. The matched history — whether already
    /// registered or only seen by the later pre-scan — is released by
    /// [`Self::resolve_live_matches`].
    pub(crate) fn mark_live(&mut self, identifier: u128) {
        self.live_identifiers.insert(identifier);
    }

    /// Releases every history a recorded live identifier matches. Bulk
    /// segments the released histories hold move to the live side, so the
    /// released-bulk computation later cannot count them as freed. Called
    /// once both walks are complete; `orphans` is meaningless before it.
    pub(crate) fn resolve_live_matches(&mut self) {
        for identifier in std::mem::take(&mut self.live_identifiers) {
            if let Some(histories) = self.histories.remove(&identifier) {
                for facts in histories {
                    self.live_history_bulk.extend(facts.bulk_segments);
                }
            }
        }
    }

    /// The histories no live identifier matched, keyed by versionable
    /// identifier. Meaningful only after [`Self::resolve_live_matches`].
    pub(crate) fn orphans(&self) -> impl Iterator<Item = (&u128, &HistoryFacts)> {
        self.histories
            .iter()
            .flat_map(|(identifier, list)| list.iter().map(move |facts| (identifier, facts)))
    }
}

/// Rides the version-storage subtree walk, attributing every node to the
/// history above it. Depth-first order makes the attribution exact: a
/// history's descendants follow it contiguously, and histories never nest.
pub(crate) struct VersionStoragePreScan<'census> {
    pub(crate) census: &'census mut VersionStorageCensus,
    /// The store-wide external-binary census. Version storage is part of
    /// the head, and this walk is the only one that certifies most of its
    /// records — an external reference seen here and nowhere else would
    /// otherwise be missing from the footprint entirely.
    pub(crate) external_binaries: &'census mut super::ExternalBinaryCensus,
    /// Whether `internal_identifiers` are collected (a purge is selected).
    pub(crate) collect_internal_identifiers: bool,
    /// The history currently being attributed, as `(path, identifier)`.
    current: Option<(String, u128)>,
}

impl<'census> VersionStoragePreScan<'census> {
    pub(crate) fn new(
        census: &'census mut VersionStorageCensus,
        external_binaries: &'census mut super::ExternalBinaryCensus,
        collect_internal_identifiers: bool,
    ) -> Self {
        Self {
            census,
            external_binaries,
            collect_internal_identifiers,
            current: None,
        }
    }

    /// Opens a new history context at `path`.
    fn begin_history(&mut self, path: &str, node: &NodeState<'_>, properties: &[PropertyState]) {
        self.census.total_histories += 1;
        // Counted for every history, parseable or not: an unclassified
        // history still occupies its intermediates, and an intermediate
        // that holds one must never be pruned as empty.
        for ancestor in intermediate_prefixes(path) {
            *self
                .census
                .histories_under_intermediate
                .entry(ancestor.to_owned())
                .or_default() += 1;
        }
        let Some(identifier) =
            single_string_property(properties, "jcr:versionableUuid").and_then(parse_identifier)
        else {
            self.census.malformed_identifiers += 1;
            self.current = None;
            return;
        };
        self.census
            .histories
            .entry(identifier)
            .or_default()
            .push(HistoryFacts {
                record: node.record_identifier(),
                path: path.to_owned(),
                nodes: 0,
                inline_binary_bytes: 0,
                external_references: 0,
                bulk_segments: HashSet::new(),
                newest_version_created: None,
                freezes_a_configuration: false,
                internal_identifiers: Vec::new(),
            });
        self.current = Some((path.to_owned(), identifier));
    }

    /// Attributes one node to the current history.
    fn attribute(
        &mut self,
        provider: &dyn SegmentProvider,
        identifier: u128,
        properties: &[PropertyState],
    ) {
        let collect_internal = self.collect_internal_identifiers;
        let Some(facts) = self
            .census
            .histories
            .get_mut(&identifier)
            .and_then(|list| list.last_mut())
        else {
            return;
        };
        facts.nodes += 1;
        let primary_type = single_name_property(properties, "jcr:primaryType");
        for property in properties {
            for value in property_values(property) {
                match value {
                    PropertyValue::Binary(BinaryValue::Inline {
                        length,
                        record_identifier,
                    }) => {
                        facts.inline_binary_bytes =
                            facts.inline_binary_bytes.saturating_add(*length);
                        collect_bulk_blocks(
                            provider,
                            *record_identifier,
                            *length,
                            &mut facts.bulk_segments,
                        );
                    }
                    PropertyValue::Binary(BinaryValue::External { .. }) => {
                        facts.external_references += 1;
                    }
                    _ => {}
                }
            }
            if property.name == "jcr:created"
                && primary_type == Some("nt:version")
                && let Some(text) = first_text(property)
                && let Some(epoch_seconds) = parse_iso8601_epoch_seconds(&text)
            {
                facts.newest_version_created = Some(
                    facts
                        .newest_version_created
                        .map_or(epoch_seconds, |newest| newest.max(epoch_seconds)),
                );
            }
            if property.name == "jcr:frozenPrimaryType"
                && first_text(property).as_deref() == Some("nt:configuration")
            {
                facts.freezes_a_configuration = true;
            }
            if collect_internal
                && property.name == "jcr:uuid"
                && let Some(parsed) = first_text(property).as_deref().and_then(parse_identifier)
            {
                facts.internal_identifiers.push(parsed);
            }
        }
    }
}

impl crate::tooling::VerifiedContentObserver for VersionStoragePreScan<'_> {
    fn wants_property(&self, name: &str, property_type: PropertyType) -> bool {
        property_type == PropertyType::Binary
            || matches!(
                name,
                "jcr:primaryType" | "jcr:versionableUuid" | "jcr:created" | "jcr:frozenPrimaryType"
            )
            || (self.collect_internal_identifiers && name == "jcr:uuid")
    }

    /// One node of the version-storage subtree, in walk order.
    fn node_verified(
        &mut self,
        provider: &dyn SegmentProvider,
        path: &str,
        node: &NodeState<'_>,
        properties: &[PropertyState],
    ) {
        // Every certified record's values reach the store-wide external
        // census — intermediates and unattributed nodes included, because
        // the footprint describes the head, not the orphan set.
        for property in properties {
            for value in property_values(property) {
                self.external_binaries.observe_value(value);
            }
        }
        if let Some((current_path, identifier)) = &self.current {
            if within(path, current_path) {
                let identifier = *identifier;
                self.attribute(provider, identifier, properties);
                return;
            }
            self.current = None;
        }
        if single_name_property(properties, "jcr:primaryType") == Some("nt:versionHistory") {
            let begun = path.to_owned();
            self.begin_history(&begun, node, properties);
            if let Some((_, identifier)) = &self.current {
                let identifier = *identifier;
                self.attribute(provider, identifier, properties);
            }
            return;
        }
        // Not a history and not inside one: an intermediate directory node.
        // The version-storage root itself (the empty path) is never pruned,
        // so it is not recorded as one.
        if !path.is_empty() {
            self.census
                .intermediates
                .push((path.to_owned(), node.record_identifier()));
        }
    }
}

/// Whether `path` lies within the subtree rooted at `root` (or is it).
fn within(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The proper ancestors of a history path, excluding the root itself:
/// `/xx/yy/zz/uuid` yields `/xx`, `/xx/yy`, `/xx/yy/zz`.
fn intermediate_prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .skip(1)
        .map(|(position, _)| &path[..position])
}

/// The single textual value of a named string-like property.
fn single_string_property<'properties>(
    properties: &'properties [PropertyState],
    name: &str,
) -> Option<&'properties str> {
    properties
        .iter()
        .find(|property| property.name == name)
        .and_then(|property| match &property.values {
            PropertyValues::Single(PropertyValue::String(text) | PropertyValue::Name(text)) => {
                Some(text.as_str())
            }
            _ => None,
        })
}

/// The single name value of a named property.
fn single_name_property<'properties>(
    properties: &'properties [PropertyState],
    name: &str,
) -> Option<&'properties str> {
    single_string_property(properties, name)
}

/// Every value of a property, single or multiple.
fn property_values(property: &PropertyState) -> impl Iterator<Item = &PropertyValue> {
    match &property.values {
        PropertyValues::Single(value) => std::slice::from_ref(value).iter(),
        PropertyValues::Multiple(values) => values.iter(),
    }
}

/// The first value's text, whatever the property's type renders as.
fn first_text(property: &PropertyState) -> Option<String> {
    property_values(property)
        .next()
        .and_then(PropertyValue::as_text)
}

/// The bulk segments holding one long inline binary's blocks. Shorter
/// binaries live in data segments the copy rewrites anyway, exactly the
/// rule `RecordWriter::copy_binary_value` applies.
pub(crate) fn collect_bulk_blocks(
    provider: &dyn SegmentProvider,
    value: RecordIdentifier,
    length: u64,
    bulk_segments: &mut HashSet<SegmentIdentifier>,
) {
    if length < crate::writer::record_writer::MEDIUM_VALUE_LIMIT as u64 {
        return;
    }
    let block_count = length.div_ceil(crate::content::value::BLOCK_SIZE);
    let Ok(view) = provider.segment(value.segment) else {
        return;
    };
    let Ok(list_identifier) = view.read_record_identifier(value.record_number, 8, 0) else {
        return;
    };
    let Ok(blocks) =
        crate::content::list::uncounted_list_entries(provider, list_identifier, block_count)
    else {
        return;
    };
    for block in blocks {
        if block.segment.is_bulk_segment() {
            bulk_segments.insert(block.segment);
        }
    }
}

/// Parses a JCR identifier — `8-4-4-4-12` hexadecimal — to its 128 bits,
/// case-insensitively, so the set and any external oracle comparing string
/// equality can never diverge on case.
pub(crate) fn parse_identifier(text: &str) -> Option<u128> {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    let mut value: u128 = 0;
    for (position, byte) in bytes.iter().enumerate() {
        match position {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return None;
                }
            }
            _ => {
                let digit = (*byte as char).to_digit(16)?;
                value = (value << 4) | u128::from(digit);
            }
        }
    }
    Some(value)
}

/// Seconds since the Unix epoch of an ISO-8601 timestamp in the form Oak
/// serializes dates, floored toward the past.
///
/// The parse itself is [`crate::java::parse_epoch_milliseconds`], which is
/// Jackrabbit's own and is shared with the Lucene document maker. The
/// division is euclidean because `/` truncates toward zero, which would
/// round a pre-epoch instant with a fraction *up* — `None` for anything
/// that does not parse, because a date the store renders strangely must
/// never fail a plan.
pub(crate) fn parse_iso8601_epoch_seconds(text: &str) -> Option<i64> {
    crate::java::parse_epoch_milliseconds(text).map(|milliseconds| milliseconds.div_euclid(1_000))
}

#[cfg(test)]
mod tests {
    use super::{intermediate_prefixes, parse_identifier, parse_iso8601_epoch_seconds, within};

    /// Hand-computed epochs, including the offsets Oak actually writes.
    #[test]
    fn epochs_match_a_hand_computed_table() {
        let table = [
            ("1970-01-01T00:00:00.000Z", 0),
            ("1970-01-01T01:00:00.000+01:00", 0),
            ("1969-12-31T23:00:00.000-01:00", 0),
            ("2012-03-01T12:30:45.678+01:00", 1_330_601_445),
            ("2026-08-19T07:02:27.000Z", 1_787_122_947),
            // A pre-epoch instant with a fraction floors toward the past,
            // which truncating division would get wrong by a second.
            ("1969-12-31T23:59:59.999Z", -1),
        ];
        for (text, expected) in table {
            assert_eq!(
                parse_iso8601_epoch_seconds(text),
                Some(expected),
                "for {text}"
            );
        }
    }

    #[test]
    fn malformed_dates_parse_to_nothing() {
        for text in [
            "",
            "2012-03-01",
            "2012-03-01T12:30:45",
            "2012-13-01T12:30:45.000Z",
            "2012-03-01T12:30:45.678+0100",
            // Jackrabbit's own parser wants the milliseconds, and a date
            // it refuses is one Oak would refuse too: the planner then
            // keeps the history rather than aging it out.
            "2026-08-19T07:02:27Z",
            "not a date at all",
        ] {
            assert_eq!(parse_iso8601_epoch_seconds(text), None, "for {text}");
        }
    }

    #[test]
    fn identifiers_parse_case_insensitively_and_reject_malformation() {
        let lower = parse_identifier("00b6d84c-9256-5b98-a45f-1bb0a9fef2ef");
        let upper = parse_identifier("00B6D84C-9256-5B98-A45F-1BB0A9FEF2EF");
        assert!(lower.is_some());
        assert_eq!(lower, upper);
        for text in [
            "",
            "00b6d84c92565b98a45f1bb0a9fef2ef",
            "00b6d84c-9256-5b98-a45f-1bb0a9fef2eg",
            "00b6d84c-9256-5b98-a45f-1bb0a9fef2ef0",
        ] {
            assert_eq!(parse_identifier(text), None, "for {text}");
        }
    }

    #[test]
    fn subtree_membership_respects_name_boundaries() {
        assert!(within("/00/1f/2e/history", "/00/1f/2e/history"));
        assert!(within("/00/1f/2e/history/1.0", "/00/1f/2e/history"));
        assert!(!within("/00/1f/2e/history-two", "/00/1f/2e/history"));
        assert!(!within("/00/1f/2e", "/00/1f/2e/history"));
    }

    #[test]
    fn intermediate_prefixes_name_every_proper_ancestor() {
        let prefixes: Vec<&str> = intermediate_prefixes("/00/1f/2e/history").collect();
        assert_eq!(prefixes, ["/00", "/00/1f", "/00/1f/2e"]);
    }

    #[test]
    fn duplicate_versionable_uuid_retains_all_histories_and_bulk_segments() {
        use crate::content::node::{NodeState, PropertyState, PropertyValues};
        use crate::content::property::{PropertyType, PropertyValue};
        use crate::content::value::BinaryValue;
        use crate::segment::parsed_segment::MAXIMUM_SEGMENT_SIZE;
        use crate::tooling::VerifiedContentObserver as _;
        use crate::writer::maintenance::planning::ExternalBinaryCensus;
        use crate::writer::record_writer::ChildNodesToWrite;
        use crate::writer::record_writer::test_support::new_writer;

        let mut writer = new_writer();
        let bytes_a = vec![0x11u8; MAXIMUM_SEGMENT_SIZE + 64];
        let bytes_b = vec![0x22u8; MAXIMUM_SEGMENT_SIZE + 64];
        let bulk_a = writer
            .write_binary_stream(bytes_a.as_slice())
            .expect("bulk a");
        let bulk_b = writer
            .write_binary_stream(bytes_b.as_slice())
            .expect("bulk b");
        let node_a = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("node a");
        let node_b = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("node b");
        let store = writer.finish().expect("finish");

        let shared_uuid_text = "00b6d84c-9256-5b98-a45f-1bb0a9fef2ef";
        let shared_uuid = parse_identifier(shared_uuid_text).expect("parse uuid");

        let make_props = |bulk_record| {
            vec![
                PropertyState {
                    name: "jcr:primaryType".to_owned(),
                    property_type: PropertyType::Name,
                    values: PropertyValues::Single(PropertyValue::Name(
                        "nt:versionHistory".to_owned(),
                    )),
                },
                PropertyState {
                    name: "jcr:versionableUuid".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValues::Single(PropertyValue::String(
                        shared_uuid_text.to_owned(),
                    )),
                },
                PropertyState {
                    name: "jcr:data".to_owned(),
                    property_type: PropertyType::Binary,
                    values: PropertyValues::Single(PropertyValue::Binary(BinaryValue::Inline {
                        length: (MAXIMUM_SEGMENT_SIZE + 64) as u64,
                        record_identifier: bulk_record,
                    })),
                },
            ]
        };

        let mut census = super::VersionStorageCensus::default();
        let mut external_binaries = ExternalBinaryCensus::default();
        let mut scan =
            super::VersionStoragePreScan::new(&mut census, &mut external_binaries, false);
        scan.node_verified(
            &store,
            "/00/00/00/h1",
            &NodeState::new(&store, node_a),
            &make_props(bulk_a),
        );
        scan.node_verified(
            &store,
            "/00/00/00/h2",
            &NodeState::new(&store, node_b),
            &make_props(bulk_b),
        );

        let orphans: Vec<_> = census.orphans().collect();
        assert_eq!(
            orphans.len(),
            2,
            "both duplicate versionableUuid histories must be retained"
        );
        let orphan_bulk: std::collections::HashSet<_> = orphans
            .iter()
            .flat_map(|(_, facts)| facts.bulk_segments.iter().copied())
            .collect();
        assert_eq!(
            orphan_bulk.len(),
            2,
            "both histories' bulk segments must be preserved: {orphan_bulk:?}"
        );

        let selection = super::select_purge(&census, None, 0, &std::collections::HashSet::new());
        assert_eq!(selection.histories, 2);
        assert!(selection.omitted_records.contains(&node_a));
        assert!(selection.omitted_records.contains(&node_b));

        census.mark_live(shared_uuid);
        census.resolve_live_matches();
        assert_eq!(census.orphans().count(), 0);
        assert_eq!(
            census.live_history_bulk.len(),
            2,
            "resolving a live duplicate versionableUuid must move both histories' bulk segments to live_history_bulk"
        );
    }

    fn build_over_64mib_version_history_provider(
        versionable_uuid: &str,
        internal_uuid: &str,
    ) -> (
        crate::content::provider::tests::MemorySegmentProvider,
        crate::segment::identifier::SegmentIdentifier,
        crate::segment::record::RecordIdentifier,
        u64,
    ) {
        use crate::content::provider::tests::MemorySegmentProvider;
        use crate::content::template::tests::{TemplateArity, template_record};
        use crate::content::value::{BLOCK_SIZE, MEDIUM_VALUE_LIMIT};
        use crate::segment::MAXIMUM_SEGMENT_SIZE;
        use crate::segment::parsed_segment::tests::{
            bulk_segment_identifier, data_segment_identifier, synthetic_data_segment,
        };
        use crate::segment::record::RecordIdentifier;

        let small_string = |text: &str| -> Vec<u8> {
            let mut bytes = vec![text.len() as u8];
            bytes.extend_from_slice(text.as_bytes());
            bytes
        };
        let local_id = |record_number: u32| -> [u8; 6] {
            let mut bytes = [0u8; 6];
            bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
            bytes
        };
        let foreign_id = |segment_reference: u16, record_number: u32| -> [u8; 6] {
            let mut bytes = [0u8; 6];
            bytes[0..2].copy_from_slice(&segment_reference.to_be_bytes());
            bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
            bytes
        };
        let repeated_ids = |record_number: u32, count: usize| -> Vec<u8> {
            let id = local_id(record_number);
            let mut bytes = Vec::with_capacity(count * id.len());
            for _ in 0..count {
                bytes.extend_from_slice(&id);
            }
            bytes
        };

        let data_segment = data_segment_identifier(10);
        let bulk_segment = bulk_segment_identifier(11);
        let huge_len = 64 * 1024 * 1024u64 + BLOCK_SIZE;
        let top_entries = huge_len.div_ceil(BLOCK_SIZE).div_ceil(255) as usize;
        let mut huge_string_record = ((huge_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        huge_string_record.extend_from_slice(&local_id(11));

        let bulk_bytes = vec![0xCDu8; BLOCK_SIZE as usize];
        let bulk_virtual_offset = (MAXIMUM_SEGMENT_SIZE - bulk_bytes.len()) as u32;
        let binary_len = BLOCK_SIZE * 5;
        let mut inline_binary_record = ((binary_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        inline_binary_record.extend_from_slice(&local_id(15));
        let binary_block_list = [foreign_id(1, bulk_virtual_offset); 5].concat();

        let name_bucket = [local_id(1), local_id(2), local_id(3), local_id(6)].concat();
        let value_bucket = [local_id(12), local_id(5), local_id(16), local_id(8)].concat();
        let node_bytes = [local_id(30), local_id(20), local_id(14)].concat();

        let records = vec![
            (1, 4, small_string("huge")),
            (2, 4, small_string("jcr:versionableUuid")),
            (3, 4, small_string("jcr:data")),
            (4, 5, vec![b'a'; BLOCK_SIZE as usize]),
            (5, 4, small_string(versionable_uuid)),
            (6, 4, small_string("jcr:uuid")),
            (7, 4, small_string("nt:versionHistory")),
            (8, 4, small_string(internal_uuid)),
            (10, 2, repeated_ids(4, 255)),
            (11, 2, repeated_ids(10, top_entries)),
            (12, 4, huge_string_record),
            (13, 2, name_bucket),
            (14, 2, value_bucket),
            (15, 2, binary_block_list),
            (16, 4, inline_binary_record),
            (
                20,
                6,
                template_record(Some(7), &[], &TemplateArity::Zero, Some(13), &[1, 1, 2, 1]),
            ),
            (30, 7, node_bytes),
        ];

        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            data_segment,
            synthetic_data_segment(&[bulk_segment], &records),
        );
        provider.insert(bulk_segment, bulk_bytes);
        (
            provider,
            bulk_segment,
            RecordIdentifier::new(data_segment, 30),
            binary_len,
        )
    }

    #[test]
    fn prescan_and_node_tree_verifier_succeed_with_over_64mib_string_and_binary() {
        use crate::content::node::NodeState;
        use crate::progress::DiscardedProgress;
        use crate::tooling::NodeTreeVerifier;
        use crate::writer::maintenance::planning::ExternalBinaryCensus;

        let versionable_uuid = "550e8400-e29b-41d4-a716-446655440000";
        let internal_uuid = "11111111-2222-3333-4444-555555555555";
        let (provider, bulk_segment, root, binary_len) =
            build_over_64mib_version_history_provider(versionable_uuid, internal_uuid);

        // Sanity-check that full materialization fails on the >64 MiB string property.
        assert!(matches!(
            NodeState::new(&provider, root).properties(),
            Err(crate::error::Error::InvalidFormat { .. })
        ));

        for collect_internal_identifiers in [false, true] {
            let mut census = super::VersionStorageCensus::default();
            let mut external_binaries = ExternalBinaryCensus::default();
            let mut scan = super::VersionStoragePreScan::new(
                &mut census,
                &mut external_binaries,
                collect_internal_identifiers,
            );
            NodeTreeVerifier::new(&provider)
                .verify_collecting_with_progress(root, &mut scan, &mut DiscardedProgress)
                .expect("VersionStoragePreScan succeeds without materializing >64 MiB string");

            let expected_versionable = parse_identifier(versionable_uuid).expect("valid uuid");
            let expected_internal = parse_identifier(internal_uuid).expect("valid internal uuid");
            let orphans: Vec<_> = census.orphans().collect();
            assert_eq!(orphans.len(), 1);
            assert_eq!(*orphans[0].0, expected_versionable);
            assert_eq!(orphans[0].1.inline_binary_bytes, binary_len);
            assert!(orphans[0].1.bulk_segments.contains(&bulk_segment));
            if collect_internal_identifiers {
                assert_eq!(orphans[0].1.internal_identifiers, vec![expected_internal]);
            } else {
                assert_eq!(orphans[0].1.internal_identifiers, Vec::<u128>::new());
            }
        }
    }
}

/// The purge a plan carries: which subtree roots the copy omits, and the
/// counts the actions and the summary state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PurgeSelection {
    /// The records the copy declines to enter, outside checkpoint
    /// snapshots: every selected history, plus every intermediate directory
    /// node all of whose histories are selected.
    pub(crate) omitted_records: Vec<RecordIdentifier>,
    /// Selected histories.
    pub(crate) histories: u64,
    /// Nodes those histories hold, the history nodes included.
    pub(crate) nodes: u64,
    /// The selected histories' versionable identifiers, for the report's
    /// released-bulk computation.
    pub(crate) selected_identifiers: HashSet<u128>,
    /// Orphans kept because their newest version is younger than the age
    /// bound, or carries no parsable creation date at all.
    pub(crate) kept_by_age: u64,
    /// Orphans kept because they freeze an `nt:configuration`.
    pub(crate) kept_configurations: u64,
    /// Orphans kept because a reference outside version storage names a
    /// record inside them.
    pub(crate) kept_by_references: u64,
    /// The intermediate ancestors of omitted records that are not
    /// themselves omitted — half of the context-dependent set; the caller
    /// completes it with the storage chain above version storage.
    pub(crate) context_dependent_intermediates: Vec<RecordIdentifier>,
}

/// Selects which orphans a purge removes, applying the exclusions in the
/// order an operator reads them in the plan: configuration histories, the
/// age bound, then the advisory reference demotions.
pub(crate) fn select_purge(
    census: &VersionStorageCensus,
    minimum_age: Option<std::time::Duration>,
    now_epoch_seconds: i64,
    demoted_by_references: &HashSet<u128>,
) -> PurgeSelection {
    let mut selection = PurgeSelection {
        omitted_records: Vec::new(),
        histories: 0,
        nodes: 0,
        selected_identifiers: HashSet::new(),
        kept_by_age: 0,
        kept_configurations: 0,
        kept_by_references: 0,
        context_dependent_intermediates: Vec::new(),
    };
    let mut selected_paths: Vec<&str> = Vec::new();
    for (identifier, facts) in census.orphans() {
        if facts.freezes_a_configuration {
            selection.kept_configurations += 1;
            continue;
        }
        if let Some(minimum_age) = minimum_age {
            // No parsable creation date keeps the history: an age bound the
            // planner cannot evaluate must fail closed, not open.
            let old_enough = facts.newest_version_created.is_some_and(|created| {
                now_epoch_seconds.saturating_sub(created)
                    >= i64::try_from(minimum_age.as_secs()).unwrap_or(i64::MAX)
            });
            if !old_enough {
                selection.kept_by_age += 1;
                continue;
            }
        }
        if demoted_by_references.contains(identifier) {
            selection.kept_by_references += 1;
            continue;
        }
        selection.histories += 1;
        selection.nodes += facts.nodes;
        selection.selected_identifiers.insert(*identifier);
        selection.omitted_records.push(facts.record);
        selected_paths.push(&facts.path);
    }
    // An intermediate directory node is omitted exactly when everything
    // beneath it goes: at least one history, every history beneath it
    // selected, and every *recorded* node beneath it — deeper
    // intermediates, stray leaves the pre-scan recorded as intermediates,
    // unclassified histories through the totals — itself omissible. The
    // check runs bottom-up so a single kept or unclassifiable node
    // anywhere in a chain keeps the whole chain.
    let mut selected_under: HashMap<&str, u64> = HashMap::new();
    for path in &selected_paths {
        for ancestor in intermediate_prefixes(path) {
            *selected_under.entry(ancestor).or_default() += 1;
        }
    }
    let mut blocked_children: HashMap<&str, bool> = HashMap::new();
    let mut by_depth: Vec<&(String, RecordIdentifier)> = census.intermediates.iter().collect();
    by_depth.sort_by_key(|(path, _)| std::cmp::Reverse(path.matches('/').count()));
    for (path, record) in by_depth {
        let total = census
            .histories_under_intermediate
            .get(path.as_str())
            .copied()
            .unwrap_or(0);
        let selected = selected_under.get(path.as_str()).copied().unwrap_or(0);
        let child_blocks = blocked_children
            .get(path.as_str())
            .copied()
            .unwrap_or(false);
        let omissible = total != 0 && selected == total && !child_blocks;
        if omissible {
            selection.omitted_records.push(*record);
        } else {
            if selected != 0 {
                // An ancestor that keeps some content but loses a history:
                // its head-scope copy differs from its checkpoint-scope
                // copy.
                selection.context_dependent_intermediates.push(*record);
            }
            if let Some(separator) = path.rfind('/')
                && separator != 0
            {
                *blocked_children.entry(&path[..separator]).or_default() = true;
            }
        }
    }
    selection
}

/// Orphan candidates that something outside version storage still points
/// at: an advisory pass over REFERENCE- and WEAKREFERENCE-typed property
/// values, run only when a purge is selected. Oak does not enforce
/// referential integrity, so this is best-effort protection for custom
/// applications that store version references — it demotes, and never
/// authorizes.
///
/// The walk covers the head's content tree and skips exactly the
/// version-storage subtree: references between histories are copies frozen
/// alongside the content that held them, and a checkpoint's snapshot keeps
/// resolving its own version storage regardless of the head's purge. The
/// skip is anchored to the resolved version-storage *record*, not to node
/// names, so an application node that happens to be called `jcr:system`
/// still has its references checked.
pub(crate) fn demoted_by_inbound_references(
    repository: &crate::store::Repository,
    content_root: RecordIdentifier,
    version_storage_record: Option<RecordIdentifier>,
    candidate_identifiers: &HashMap<u128, u128>,
    observer: &mut dyn crate::progress::ProgressObserver,
) -> crate::error::Result<HashSet<u128>> {
    crate::progress::observe(
        observer,
        &crate::progress::Step::new(
            "checking references into purged histories",
            crate::progress::WorkUnit::Nodes,
        ),
        |observer| {
            let mut demoted = HashSet::new();
            // Packed, not a `HashSet<RecordIdentifier>`: this set grows with
            // the content tree, and the bounded-memory case prices verifier
            // walks at eight bytes per record, not twenty-four.
            let mut visited = crate::packed_records::PackedRecordSet::new();
            let mut pending = vec![content_root];
            let mut traced = crate::progress::StrideCounter::new(512);
            while let Some(record) = pending.pop() {
                if visited.contains(record) {
                    continue;
                }
                visited.insert(record);
                traced.advance(observer);
                let node = repository.node(record);
                for property in node.properties_matching(|_, ty| {
                    matches!(
                        ty,
                        crate::content::property::PropertyType::Reference
                            | crate::content::property::PropertyType::WeakReference
                    )
                })? {
                    for value in property_values(&property) {
                        if let Some(target) = value.as_text().as_deref().and_then(parse_identifier)
                            && let Some(history) = candidate_identifiers.get(&target)
                        {
                            demoted.insert(*history);
                        }
                    }
                }
                for (_, child) in node.child_node_entries()? {
                    if Some(child.record_identifier()) == version_storage_record {
                        continue;
                    }
                    pending.push(child.record_identifier());
                }
            }
            traced.finish(observer);
            if !demoted.is_empty() {
                observer.step_concluded(&format!(
                    "{} histories kept: something still references them",
                    crate::units::format_count(crate::progress::count(demoted.len())),
                ));
            }
            Ok(demoted)
        },
    )
}

/// The map the reference pass matches against: every internal identifier of
/// every purge candidate, to the candidate's own versionable identifier.
pub(crate) fn candidate_internal_identifiers(
    census: &VersionStorageCensus,
    candidates: &HashSet<u128>,
) -> HashMap<u128, u128> {
    let mut map = HashMap::new();
    for (identifier, facts) in census.orphans() {
        if !candidates.contains(identifier) {
            continue;
        }
        for internal in &facts.internal_identifiers {
            map.insert(*internal, *identifier);
        }
    }
    map
}
