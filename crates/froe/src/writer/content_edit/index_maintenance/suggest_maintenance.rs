//! `:suggest-data` of a synchronous Lucene definition with `useInSuggest`,
//! as `DefaultIndexWriter.close` keeps it (oak-lucene 1.90.0).
//!
//! `shouldUpdateSuggestions(now)`: with the suggester enabled — a property
//! definition of some rule has `useInSuggest` — an update is due when
//! `:suggest-data` has no `lastUpdated`, or when `now` is after
//! `lastUpdated` plus `suggestUpdateFrequencyMinutes` (`suggestion/` or the
//! definition, 10 by default) and either the writer was opened this commit
//! or `:status/lastUpdated` is after the suggester's (or absent). An update
//! opens the writer if needed, builds the suggester from a near-real-time
//! reader ([`crate::index::lucene::incremental::suggester`]), records
//! `lastUpdated` = `now`, and counts as `indexUpdated`. A build whose
//! analysis throws a `RuntimeException` writes no file but still records
//! `lastUpdated`; a checked exception records nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::content::PropertyValue;
use crate::content::node::{NodeState, PropertyValues};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::AnalysisError;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::suggester::{
    Analyzed, SuggestBuild, SuggestPlaces, analyzed_text, build_suggester,
};
use crate::index::lucene::segment_reader::IndexFiles;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::record_writer::SegmentSink;

use super::lifecycle::Judgement;
use super::{Cycle, NewWriter};

/// `FulltextIndexConstants.SUGGEST_DATA_CHILD_NAME`.
pub(super) const SUGGEST_DATA: &str = crate::index::lucene::SUGGEST_DATA_CHILD_NAME;

/// `IndexDefinition.DEFAULT_SUGGESTER_UPDATE_FREQUENCY_MINUTES`.
const DEFAULT_FREQUENCY_MINUTES: i32 = 10;

/// `isSuggestEnabled`: a property definition of some rule, named or
/// patterned, with `useInSuggest`.
pub(super) fn suggest_enabled(rules: &IndexingRules) -> bool {
    rules.rules.iter().any(|rule| {
        rule.properties
            .values()
            .any(|definition| definition.use_in_suggest)
            || rule
                .patterns
                .iter()
                .any(|(_, definition)| definition.use_in_suggest)
    })
}

/// `evaluateSuggesterUpdateFrequencyMinutes`: `suggestion/` when that
/// child exists, the definition otherwise, read by
/// `ConfigUtil.getOptionalValue(node, name, int)` —
/// `Math.toIntExact(getValue(Type.LONG))`, so a `"5"` string is 5. What
/// that read throws (an overflowing long, a multi-valued or unparseable
/// value) `IndexDefinition`'s constructor has already raised when the
/// rules were read ([`crate::index::lucene::documents::definition_settings`]),
/// before any suggester is due.
fn frequency_minutes(effective: &NodeState<'_>, index_path: &str) -> EditResult<i64> {
    let node = effective.child_node("suggestion")?.unwrap_or(*effective);
    let reader = crate::index::lucene::documents::config_util::Reader::constructor(index_path);
    let minutes = reader
        .int(
            &node,
            "suggestUpdateFrequencyMinutes",
            DEFAULT_FREQUENCY_MINUTES,
        )
        .map_err(|error| super::providers::index_failure(index_path, &error))?;
    Ok(i64::from(minutes))
}

/// A `DATE` property in epoch milliseconds.
fn date_property(node: Option<NodeState<'_>>, name: &str) -> EditResult<Option<i64>> {
    let Some(node) = node else {
        return Ok(None);
    };
    Ok(match node.property(name)? {
        Some(property) => match property.values {
            PropertyValues::Single(PropertyValue::Date(text) | PropertyValue::String(text)) => {
                crate::java::parse_epoch_milliseconds(&text)
            }
            _ => None,
        },
        None => None,
    })
}

