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
const DEFAULT_FREQUENCY_MINUTES: i64 = 10;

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
/// child exists, the definition otherwise; a `LONG` read as Java's `int`.
fn frequency_minutes(effective: &NodeState<'_>) -> EditResult<i64> {
    let node = effective.child_node("suggestion")?.unwrap_or(*effective);
    Ok(match node.property("suggestUpdateFrequencyMinutes")? {
        Some(property) => match property.values {
            PropertyValues::Single(PropertyValue::Long(minutes)) => i64::from(minutes as i32),
            _ => DEFAULT_FREQUENCY_MINUTES,
        },
        None => DEFAULT_FREQUENCY_MINUTES,
    })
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
    definition_node: &NodeState<'_>,
    effective: &NodeState<'_>,
    now: i64,
    writer_opened: bool,
) -> EditResult<bool> {
    let suggest = definition_node.child_node(SUGGEST_DATA)?;
    let Some(last) = date_property(suggest, "lastUpdated")? else {
        return Ok(true);
    };
    let next = last.saturating_add(frequency_minutes(effective)?.saturating_mul(60_000));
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
    Ok(should_update(&judgement.node, effective, millis, writer_opened)?.then_some(now))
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
        SuggestBuild::Written { written, removed } => SuggestUpdate::Written { written, removed },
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
        SuggestUpdate::Written { written, removed } => {
            let existing = if reindexed {
                None
            } else {
                judgement.node.child_node(SUGGEST_DATA)?
            };
            let record = write_directory(
                new_writer,
                (&mut *cycle.values, &judgement.index_path, SUGGEST_DATA),
                existing.as_ref(),
                definition,
                written,
                removed,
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

/// An `OakDirectory` node: the files of `existing` neither removed nor
/// replaced kept as they were, each of `written` added — its `uniqueKey`
/// and `jcr:lastModified` drawn from `values` for the definition at
/// `index_path`, as `<directory>/<file>/uniqueKey` and
/// `<directory>/<file>/jcr:lastModified`.
pub(super) fn write_directory<Sink: SegmentSink>(
    new_writer: &mut NewWriter<'_, Sink>,
    (values, index_path, directory_name): (&mut SessionValues, &str, &str),
    existing: Option<&NodeState<'_>>,
    definition: &IndexDefinition,
    written: &BTreeMap<String, PathBuf>,
    removed: &BTreeSet<String>,
) -> EditResult<crate::segment::record::RecordIdentifier> {
    let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
    let mut writer = new_writer()?;
    let listing = if definition.lucene.save_directory_listing {
        DirectoryListing::Saved
    } else {
        DirectoryListing::Omitted
    };
    let mut directory = OakDirectoryWriter::new(&mut writer, definition.lucene.blob_size, listing);
    if let Some(existing) = existing {
        for (name, file) in existing.child_node_entries()? {
            if !removed.contains(&name) && !written.contains_key(&name) {
                directory.keep_file(&name, file.record_identifier());
            }
        }
    }
    for (name, file) in written {
        // `OakDirectory.createOutput` draws the key; the file's flush
        // stamps `System.currentTimeMillis()`, the commit's clock.
        let key = values.unique_key(&path, &format!("{directory_name}/{name}/uniqueKey"))?;
        let last_modified =
            values.epoch_time(&path, &format!("{directory_name}/{name}/jcr:lastModified"));
        directory.add_file_drawn(
            name,
            std::fs::File::open(file).map_err(crate::Error::from)?,
            key,
            last_modified,
        )?;
    }
    let record = directory.finish()?;
    writer.finish()?;
    Ok(record)
}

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
