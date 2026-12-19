//! Node search: finding nodes by property, child, or value across every
//! data segment.
//!
//! `search_nodes` scans every node record in the store — not only those
//! reachable from the current head, so it finds nodes in old revisions
//! and orphaned by garbage — and reports those matching all of the
//! query's predicates. The scan fans out across host cores over windows
//! of segments, visiting matches in archive probe order so a limit still
//! stops after a bounded prefix. Worker threads share the provider's
//! existing byte-budgeted caches; they do not clone them.

use crate::parallel::worker_count;
use std::ops::ControlFlow;
use std::sync::mpsc::sync_channel;

use crate::content::node::{NodeState, decoded_property_value_bytes};
use crate::content::property::read_property_value;
use crate::content::provider::SegmentProvider;
use crate::content::template::Template;
use crate::error::Result;
use crate::progress::{DiscardedProgress, ProgressObserver, Step, WorkUnit};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::{RecordIdentifier, RecordType};
use crate::store::{ArchiveSet, open_regular_archives_no_follow_with_progress};

/// The predicates a node must satisfy to match.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    /// Property names the node must have.
    pub has_properties: Vec<String>,
    /// Child names the node must have.
    pub has_children: Vec<String>,
    /// `(property name, string value)` pairs the node must carry (as a
    /// single value or a member of a multi-valued property).
    pub property_values: Vec<(String, String)>,
}

impl SearchQuery {
    /// Whether the query has any predicate.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.has_properties.is_empty()
            && self.has_children.is_empty()
            && self.property_values.is_empty()
    }
}

/// A matching node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeMatch {
    /// The node's record identifier.
    pub record: RecordIdentifier,
    /// The node's stable identifier.
    pub stable_identifier: String,
}

/// The result of a node search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOutcome {
    /// The matching nodes, in scan order.
    pub matches: Vec<NodeMatch>,
    /// How many node records could not be read and were skipped —
    /// widespread corruption must be visible, not silently absent from
    /// the results.
    pub unreadable_nodes: u64,
}

/// Searches every node record in the store for nodes matching `query`.
/// A limit of zero means no limit.
pub fn search_nodes(
    directory: &std::path::Path,
    query: &SearchQuery,
    limit: usize,
) -> Result<SearchOutcome> {
    search_nodes_with_progress(directory, query, limit, &mut DiscardedProgress)
}