/// `shouldUpdateSuggestions(now)`.
pub(super) fn should_update(
    (definition_node, effective, index_path): (&NodeState<'_>, &NodeState<'_>, &str),
    now: i64,
    writer_opened: bool,
) -> EditResult<bool> {
    let suggest = definition_node.child_node(SUGGEST_DATA)?;
    let Some(last) = date_property(suggest, "lastUpdated")? else {
        return Ok(true);
    };
    let next =
        last.saturating_add(frequency_minutes(effective, index_path)?.saturating_mul(60_000));
    if now <= next {
        return Ok(false);
    }
    if writer_opened {
        return Ok(true);
    }
    // `isIndexUpdatedAfter`: true without a `:status/lastUpdated`.
    Ok(
        match date_property(definition_node.child_node(":status")?, "lastUpdated")? {
            Some(status) => status > last,
            None => true,
        },
    )
}

/// `close(now)`'s clock when the suggester is due this commit, the writer
/// opened (`writer_opened`) or not.
pub(super) fn due(
    cycle: &mut Cycle<'_, '_>,
    judgement: &Judgement<'_>,
    effective: &NodeState<'_>,
    rules: &IndexingRules,
    writer_opened: bool,
) -> EditResult<Option<String>> {
    if !suggest_enabled(rules) {
        return Ok(None);
    }
    let path = crate::writer::content_edit::model::ContentPath::parse(&judgement.index_path)
        .unwrap_or_else(|_| crate::writer::content_edit::model::ContentPath::root());
    let now = cycle.values.time(&path, ":suggest-data/lastUpdated");
    let millis = crate::java::parse_epoch_milliseconds(&now).unwrap_or(0);
    Ok(should_update(
        (&judgement.node, effective, &judgement.index_path),
        millis,
        writer_opened,
    )?
    .then_some(now))
}

/// [`build`] over the definition's current `:suggest-data`.
pub(super) fn build_from(
    provider: &dyn crate::content::provider::SegmentProvider,
    judgement: &Judgement<'_>,
    definition: &IndexDefinition,
    terms: Option<&[Vec<u8>]>,
    analyzer: &Analyzer,
    (scratch, timestamp): (&Path, i64),
) -> EditResult<SuggestUpdate> {
    let index_path = judgement.index_path.as_str();
    let previous = crate::index::lucene::directory::OakDirectory::open(
        provider,
        &judgement.node,
        definition,
        SUGGEST_DATA,
    )
    .map_err(|error| super::providers::index_failure(index_path, &error))?;
    let listing: Vec<String> = previous
        .as_ref()
        .map(|directory| directory.file_names().to_vec())
        .unwrap_or_default();
    let previous = super::fulltext_incremental::DataFiles {
        directory: previous,
    };
    build(&previous, &listing, terms, analyzer, scratch, timestamp)
        .map_err(|error| super::fulltext::sync_lucene_failure(index_path, error))
}

/// `updateSuggester` at `now`: [`build_from`] then [`write_update`].
pub(super) fn update<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    (definition, analyzer): (&IndexDefinition, &Analyzer),
    terms: Option<&[Vec<u8>]>,
    scratch: &Path,
    now: &str,
) -> EditResult<bool> {
    let provider = cycle.commit.provider;
    let path = suggest_path(judgement.index_path.as_str());
    let built = super::fulltext_incremental::with_clock_readings(
        cycle.values,
        (&path, SUGGEST_TIMESTAMP),
        |timestamps, attempt| {
            let scratch = scratch.join(attempt.to_string());
            build_from(
                provider,
                judgement,
                definition,
                terms,
                analyzer,
                (&scratch, timestamps[0]),
            )
        },
        SuggestUpdate::readings,
    )?;
    write_update(cycle, new_writer, judgement, definition, &built, now, false)
}

/// The `:suggest-data` descriptor's `timestamp` diagnostic, as generated
/// values name it.
const SUGGEST_TIMESTAMP: &str = ":suggest-data/timestamp";

/// The index at `index_path`, as generated values name it.
fn suggest_path(index_path: &str) -> ContentPath {
    ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root())
}

/// The suggester of a definition just rebuilt into `segment_directory`
/// (`files`), when the definition has one.
pub(super) fn for_rebuild(
    (rules, values): (&IndexingRules, &mut SessionValues),
    index_path: &str,
    policy: &crate::index::lucene::documents::binaries::BinaryTextPolicy,
    (segment_directory, files): (&Path, &[String]),
    scratch: &Path,
) -> EditResult<Option<SuggestUpdate>> {
    if !suggest_enabled(rules) {
        return Ok(None);
    }
    let maker = crate::index::lucene::documents::document_maker::DocumentMaker::new(
        index_path,
        rules,
        policy.clone(),
    );
    super::fulltext_incremental::with_clock_readings(
        values,
        (&suggest_path(index_path), SUGGEST_TIMESTAMP),
        |timestamps, attempt| {
            build_after_rebuild(
                segment_directory,
                files,
                maker.analyzer(),
                (&scratch.join(attempt.to_string()), timestamps[0]),
            )
            .map_err(|error| super::fulltext::sync_lucene_failure(index_path, error))
        },
        SuggestUpdate::readings,
    )
    .map(Some)
}

/// A suggester build's outcome, before it reaches the tree.
pub(super) enum SuggestUpdate {
    /// Nothing carries `:suggest`: the directory is left as it is.
    Untouched,
    /// The new directory's files and the deleted ones.
    Written {
        written: BTreeMap<String, PathBuf>,
        removed: BTreeSet<String>,
        close_order: Vec<String>,
    },
    /// `build` threw a `RuntimeException`, which `SuggestHelper` swallows.
    Swallowed,
    /// It threw a checked exception: `updateSuggester` records nothing.
    Failed,
}

impl SuggestUpdate {
    /// The clock readings the build recorded: the one of its new
    /// segment's descriptor, if it wrote one.
    fn readings(&self) -> Vec<usize> {
        match self {
            SuggestUpdate::Written { written, .. }
                if written.keys().any(|name| {
                    Path::new(name)
                        .extension()
                        .is_some_and(|extension| extension == "si")
                }) =>
            {
                vec![0]
            }
            _ => Vec::new(),
        }
    }
}

/// The checked exceptions an analyzer can throw (the rest are
/// `RuntimeException`s, which `SuggestHelper.updateSuggester` catches).
const CHECKED: &[&str] = &[
    "java.io.IOException",
    "java.io.FileNotFoundException",
    "java.io.EOFException",
    "java.nio.charset.CharacterCodingException",
    "java.nio.charset.MalformedInputException",
    "java.nio.charset.UnmappableCharacterException",
];

/// Builds the suggester over `terms` in `scratch`, from the suggest
/// directory `previous` holds.
///
/// # Errors
///
/// A previous directory that cannot be read, a failed write, or an
/// analyzer froe refuses by decision.
pub(super) fn build(
    previous: &dyn IndexFiles,
    listing: &[String],
    terms: Option<&[Vec<u8>]>,
    analyzer: &Analyzer,
    scratch: &Path,
    timestamp: i64,
) -> crate::Result<SuggestUpdate> {
    let Some(terms) = terms else {
        return Ok(SuggestUpdate::Untouched);
    };
    let runs = RunLocation::new(scratch.join("runs"), "suggester");
    std::fs::create_dir_all(scratch.join("runs"))?;
    let analyze = |text: &str| -> Analyzed { analyzed_text(&analyzer.tokens("text", text)) };
    let built = build_suggester(
        &SuggestPlaces {
            files: previous,
            listing,
            scratch: &scratch.join("suggest"),
            runs: &runs,
            budget: &SortBudget::of_bytes(super::fulltext::SORT_BUDGET_BYTES),
        },
        terms,
        &analyze,
        timestamp,
    )?;
    Ok(match built {
        SuggestBuild::Written {
            written,
            removed,
            close_order,
        } => SuggestUpdate::Written {
            written,
            removed,
            close_order,
        },
        SuggestBuild::Failed(failure) => match &failure.error {
            AnalysisError::Java(exception) if CHECKED.contains(&exception.class_name.as_str()) => {
                SuggestUpdate::Failed
            }
            AnalysisError::Java(_) => SuggestUpdate::Swallowed,
            AnalysisError::Unsupported(reason) => {
                return Err(crate::Error::IndexingStopped {
                    rule: Some(crate::index::lucene::analysis::custom::unsupported_rule(
                        reason,
                    )),
                    exception: None,
                    details: format!("building the suggester: {reason}"),
                });
            }
        },
    })
}