/// Searches exactly like [`search_nodes`], reporting the archive scan and
/// the segment sweep to `observer`. A search that stops at `limit` ends
/// its step where it stopped, not at the segment total.
pub fn search_nodes_with_progress(
    directory: &std::path::Path,
    query: &SearchQuery,
    limit: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<SearchOutcome> {
    let mut matches = Vec::new();
    let unreadable_nodes =
        search_nodes_visiting_with_limit(directory, query, limit, observer, &mut |found| {
            matches.push(found);
            ControlFlow::Continue(())
        })?;
    Ok(SearchOutcome {
        matches,
        unreadable_nodes,
    })
}

/// Searches exactly like [`search_nodes_with_progress`], handing each match
/// to `visit` as it is found instead of collecting them.
///
/// This is the form to prefer for anything that consumes matches one at a
/// time — printing them, counting them, streaming them onward. The collecting
/// form has to hold every match until the scan ends, and the scan covers every
/// node record in the store including dead revisions, so a broad predicate on
/// a large repository buffers far more than the caller ever needed at once.
/// Returning [`std::ops::ControlFlow::Break`] stops the scan.
///
/// Segments are searched in windows no wider than the host's parallelism so
/// a `--limit` still stops after a bounded prefix; matches are visited in
/// archive probe order. Worker caches are the provider's existing byte
/// budgets, shared, not copied per thread.
///
/// Returns the number of node records that could not be read, the same count
/// [`SearchOutcome::unreadable_nodes`] carries. An unreadable data segment
/// returns an error because its node records cannot be enumerated.
pub fn search_nodes_visiting(
    directory: &std::path::Path,
    query: &SearchQuery,
    observer: &mut dyn ProgressObserver,
    visit: &mut dyn FnMut(NodeMatch) -> ControlFlow<()>,
) -> Result<u64> {
    search_nodes_visiting_with_limit(directory, query, 0, observer, visit)
}

/// Like [`search_nodes_visiting`], stopping after `limit` matches (zero
/// means unlimited). For small requests the first data segment can satisfy
/// the request before the worker pool is started.
pub fn search_nodes_visiting_with_limit(
    directory: &std::path::Path,
    query: &SearchQuery,
    limit: usize,
    observer: &mut dyn ProgressObserver,
    visit: &mut dyn FnMut(NodeMatch) -> ControlFlow<()>,
) -> Result<u64> {
    let archives = open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);
    let segment_count = provider.distinct_segment_count();
    crate::progress::observe(
        observer,
        &Step::new("searching segments", WorkUnit::Segments)
            .with_total(crate::progress::count(segment_count)),
        |observer| {
            let mut unreadable_nodes = 0u64;
            let mut searched_segments = 0usize;
            observer.step_advanced(0);
            let mut remaining = limit;
            let mut accept = |hits: Result<SegmentSearchHits>| {
                let hits = hits?;
                searched_segments += 1;
                observer.step_advanced(crate::progress::count(searched_segments));
                unreadable_nodes += hits.unreadable_nodes;
                for found in hits.matches {
                    remaining = remaining.saturating_sub(1);
                    if visit(found).is_break() || (limit != 0 && remaining == 0) {
                        return Ok(ControlFlow::Break(()));
                    }
                }
                Ok(ControlFlow::Continue(()))
            };
            let mut segments = provider.distinct_segment_identifiers();
            let cancelled = std::sync::atomic::AtomicBool::new(false);
            let search =
                |identifier| search_one_segment(&provider, identifier, query, limit, &cancelled);
            if (1..=64).contains(&limit) {
                for identifier in segments.by_ref() {
                    if accept(search(identifier))?.is_break() {
                        return Ok(unreadable_nodes);
                    }
                    if !identifier.is_bulk_segment() {
                        break;
                    }
                }
            }
            visit_search_windows(segments, worker_count(segment_count), search, |hits| {
                let result = accept(hits);
                if !matches!(result, Ok(ControlFlow::Continue(()))) {
                    cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                result
            })?;
            Ok(unreadable_nodes)
        },
    )
}

struct SegmentSearchHits {
    matches: Vec<NodeMatch>,
    unreadable_nodes: u64,
}

/// Each worker accepts one segment per window. The calling thread searches
/// the first segment and collects the replies in probe order. No worker
/// receives its next segment until the visitor accepts the current window.
fn visit_search_windows<Hits: Send>(
    mut identifiers: impl Iterator<Item = SegmentIdentifier>,
    width: usize,
    search: impl Fn(SegmentIdentifier) -> Hits + Sync,
    mut visit: impl FnMut(Hits) -> Result<ControlFlow<()>>,
) -> Result<()> {
    std::thread::scope(|scope| {
        let search = &search;
        let mut workers = Vec::new();
        for _ in 1..width {
            let (assign, assignments) = sync_channel(1);
            let (reply, replies) = sync_channel(1);
            std::thread::Builder::new().spawn_scoped(scope, move || {
                for identifier in assignments {
                    if reply.send(search(identifier)).is_err() {
                        break;
                    }
                }
            })?;
            workers.push((assign, replies));
        }

        while let Some(first) = identifiers.next() {
            let mut assigned = 0;
            for ((assign, _), identifier) in workers.iter().zip(&mut identifiers) {
                assign.send(identifier).expect("search worker exited");
                assigned += 1;
            }
            if visit(search(first))?.is_break() {
                return Ok(());
            }
            for (_, replies) in &workers[..assigned] {
                if visit(replies.recv().expect("search worker exited"))?.is_break() {
                    return Ok(());
                }
            }
        }
        // The assignment senders drop here, including on a visitor error or
        // unwind, before the enclosing scope joins the workers.
        Ok(())
    })
}

fn search_one_segment(
    provider: &ArchiveSet,
    segment_identifier: SegmentIdentifier,
    query: &SearchQuery,
    limit: usize,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<SegmentSearchHits> {
    if segment_identifier.is_bulk_segment() {
        return Ok(SegmentSearchHits {
            matches: Vec::new(),
            unreadable_nodes: 0,
        });
    }
    let view = provider.segment(segment_identifier)?;
    let mut unreadable_nodes = 0u64;
    let mut matches = Vec::new();
    for entry in view.structure.record_table() {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let record_number = match entry.record_type() {
            Some(RecordType::Node) => entry.record_number,
            Some(_) => continue,
            None => {
                unreadable_nodes += 1;
                continue;
            }
        };
        let record = RecordIdentifier::new(segment_identifier, record_number);
        match node_matches(provider, record, query) {
            Ok(false) => {}
            Ok(true) => {
                let stable_identifier = NodeState::new(provider, record)
                    .stable_identifier()
                    .unwrap_or_else(|_| record.to_string());
                matches.push(NodeMatch {
                    record,
                    stable_identifier,
                });
                if limit != 0 && matches.len() == limit {
                    break;
                }
            }
            Err(_) => unreadable_nodes += 1,
        }
    }
    Ok(SegmentSearchHits {
        matches,
        unreadable_nodes,
    })
}

/// Whether one node satisfies every predicate of the query.
fn node_matches(
    provider: &dyn SegmentProvider,
    record: RecordIdentifier,
    query: &SearchQuery,
) -> Result<bool> {
    let node = NodeState::new(provider, record);

    for child_name in &query.has_children {
        if node.child_node(child_name)?.is_none() {
            return Ok(false);
        }
    }

    if query.has_properties.is_empty() && query.property_values.is_empty() {
        return Ok(true);
    }

    if !query.has_properties.is_empty() {
        let template = node.template()?;
        for property_name in &query.has_properties {
            if !template_has_property(&template, property_name) {
                return Ok(false);
            }
        }
    }

    if query.property_values.is_empty() {
        return Ok(true);
    }

    value_predicates_match(&node, &query.property_values)
}

/// Each predicate must match the first slot of that name, including
/// synthesized entries. Keep validating the rest of every selected list
/// after a hit so a damaged suffix still counts as an unreadable node.
fn value_predicates_match(node: &NodeState<'_>, predicates: &[(String, String)]) -> Result<bool> {
    let template = node.template()?;
    let mut seen = vec![false; predicates.len()];
    let mut matched = vec![false; predicates.len()];
    for (i, (name, expected)) in predicates.iter().enumerate() {
        match name.as_str() {
            "jcr:primaryType" if template.primary_type.is_some() => {
                seen[i] = true;
                matched[i] = template.primary_type.as_ref() == Some(expected);
            }
            "jcr:mixinTypes" if template.has_mixin_types => {
                seen[i] = true;
                matched[i] = template.mixin_types.contains(expected);
            }
            _ => {}
        }
    }
    if !template
        .properties
        .iter()
        .any(|p| predicates.iter().any(|(name, _)| *name == p.name))
    {
        return Ok(matched.into_iter().all(std::convert::identity));
    }
    node.visit_stored_property_records(&template, |property, slot| {
        if !predicates.iter().any(|(name, _)| *name == property.name) {
            return Ok(());
        }
        // Adjacent references to one record need only one decode. The
        // array budget still charges each occurrence, including cache hits.
        let mut previous = None;
        let mut decode = |record| {
            if let Some((last, bytes)) = previous
                && last == record
            {
                return Ok(((), bytes));
            }
            let value = read_property_value(node.provider(), record, property.property_type)?;
            let bytes = decoded_property_value_bytes(&value);
            previous = Some((record, bytes));
            for (i, (name, expected)) in predicates.iter().enumerate() {
                if !seen[i] && !matched[i] && *name == property.name {
                    matched[i] = value.as_text().is_some_and(|text| text == *expected);
                }
            }
            Ok(((), bytes))
        };
        if property.is_multiple {
            node.map_multiple_values(property, slot, decode)?;
        } else {
            decode(slot)?;
        }
        for (i, (name, _)) in predicates.iter().enumerate() {
            seen[i] |= *name == property.name;
        }
        Ok(())
    })?;
    Ok(matched.into_iter().all(std::convert::identity))
}

/// Whether `template` exposes a property named `name`, including synthesized
/// `jcr:primaryType` and `jcr:mixinTypes`.
fn template_has_property(template: &Template, name: &str) -> bool {
    (name == "jcr:primaryType" && template.primary_type.is_some())
        || (name == "jcr:mixinTypes" && template.has_mixin_types)
        || template.property_by_name(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::{SearchQuery, search_nodes, visit_search_windows};
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    use crate::writer::store_writer::WritableRepository;

    struct TestDirectory {
        path: std::path::PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-search-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn populate(directory: &std::path::Path) {
        let store = WritableRepository::open(directory).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let marked_value = writer.write_string("target").expect("value");
        let marked = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "marker".to_owned(),
                    property_type: crate::content::property::PropertyType::String,
                    values: PropertyValuesToWrite::Single(marked_value),
                }],
            )
            .expect("marked");
        let plain = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("plain");
        let content = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::Many(vec![
                    ("marked".to_owned(), marked),
                    ("plain".to_owned(), plain),
                ]),
                &[],
            )
            .expect("content");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "content".to_owned(),
                    node: content,
                },
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
    }

    #[test]
    fn finds_nodes_by_property_presence() {
        let directory = TestDirectory::new("by-property");
        populate(&directory.path);
        let query = SearchQuery {
            has_properties: vec!["marker".to_owned()],
            ..SearchQuery::default()
        };
        let outcome = search_nodes(&directory.path, &query, 0).expect("search");
        assert_eq!(outcome.matches.len(), 1, "one node has the marker property");
        assert_eq!(outcome.unreadable_nodes, 0);
    }

    #[test]
    fn finds_nodes_by_property_value() {
        let directory = TestDirectory::new("by-value");
        populate(&directory.path);
        let query = SearchQuery {
            property_values: vec![("marker".to_owned(), "target".to_owned())],
            ..SearchQuery::default()
        };
        assert_eq!(
            search_nodes(&directory.path, &query, 0)
                .expect("search")
                .matches
                .len(),
            1
        );

        let wrong_value = SearchQuery {
            property_values: vec![("marker".to_owned(), "other".to_owned())],
            ..SearchQuery::default()
        };
        assert_eq!(
            search_nodes(&directory.path, &wrong_value, 0)
                .expect("search")
                .matches,
            Vec::new()
        );
    }

    #[test]
    fn repeated_array_elements_can_satisfy_multiple_predicates_in_any_order() {
        let directory = TestDirectory::new("array-membership");
        let store = WritableRepository::open(&directory.path).unwrap();
        let mut writer = store.record_writer(store.writing_generation().unwrap());
        let a = writer.write_string("first").unwrap();
        let b = writer.write_string("last").unwrap();
        let node = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "tags".into(),
                    property_type: crate::content::PropertyType::String,
                    values: PropertyValuesToWrite::Multiple(vec![a, a, b]),
                }],
            )
            .unwrap();
        writer.finish().unwrap();
        assert!(store.compare_and_set_head(store.head(), node));
        store.close().unwrap();
        let mut query = SearchQuery {
            property_values: vec![
                ("tags".into(), "last".into()),
                ("tags".into(), "first".into()),
            ],
            ..SearchQuery::default()
        };
        assert_eq!(
            search_nodes(&directory.path, &query, 1)
                .unwrap()
                .matches
                .len(),
            1
        );
        query.property_values.push(("tags".into(), "absent".into()));
        assert_eq!(
            search_nodes(&directory.path, &query, 0).unwrap().matches,
            Vec::new()
        );
    }

    #[test]
    fn finds_nodes_by_child_presence() {
        let directory = TestDirectory::new("by-child");
        populate(&directory.path);
        let query = SearchQuery {
            has_children: vec!["marked".to_owned()],
            ..SearchQuery::default()
        };
        let outcome = search_nodes(&directory.path, &query, 0).expect("search");
        assert_eq!(
            outcome.matches.len(),
            1,
            "the content node has the marked child"
        );
    }

    #[test]
    fn the_limit_bounds_the_result_count() {
        let directory = TestDirectory::new("limit");
        populate(&directory.path);
        // Every node has nt:unstructured as its primary type, so all match.
        let query = SearchQuery {
            has_properties: vec!["jcr:primaryType".to_owned()],
            ..SearchQuery::default()
        };
        let limited = search_nodes(&directory.path, &query, 2).expect("search");
        assert_eq!(limited.matches.len(), 2, "the limit caps the results");
        let all = search_nodes(&directory.path, &query, 0).unwrap();
        assert_eq!(limited.matches, all.matches[..2]);
        assert_eq!(
            search_nodes(&directory.path, &query, 1).unwrap().matches,
            all.matches[..1]
        );
    }

    #[test]
    fn small_limits_bound_segment_work_before_the_visitor_runs() {
        use crate::store::{ArchiveSet, open_all_archives};
        use std::sync::atomic::AtomicBool;

        let directory = TestDirectory::new("limit-work");
        populate(&directory.path);
        let provider = ArchiveSet::new(open_all_archives(&directory.path).unwrap());
        let query = SearchQuery {
            has_properties: vec!["jcr:primaryType".into()],
            ..SearchQuery::default()
        };
        let scan = |segment, limit, cancelled| {
            super::search_one_segment(
                &provider,
                segment,
                &query,
                limit,
                &AtomicBool::new(cancelled),
            )
            .unwrap()
            .matches
        };
        let segment = provider
            .distinct_segment_identifiers()
            .find(|id| scan(*id, 0, false).len() > 1)
            .unwrap();
        assert_eq!(scan(segment, 1, false), scan(segment, 0, false)[..1]);
        assert_eq!(scan(segment, 0, true), Vec::new());
    }

    #[test]
    fn matches_are_emitted_in_the_same_order_on_every_run() {
        let directory = TestDirectory::new("stable-order");
        populate(&directory.path);
        let query = SearchQuery {
            has_properties: vec!["jcr:primaryType".to_owned()],
            ..SearchQuery::default()
        };
        let first = search_nodes(&directory.path, &query, 0).expect("first");
        let second = search_nodes(&directory.path, &query, 0).expect("second");
        assert_eq!(
            first.matches, second.matches,
            "windowed parallel search must visit in archive probe order"
        );
        assert_ne!(first.matches, Vec::new());
    }

    #[test]
    fn the_same_workers_visit_full_and_partial_windows_in_probe_order() {
        use crate::segment::parsed_segment::tests::data_segment_identifier;
        use std::collections::HashSet;
        use std::ops::ControlFlow;

        let mut visited = Vec::new();

        let mut workers = HashSet::new();
        visit_search_windows(
            (0..11).map(data_segment_identifier),
            3,
            |identifier| {
                (
                    identifier.most_significant_bits,
                    std::thread::current().id(),
                )
            },
            |(position, worker)| {
                visited.push(position);
                workers.insert(worker);
                Ok(ControlFlow::Continue(()))
            },
        )
        .expect("scan");
        assert_eq!(visited, (0..11).collect::<Vec<_>>());

        assert_eq!(workers.len(), 3);
    }

    #[test]
    fn a_visitor_break_stops_scheduling_at_the_current_window() {
        use crate::segment::parsed_segment::tests::data_segment_identifier;
        use std::ops::ControlFlow;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let searched = AtomicUsize::new(0);
        let mut visited = Vec::new();
        visit_search_windows(
            (0..20).map(data_segment_identifier),
            3,
            |identifier| {
                searched.fetch_add(1, Ordering::Relaxed);
                identifier.most_significant_bits
            },
            |position| {
                visited.push(position);
                if position == 3 {
                    return Ok(ControlFlow::Break(()));
                }
                Ok(ControlFlow::Continue(()))
            },
        )
        .expect("scan");
        assert_eq!(visited, [0, 1, 2, 3]);
        assert!((4..=6).contains(&searched.into_inner()));
    }

    #[test]
    fn a_worker_error_reaches_the_visitor_in_order_and_closes_the_pool() {
        use crate::segment::parsed_segment::tests::data_segment_identifier;
        use std::ops::ControlFlow;

        let broken = data_segment_identifier(4);
        let mut visited = Vec::new();
        let error = visit_search_windows(
            (0..10).map(data_segment_identifier),
            3,
            |identifier| {
                if identifier == broken {
                    Err(crate::Error::SegmentNotFound {
                        segment_identifier: broken,
                    })
                } else {
                    Ok(identifier.most_significant_bits)
                }
            },
            |identifier| {
                visited.push(identifier?);
                Ok(ControlFlow::Continue(()))
            },
        )
        .expect_err("the second window contains a failed worker result");
        assert!(
            matches!(error, crate::Error::SegmentNotFound { segment_identifier } if segment_identifier == broken)
        );
        assert_eq!(visited, [0, 1, 2, 3]);
    }

    fn populate_with_over_64mib_string(directory: &std::path::Path) {
        use crate::content::template::tests::{TemplateArity, template_record};
        use crate::content::value::{BLOCK_SIZE, MEDIUM_VALUE_LIMIT};
        use crate::segment::parsed_segment::tests::{
            data_segment_identifier, synthetic_data_segment,
        };
        use crate::writer::segment_builder::GarbageCollectionGeneration;
        use crate::writer::tar_writer::TarArchiveWriter;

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
        let repeated_ids = |record_number: u32, count: usize| -> Vec<u8> {
            let id = local_id(record_number);
            let mut bytes = Vec::with_capacity(count * id.len());
            for _ in 0..count {
                bytes.extend_from_slice(&id);
            }
            bytes
        };

        let segment = data_segment_identifier(1);
        let huge_len = 64 * 1024 * 1024u64 + BLOCK_SIZE;
        let top_entries = huge_len.div_ceil(BLOCK_SIZE).div_ceil(255) as usize;
        let mut huge_string_record = ((huge_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
            .to_be_bytes()
            .to_vec();
        huge_string_record.extend_from_slice(&local_id(11));

        let name_bucket = [local_id(1), local_id(2)].concat();
        let value_bucket = [local_id(3), local_id(12)].concat();
        let node_bytes = [local_id(30), local_id(20), local_id(14)].concat();

        let records = vec![
            (1, 4, small_string("marker")),
            (2, 4, small_string("huge")),
            (3, 4, small_string("target")),
            (4, 5, vec![b'a'; BLOCK_SIZE as usize]),
            (5, 4, small_string("nt:unstructured")),
            (6, 4, small_string("mix:referenceable")),
            (10, 2, repeated_ids(4, 255)),
            (11, 2, repeated_ids(10, top_entries)),
            (12, 4, huge_string_record),
            (13, 2, name_bucket),
            (14, 2, value_bucket),
            (
                20,
                6,
                template_record(Some(5), &[6], &TemplateArity::Zero, Some(13), &[1, 1]),
            ),
            (30, 7, node_bytes),
        ];

        std::fs::create_dir_all(directory).expect("create test directory");
        std::fs::write(directory.join("manifest"), b"store.version=2\n").expect("write manifest");
        let mut writer = TarArchiveWriter::new(directory, "data00000a.tar");
        writer
            .write_segment(
                segment,
                &synthetic_data_segment(&[], &records),
                GarbageCollectionGeneration {
                    generation: 1,
                    full_generation: 1,
                    is_compacted: true,
                },
                &[],
                &[],
            )
            .expect("write synthetic segment");
        assert!(writer.close().expect("close tar archive"));
    }

    #[test]
    fn search_nodes_handles_has_properties_and_values_alongside_over_64mib_string() {
        use crate::content::node::NodeState;
        use crate::store::{ArchiveSet, open_all_archives};

        let directory = TestDirectory::new("over-64mib");
        populate_with_over_64mib_string(&directory.path);

        let by_marker_presence = search_nodes(
            &directory.path,
            &SearchQuery {
                has_properties: vec!["marker".to_owned()],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("has_properties marker");
        assert_eq!(by_marker_presence.matches.len(), 1);
        assert_eq!(by_marker_presence.unreadable_nodes, 0);

        // Sanity-check that full property materialization on this node really fails.
        let archives = ArchiveSet::new(open_all_archives(&directory.path).expect("archives"));
        assert!(matches!(
            NodeState::new(&archives, by_marker_presence.matches[0].record).properties(),
            Err(crate::error::Error::InvalidFormat { .. })
        ));

        let by_huge_presence = search_nodes(
            &directory.path,
            &SearchQuery {
                has_properties: vec!["huge".to_owned()],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("has_properties huge");
        assert_eq!(by_huge_presence.matches.len(), 1);
        assert_eq!(by_huge_presence.unreadable_nodes, 0);

        let by_synthesized_presence = search_nodes(
            &directory.path,
            &SearchQuery {
                has_properties: vec!["jcr:primaryType".to_owned(), "jcr:mixinTypes".to_owned()],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("has_properties synthesized");
        assert_eq!(by_synthesized_presence.matches.len(), 1);
        assert_eq!(by_synthesized_presence.unreadable_nodes, 0);

        let by_missing_presence = search_nodes(
            &directory.path,
            &SearchQuery {
                has_properties: vec!["absent".to_owned()],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("has_properties absent");
        assert_eq!(by_missing_presence.matches, Vec::new());
        assert_eq!(by_missing_presence.unreadable_nodes, 0);

        let by_marker_value = search_nodes(
            &directory.path,
            &SearchQuery {
                property_values: vec![("marker".to_owned(), "target".to_owned())],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("property_values marker");
        assert_eq!(by_marker_value.matches.len(), 1);
        assert_eq!(by_marker_value.unreadable_nodes, 0);

        let by_primary_type_value = search_nodes(
            &directory.path,
            &SearchQuery {
                property_values: vec![("jcr:primaryType".to_owned(), "nt:unstructured".to_owned())],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("property_values jcr:primaryType");
        assert_eq!(by_primary_type_value.matches.len(), 1);
        assert_eq!(by_primary_type_value.unreadable_nodes, 0);

        let by_combined = search_nodes(
            &directory.path,
            &SearchQuery {
                has_properties: vec!["huge".to_owned(), "jcr:primaryType".to_owned()],
                property_values: vec![
                    ("marker".to_owned(), "target".to_owned()),
                    ("jcr:primaryType".to_owned(), "nt:unstructured".to_owned()),
                ],
                ..SearchQuery::default()
            },
            0,
        )
        .expect("combined query");
        assert_eq!(by_combined.matches.len(), 1);
        assert_eq!(by_combined.unreadable_nodes, 0);
    }

    #[cfg(unix)]
    #[test]
    fn search_nodes_rejects_symlinked_archive() {
        let directory = TestDirectory::new("search-symlink-archive");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let archive_path = directory.path.join("data00000a.tar");
        let displaced = directory.path.join("outside.tar");
        std::fs::rename(&archive_path, &displaced).expect("move archive outside");
        std::os::unix::fs::symlink(&displaced, &archive_path).expect("symlink archive");

        let error = search_nodes(&directory.path, &SearchQuery::default(), 0)
            .expect_err("search_nodes must reject symlinked archive");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }
}