/// Writes `update` into `:suggest-data` with `lastUpdated = now`, and
/// returns whether the update counts as `indexUpdated`.
pub(super) fn write_update<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    definition: &IndexDefinition,
    update: &SuggestUpdate,
    now: &str,
    reindexed: bool,
) -> EditResult<bool> {
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    if reindexed {
        // `removeIndexState` took the previous suggester away.
        crate::writer::content_edit::tree::internal::remove_child_at(
            &mut cycle.tree,
            &judgement.segments,
            SUGGEST_DATA,
        )?;
    }
    match update {
        SuggestUpdate::Failed => return Ok(false),
        SuggestUpdate::Written {
            written,
            removed,
            close_order,
        } => {
            let existing = if reindexed {
                None
            } else {
                judgement.node.child_node(SUGGEST_DATA)?
            };
            let at = format!("{}/{SUGGEST_DATA}", judgement.index_path);
            let files = DirectoryFiles {
                written,
                removed,
                close_order,
                transient: &[],
            };
            let record = write_directory(
                cycle,
                new_writer,
                &at,
                existing.as_ref(),
                definition,
                &files,
            )?;
            cycle.tree.graft(&parent, SUGGEST_DATA, record)?;
        }
        SuggestUpdate::Untouched | SuggestUpdate::Swallowed => {}
    }
    let mut suggest = judgement.segments.clone();
    suggest.push(SUGGEST_DATA.to_owned());
    let names: Vec<&str> = suggest.iter().map(String::as_str).collect();
    let provider = cycle.tree.provider();
    if let Some(node) = cycle.tree.node_at_segments(&names, true)? {
        crate::writer::content_edit::tree::set_property(
            provider,
            node,
            "lastUpdated",
            Some(TypedProperty::single(TypedValue::Date(now.to_owned()))),
        )?;
    }
    Ok(true)
}

/// [`write_update`] after a reindex, at the commit's clock.
pub(super) fn write_reindexed<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    definition: &IndexDefinition,
    update: &SuggestUpdate,
) -> EditResult<bool> {
    let path = crate::writer::content_edit::model::ContentPath::parse(&judgement.index_path)
        .unwrap_or_else(|_| crate::writer::content_edit::model::ContentPath::root());
    let now = cycle.values.time(&path, ":suggest-data/lastUpdated");
    write_update(cycle, new_writer, judgement, definition, update, &now, true)
}

/// What a writer session left in a directory.
pub(super) struct DirectoryFiles<'files> {
    /// New files, by name, at their scratch paths.
    pub(super) written: &'files BTreeMap<String, PathBuf>,
    /// Files deleted.
    pub(super) removed: &'files BTreeSet<String>,
    /// The names of `written` in the order Lucene closed them.
    pub(super) close_order: &'files [String],
    /// Files Lucene wrote and deleted before the commit, with their
    /// lengths.
    pub(super) transient: &'files [(String, u64)],
}

/// An `OakDirectory` node at `at`: the files of `existing` neither
/// removed nor replaced kept as they were, each of `written` added —
/// through the batch's data store when it names one, as the Lucene
/// provider's `BlobStoreBlobFactory` writes them
/// (`index-lucene-storage.md` §4). The files the data store received go to
/// the report's binaries in the order Oak's copy-on-write directory
/// uploads them: Lucene's close order.
pub(super) fn write_directory<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    at: &str,
    existing: Option<&NodeState<'_>>,
    definition: &IndexDefinition,
    files: &DirectoryFiles<'_>,
) -> EditResult<crate::segment::record::RecordIdentifier> {
    let data_store = cycle.values.data_store().cloned();
    if !files.written.is_empty() {
        external_directory_guards(cycle, at, existing, data_store.as_ref(), files)?;
    }
    let mut writer = new_writer()?;
    let listing = if definition.lucene.save_directory_listing {
        DirectoryListing::Saved
    } else {
        DirectoryListing::Omitted
    };
    let order = listing_order(existing, definition, files)?;
    let mut directory = OakDirectoryWriter::new(&mut writer, definition.lucene.blob_size, listing)
        .with_data_store(data_store.as_ref())
        .with_listing_order(order);
    if let Some(existing) = existing {
        for (name, file) in existing.child_node_entries()? {
            if !files.removed.contains(&name) && !files.written.contains_key(&name) {
                directory.keep_file(&name, file.record_identifier());
            }
        }
    }
    // The definition's path, and the file's property below it — as the
    // generated values name `:data/timestamp`: a hidden node is no
    // content path.
    let (definition_path, directory_name) = at.rsplit_once('/').unwrap_or(("/", at));
    let path = ContentPath::parse(definition_path).unwrap_or_else(|_| ContentPath::root());
    for (name, file) in files.written {
        // `OakDirectory.createOutput` draws the key; the file's flush
        // stamps `System.currentTimeMillis()`, the commit's clock.
        let key = cycle
            .values
            .unique_key(&path, &format!("{directory_name}/{name}/uniqueKey"))?;
        let last_modified = cycle
            .values
            .epoch_time(&path, &format!("{directory_name}/{name}/jcr:lastModified"));
        directory.add_file_drawn(
            name,
            std::fs::File::open(file).map_err(crate::Error::from)?,
            key,
            last_modified,
        )?;
    }
    let mut blobs = directory.take_blobs();
    let record = directory.finish()?;
    writer.finish()?;
    let position = |name: &str| {
        files
            .close_order
            .iter()
            .position(|closed| closed == name)
            .unwrap_or(usize::MAX)
    };
    blobs.sort_by_key(|blob| position(&blob.name));
    for blob in blobs {
        cycle
            .report
            .blobs
            .push(crate::writer::content_edit::WrittenBinary {
                path: path.clone(),
                property: format!("{directory_name}/{}/jcr:data", blob.name),
                length: blob.length,
                crc32: blob.crc32,
                blob_identifier: Some(blob.identifier),
            });
    }
    Ok(record)
}

/// The `dirListing` Oak stores for the directory `existing` (none: one
/// `IndexUpdate` removed for a reindex, or never written) after `files`
/// (`crate::writer::index::lucene_directory::listing`): the stored listing
/// — or the child names, without one — reopened, the commit's files copied
/// in from `BufferedOakDirectory`'s buffer, the deleted ones removed.
fn listing_order(
    existing: Option<&NodeState<'_>>,
    definition: &IndexDefinition,
    files: &DirectoryFiles<'_>,
) -> EditResult<Vec<String>> {
    use crate::writer::index::lucene_directory::listing::{buffered_order, updated_order};
    let previous = match existing {
        None => Vec::new(),
        Some(node) => {
            let stored = if definition.lucene.save_directory_listing {
                node.property(crate::index::lucene::directory::DIRECTORY_LISTING_PROPERTY)?
            } else {
                None
            };
            match stored {
                Some(property) => crate::index::lucene::directory::listing_names(&property),
                None => node
                    .child_node_entries()?
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
            }
        }
    };
    Ok(updated_order(
        &previous,
        &buffered_order(files.close_order),
        files.removed,
    ))
}

/// The rule for an index file Oak's copy-on-write directory may or may not
/// upload.
pub(super) const TRANSIENT_UPLOAD_RULE: &str = "R-lucene-transient-upload";

/// The rule for a store whose deleted-blob collector was flagged.
pub(super) const ACTIVE_DELETION_RULE: &str = "R-lucene-active-deletion";

/// What froe cannot write as Oak would when the files go to a blob store:
///
/// * the store keeps binaries in a blob store the batch does not name
///   (`R-external-blob-store`): Oak writes the files there;
/// * a file Lucene wrote and deleted before the commit — a flushed
///   segment's per-format files, a segment merged away — that
///   `DataStoreBlobStore` would keep as a record: `CopyOnWriteDirectory`
///   uploads a closed file on its copier thread and skips it only if
///   Lucene deleted it first, so whether the store gains the record and
///   the tracker its line is thread scheduling (`R-lucene-transient-upload`);
///   one within the minimum record length leaves no trace either way;
/// * a Lucene `:data` file marked `unsafeForActiveDeletion`: the marking
///   says the running JVM's deleted-blob collector was flagged — an `MBean`
///   operation, held in memory — and while the flag is up `OakDirectory`
///   marks every new file too. Whether it still is cannot be read from the
///   store (`R-lucene-active-deletion`).
fn external_directory_guards(
    cycle: &Cycle<'_, '_>,
    at: &str,
    existing: Option<&NodeState<'_>>,
    data_store: Option<&crate::writer::content_edit::DataStore>,
    files: &DirectoryFiles<'_>,
) -> EditResult<()> {
    use crate::writer::content_edit::problem::EditError;
    if cycle.values.external_blob_store_unnamed() {
        return Err(EditError::rule(
            "R-external-blob-store",
            at,
            "the store keeps binaries in an external blob store, where Oak's Lucene provider \
             writes every index file; froe writes there only to a data store the batch names",
        ));
    }
    let Some(data_store) = data_store else {
        return Ok(());
    };
    // `OakIndexFile`: the content and its sixteen key bytes.
    if let Some((name, length)) = files
        .transient
        .iter()
        .find(|(_, length)| length + 16 > data_store.min_record_length())
    {
        return Err(EditError::rule(
            TRANSIENT_UPLOAD_RULE,
            at,
            format!(
                "Lucene writes {name} ({length} bytes) and deletes it before the commit; \
                 CopyOnWriteDirectory uploads it to the data store, leaving a record and a \
                 blob-id tracker line, only if its copier thread reaches it first — thread \
                 scheduling froe cannot know"
            ),
        ));
    }
    if let Some(marked) = active_deletion_marking(cycle, at, existing)? {
        return Err(EditError::rule(ACTIVE_DELETION_RULE, at, marked));
    }
    Ok(())
}

/// The first Lucene `:data` file — of the directory being written, then of
/// every index path `ActiveDeletedBlobCollectorMBeanImpl` marks — that
/// carries `unsafeForActiveDeletion = true`.
///
/// `markCurrentIndexFilesUnsafeForActiveDeletion` walks
/// `IndexPathService.getIndexPaths()` ([`crate::index::definition::index_paths`]:
/// every `oak:QueryIndexDefinition` the node-type index lists, or the
/// root's when it does not declare the type) and marks each child of
/// `:data` of those whose `type` is `lucene`. Where the path service
/// throws (the node-type index unusable), the marking throws after the
/// flag was raised and leaves no trace, so whether it is up cannot be read
/// from the store at all: that is refused too.
fn active_deletion_marking(
    cycle: &Cycle<'_, '_>,
    at: &str,
    existing: Option<&NodeState<'_>>,
) -> EditResult<Option<String>> {
    let marked = |directory: &NodeState<'_>, path: &str| -> EditResult<Option<String>> {
        for (name, file) in directory.child_node_entries()? {
            let flagged = file
                .property(UNSAFE_FOR_ACTIVE_DELETION)?
                .is_some_and(|property| {
                    matches!(
                        property.values,
                        PropertyValues::Single(PropertyValue::Boolean(true))
                    )
                });
            if flagged {
                return Ok(Some(format!("{path}/{name}")));
            }
        }
        Ok(None)
    };
    if let Some(existing) = existing
        && let Some(found) = marked(existing, at)?
    {
        return Ok(Some(marked_text(&found)));
    }
    let root = &cycle.commit.before_root;
    let paths = match crate::index::definition::index_paths(root) {
        Ok(paths) => paths,
        Err(
            error @ (crate::index::IndexError::NodeTypeIndexUnusable { .. }
            | crate::index::IndexError::NodeTypeIndexHasNoData { .. }),
        ) => {
            return Ok(Some(format!(
                "{error}: Oak's index path service throws there, so the deleted-blob \
                 collector's MBean marks no file when it raises its flag, and whether the \
                 running JVM holds that flag — which marks every file Oak writes — cannot be \
                 read from the store"
            )));
        }
        Err(error) => {
            return Err(crate::writer::content_edit::problem::EditError::from(
                crate::writer::index::property_collector::index_error_to_store_error(error),
            ));
        }
    };
    for path in paths {
        let mut node = Some(*root);
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            node = match node {
                Some(parent) => parent.child_node(segment)?,
                None => None,
            };
        }
        let Some(definition) = node else {
            continue;
        };
        let lucene = definition.property("type")?.is_some_and(|property| {
            matches!(&property.values, PropertyValues::Single(value) if value.as_text().as_deref() == Some("lucene"))
        });
        if !lucene {
            continue;
        }
        if let Some(data) = definition.child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)?
            && let Some(found) = marked(&data, &format!("{path}/:data"))?
        {
            return Ok(Some(marked_text(&found)));
        }
    }
    Ok(None)
}

/// The refusal's details for a marked file.
fn marked_text(file: &str) -> String {
    format!(
        "{file} is marked unsafeForActiveDeletion: the deployment's deleted-blob collector \
         was flagged (ActiveDeletedBlobCollectorMBean), and whether the running JVM still \
         holds the flag — which marks every file Oak writes — is not in the store"
    )
}

/// `OakDirectory.PROP_UNSAFE_FOR_ACTIVE_DELETION`.
const UNSAFE_FOR_ACTIVE_DELETION: &str = "unsafeForActiveDeletion";

/// [`build`] over the index a rebuild just wrote to `segment_directory`,
/// into a suggest directory the reindex emptied: the near-real-time
/// reader sees its segment unless every document of it is deleted.
///
/// # Errors
///
/// As [`build`], and an index that cannot be read back.
pub(super) fn build_after_rebuild(
    segment_directory: &Path,
    listing: &[String],
    analyzer: &Analyzer,
    (scratch, timestamp): (&Path, i64),
) -> crate::Result<SuggestUpdate> {
    let files = DiskFiles {
        directory: segment_directory,
    };
    let segments: Vec<_> = crate::index::lucene::incremental::latest_commit(&files, listing)?
        .map(|commit| commit.segments)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.deletion_count < entry.info.document_count)
        .collect();
    let terms = crate::index::lucene::incremental::suggester::suggest_terms(&files, &segments)?;
    let empty = DiskFiles {
        directory: &scratch.join("no-previous"),
    };
    build(&empty, &[], terms.as_deref(), analyzer, scratch, timestamp)
}

/// Files on disk, as a directory a rebuild just wrote.
pub(super) struct DiskFiles<'a> {
    pub(super) directory: &'a Path,
}

impl IndexFiles for DiskFiles<'_> {
    fn read_file(&self, name: &str) -> crate::Result<Vec<u8>> {
        Ok(std::fs::read(self.directory.join(name))?)
    }
}

#[cfg(test)]
mod tests {
    use super::frequency_minutes;
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::fixture::{self, Node};

    /// `frequency_minutes` of `definition`, or the failure's text.
    fn minutes_of(definition: &Node) -> Result<i64, String> {
        let mut writer = fixture::writer();
        let head = fixture::write(&mut writer, definition);
        let store = writer.finish().unwrap();
        frequency_minutes(&NodeState::new(&store, head), "/oak:index/x")
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_frequency_is_read_as_config_util_reads_an_int() {
        // `getOptionalValue(node, name, int)` is
        // `Math.toIntExact(getValue(Type.LONG))`: a STRING "5" converts,
        // a DOUBLE is cast.
        let text = Node::default().string("suggestUpdateFrequencyMinutes", "5");
        assert_eq!(minutes_of(&text), Ok(5));
        let long = Node::default().prop("suggestUpdateFrequencyMinutes", PropertyType::Long, "7");
        assert_eq!(minutes_of(&long), Ok(7));
        let double =
            Node::default().prop("suggestUpdateFrequencyMinutes", PropertyType::Double, "3.9");
        assert_eq!(minutes_of(&double), Ok(3));
        assert_eq!(minutes_of(&Node::default()), Ok(10));
        // `suggestion/` decides once it exists, even without the setting.
        let shadowed = long.clone().child("suggestion", Node::default());
        assert_eq!(minutes_of(&shadowed), Ok(10));
        let nested = Node::default().child(
            "suggestion",
            Node::default().string("suggestUpdateFrequencyMinutes", "2"),
        );
        assert_eq!(minutes_of(&nested), Ok(2));
    }

    #[test]
    fn the_frequency_fails_where_math_to_int_exact_and_get_value_throw() {
        let overflow = Node::default().prop(
            "suggestUpdateFrequencyMinutes",
            PropertyType::Long,
            "4294967296",
        );
        let error = minutes_of(&overflow).unwrap_err();
        assert!(error.contains("ArithmeticException"), "{error}");
        assert!(error.contains("integer overflow"), "{error}");
        let multiple = Node::default().multiple(
            "suggestUpdateFrequencyMinutes",
            PropertyType::Long,
            &["1", "2"],
        );
        let error = minutes_of(&multiple).unwrap_err();
        assert!(error.contains("IllegalStateException"), "{error}");
        let text = Node::default().string("suggestUpdateFrequencyMinutes", "soon");
        let error = minutes_of(&text).unwrap_err();
        assert!(error.contains("NumberFormatException"), "{error}");
    }
}
