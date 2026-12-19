//! What an import would do, worked out without the lock.
//!
//! Every refusal below lands here or in `prepare`'s replan, which is to say
//! **before the first `:data` record is appended**. A refused import leaves
//! a store byte-identical to the one it found.

use std::path::{Path, PathBuf};

use crate::content::node::NodeState;
use crate::error::{Error, Result};
use crate::index::definitions_json_reader::MAXIMUM_DEFINITIONS_FILE_BYTES;
use crate::index::lanes::AsyncLanes;
use crate::index::lucene::check::LocalIndexDirectory;
use crate::index::lucene::layout::{
    INDEX_DETAILS_FILE_NAME, INDEXER_INFO_FILE_NAME, IndexDetails, IndexerInfo,
    MAXIMUM_METADATA_FILE_BYTES,
};
use crate::index::{IndexDefinition, IndexType};
use crate::segment::record::RecordIdentifier;
use crate::store::Repository;

/// The definitions file an import reads beside the index directories.
pub const INDEX_DEFINITIONS_FILE_NAME: &str = "index-definitions.json";

/// What to import, and from where.
///
/// Private fields with `new` and `with_*` setters, as `CompactionOptions`
/// has, so a downstream crate builds one the same way.
#[derive(Clone, Debug)]
pub struct LuceneImportOptions {
    input: PathBuf,
    indexes: Vec<String>,
    data_store: Option<crate::writer::content_edit::DataStoreOptions>,
}

impl LuceneImportOptions {
    /// Imports every definition the directory holds.
    #[must_use]
    pub fn new(input: PathBuf) -> Self {
        Self {
            input,
            indexes: Vec::new(),
            data_store: None,
        }
    }

    /// The `FileDataStore` every imported file goes to, as
    /// `LuceneIndexImporter` writes them with a blob store bound
    /// (`BlobStoreBlobFactory`): `froe index import --data-store`. Required
    /// in a store whose archives reference an external blob store.
    #[must_use]
    pub fn with_data_store(
        mut self,
        data_store: crate::writer::content_edit::DataStoreOptions,
    ) -> Self {
        self.data_store = Some(data_store);
        self
    }

    /// The data store named, when one is.
    #[must_use]
    pub fn data_store(&self) -> Option<&crate::writer::content_edit::DataStoreOptions> {
        self.data_store.as_ref()
    }

    /// Restricts the import to these definition paths.
    #[must_use]
    pub fn with_indexes(mut self, indexes: impl IntoIterator<Item = String>) -> Self {
        self.indexes = indexes.into_iter().collect();
        self
    }

    /// The directory to import from — oak-run's `index-dumps`.
    #[must_use]
    pub fn input(&self) -> &Path {
        &self.input
    }

    /// The definition paths requested, empty for all of them.
    #[must_use]
    pub fn indexes(&self) -> &[String] {
        &self.indexes
    }
}

/// One definition the import will write.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PlannedImport {
    /// The definition's path in the store.
    pub path: String,
    /// The local directory its files come from.
    pub directory: PathBuf,
    /// Each hidden child to write, and the local directory holding it.
    pub mappings: Vec<(String, PathBuf)>,
    /// Mappings named in `index-details.txt` that will be skipped, with the
    /// reason. `:suggest-data` is the expected one.
    pub skipped_mappings: Vec<(String, String)>,
    /// How many files will be copied.
    pub file_count: usize,
    /// Their total size.
    pub byte_count: u64,
    /// The `reindexCount` the import will store: the file's plus one.
    pub reindex_count: u64,
}

/// What an import would do.
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct LuceneImportPlan {
    /// A lockless preview can succeed even when this host cannot apply it.
    pub apply_warning: Option<String>,
    /// The canonicalized store directory.
    pub directory: PathBuf,
    /// The directory imported from.
    pub input: PathBuf,
    /// The checkpoint `indexer-info.properties` names.
    pub checkpoint: String,
    /// One entry per definition to import, in path order.
    pub imports: Vec<PlannedImport>,
    /// Definitions the file carries that have no index directory, which the
    /// import ignores as oak-run's importer ignores them.
    pub definitions_without_directories: Vec<String>,
}

impl LuceneImportPlan {
    /// Whether the plan would write anything.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.imports.is_empty()
    }

    /// Every file the run will copy.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.imports.iter().map(|import| import.file_count).sum()
    }
}

/// The `:suggest-data` mapping's skip reason.
///
/// A recorded departure from oak-run's Lucene importer, which copies it.
/// Safe because Oak's own Lucene writer rebuilds the suggestions whenever
/// their `lastUpdated` is missing.
pub const SUGGEST_SKIP_REASON: &str = "froe never imports suggester data; Oak's own writer rebuilds it when its \
     lastUpdated is missing";

/// Reads the input directory and works out what an import would do.
pub fn plan_lucene_import(
    directory: &Path,
    options: &LuceneImportOptions,
) -> Result<LuceneImportPlan> {
    let directory = crate::writer::maintenance::canonical_repository_directory(directory)?;
    let repository = Repository::open_regular_head(&directory)?;
    let data_store =
        crate::writer::index::lucene_data_store::open(&repository, options.data_store())?;
    let mut plan = build_plan(&directory, &repository, options, data_store.as_ref())?;
    plan.apply_warning = crate::writer::maintenance::apply_warning(&repository);
    drop(repository);
    Ok(plan)
}

/// The plan, against an already open repository.
pub(crate) fn build_plan(
    directory: &Path,
    repository: &Repository,
    options: &LuceneImportOptions,
    data_store: Option<&crate::writer::content_edit::DataStore>,
) -> Result<LuceneImportPlan> {
    crate::writer::store_writer::WritableRepository::require_current_head(repository)?;
    // `LuceneIndexImporter` writes a plain `OakDirectory` with no deletion
    // callback: no copier and no active-deletion marking to check.
    crate::writer::index::lucene_data_store::refuse_without_data_store(
        repository,
        data_store,
        "importing Lucene index files",
    )?;
    let input = options.input();
    let info = read_indexer_info(input)?;
    let local = read_local_directories(input)?;
    let definitions_file = read_definitions_file(input)?;

    let content_root = repository.content_root()?;
    let lanes = AsyncLanes::read(&content_root).map_err(index_error)?;
    let checkpoint_root = resolve_checkpoint_root(repository, &info.checkpoint)?;

    let mut imports = Vec::new();
    let mut refusals: Vec<String> = Vec::new();
    for (index_path, local_directory) in &local {
        if !options.indexes().is_empty()
            && !options.indexes().iter().any(|wanted| wanted == index_path)
        {
            continue;
        }
        match plan_one(
            repository,
            &content_root,
            &lanes,
            checkpoint_root,
            &info.checkpoint,
            index_path,
            local_directory,
            &definitions_file,
        ) {
            Ok(import) => imports.push(import),
            Err(refusal) => refusals.push(refusal.to_string()),
        }
    }

    if !refusals.is_empty() {
        // Every failing definition is named, not just the first: an
        // operator fixing a directory needs the whole list, and a second
        // run to discover the second problem is a second AEM outage.
        return Err(Error::InvalidFormat {
            details: format!(
                "{} of the {} definitions in {} cannot be imported:\n  {}",
                refusals.len(),
                local.len(),
                input.display(),
                refusals.join("\n  ")
            ),
        });
    }

    for wanted in options.indexes() {
        if !imports.iter().any(|import| &import.path == wanted) {
            return Err(Error::InvalidFormat {
                details: format!("{wanted} has no index directory in {}", input.display()),
            });
        }
    }

    let definitions_without_directories = definitions_file
        .definitions
        .keys()
        .filter(|path| !local.iter().any(|(index_path, _)| &index_path == path))
        .cloned()
        .collect();

    imports.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(LuceneImportPlan {
        apply_warning: None,
        directory: directory.to_owned(),
        input: input.to_owned(),
        checkpoint: info.checkpoint,
        imports,
        definitions_without_directories,
    })
}

/// One definition's plan, or the reason it cannot be imported.
#[allow(
    clippy::too_many_arguments,
    reason = "every argument is a distinct fact the rule needs; bundling them would hide \
              which check reads which"
)]
fn plan_one(
    repository: &Repository,
    content_root: &NodeState<'_>,
    lanes: &AsyncLanes,
    checkpoint_root: RecordIdentifier,
    checkpoint: &str,
    index_path: &str,
    local_directory: &Path,
    definitions_file: &crate::index::definitions_json_reader::ParsedDefinitions,
) -> Result<PlannedImport> {
    let _ = content_root;
    let Some(node) = repository.node_at_path(index_path)? else {
        return Err(Error::InvalidFormat {
            details: format!(
                "{index_path} names no node in the store; adding a definition is oak-run's \
                 job, not an import's"
            ),
        });
    };
    let definition = IndexDefinition::read(&node, index_path).map_err(index_error)?;
    if definition.index_type != Some(IndexType::Lucene) {
        return Err(Error::InvalidFormat {
            details: format!("{index_path} is not a lucene definition"),
        });
    }

    // Asynchronous, and not hybrid. oak-run's own importer never completes
    // the synchronous case — its catch-up step skips the `sync` lane and
    // leaves the definition on `async = temp-sync` — so there is no Oak
    // behaviour to match and no oracle to prove against.
    let Some(lane) = definition.lane.clone() else {
        return Err(Error::InvalidFormat {
            details: format!(
                "{index_path} is synchronous, and oak-run's own importer never completes \
                 that case; there is no Oak behaviour for froe to match"
            ),
        });
    };
    if definition.indexing_mode.synchronous_synonym {
        return Err(Error::InvalidFormat {
            details: format!(
                "{index_path} is hybrid — it lists sync beside lane {lane} — and Oak keeps \
                 its synchronous property index in the hidden :property-index child, which \
                 froe does not build"
            ),
        });
    }

    // The state rule, per definition.
    let lane_checkpoint = lanes
        .lane(&lane)
        .and_then(|state| state.checkpoint.clone())
        .ok_or_else(|| Error::InvalidFormat {
            details: format!("{index_path} indexes on lane {lane}, which has no state on /:async"),
        })?;
    let lane_root = resolve_checkpoint_root(repository, &lane_checkpoint)?;
    if lane_root != checkpoint_root {
        return Err(Error::InvalidFormat {
            details: format!(
                "{index_path} was built at checkpoint {checkpoint} (root {checkpoint_root}), \
                 but lane {lane} resumes from {lane_checkpoint} (root {lane_root}); rebuild \
                 at the lane's own checkpoint"
            ),
        });
    }

    // Definition drift, against the file's copy. The file's definition is
    // materialized into memory so both sides are node states, and the
    // comparison runs here — before the first record is appended to the
    // store — so a drifting file leaves the store byte-identical.
    let Some(parsed) = definitions_file.definitions.get(index_path) else {
        return Err(Error::InvalidFormat {
            details: format!(
                "{index_path} has an index directory but no entry in \
                 {INDEX_DEFINITIONS_FILE_NAME}; oak-run's importer requires the file to \
                 describe every directory"
            ),
        });
    };
    let materialized = crate::writer::index::lucene_import::materialize::materialize(parsed)?;
    let verdict = super::drift::compare(&materialized.node(), &node).map_err(index_error)?;
    if !verdict.is_clean() {
        return Err(index_error(super::drift::refusal(index_path, &verdict)));
    }

    let Mappings {
        written: mappings,
        skipped,
        file_count,
        byte_count,
    } = read_mappings(index_path, local_directory)?;

    // The directory has to be a coherent Lucene index before a byte of it
    // is copied. This is the only semantic claim froe can make about
    // content it did not compute, and making it here — rather than after
    // the copy — is what keeps a refused import byte-identical to the store
    // it found.
    for (jcr_name, source) in &mappings {
        refuse_an_incoherent_directory(index_path, jcr_name, source)?;
    }

    // The file's `reindexCount` plus one, which is what the importer's data
    // step produces after Oak's own updater installed the file's value.
    let reindex_count = next_reindex_count(definitions_file, index_path)?;

    Ok(PlannedImport {
        path: index_path.to_owned(),
        directory: local_directory.to_owned(),
        mappings,
        skipped_mappings: skipped,
        file_count,
        byte_count,
        reindex_count,
    })
}

/// Computes `reindexCount + 1` from `definitions_file`, refusing overflow.
fn next_reindex_count(
    definitions_file: &crate::index::definitions_json_reader::ParsedDefinitions,
    index_path: &str,
) -> Result<u64> {
    let file_count_property = definitions_file
        .definitions
        .get(index_path)
        .and_then(|parsed| parsed.properties.get("reindexCount"))
        .and_then(|property| property.values.first())
        .and_then(|text| text.parse::<u64>().ok())
        .unwrap_or(0);
    file_count_property
        .checked_add(1)
        .ok_or_else(|| Error::InvalidFormat {
            details: format!(
                "{index_path}'s reindexCount ({file_count_property}) overflows u64 when incremented"
            ),
        })
}

/// Refuses a local directory that is not a coherent set of Lucene files.
///
/// An unregistered codec is deliberately **not** a refusal: the files are
/// coherent and it is Oak that will refuse them at open, which
/// [`LuceneStructuralReport::is_coherent`] already says. What is refused is
/// a directory with no commit file, a file a segment names that is not
/// there, a file no segment names, or a file whose header or table of
/// contents does not read — every one of which would install an index Oak
/// cannot open.
fn refuse_an_incoherent_directory(index_path: &str, jcr_name: &str, source: &Path) -> Result<()> {
    let report =
        crate::index::lucene::check::check_structure(&LocalIndexDirectory::new(source.to_owned()))
            .map_err(index_error)?;
    if report.is_coherent() {
        return Ok(());
    }
    let reason = if let Some((file, details)) = report.unreadable_files.first() {
        format!("{file} does not read: {details}")
    } else if let Some(missing) = report.missing_files.first() {
        format!("the commit names {missing}, which the directory does not hold")
    } else if let Some(extra) = report.unreferenced_files.first() {
        format!("{extra} is in the directory and no segment names it")
    } else {
        "it holds no commit file".to_owned()
    };
    Err(Error::InvalidFormat {
        details: format!(
            "{index_path}'s {jcr_name} in {} is not a coherent Lucene index: {reason}; \
             froe refuses it before copying a byte",
            source.display()
        ),
    })
}

/// What the directory mappings resolve to.
struct Mappings {
    written: Vec<(String, PathBuf)>,
    skipped: Vec<(String, String)>,
    file_count: usize,
    byte_count: u64,
}

/// Walks one definition's `index-details.txt` mappings.
fn read_mappings(index_path: &str, local_directory: &Path) -> Result<Mappings> {
    let details = read_index_details(local_directory)?;
    let mut resolved = Mappings {
        written: Vec::new(),
        skipped: Vec::new(),
        file_count: 0,
        byte_count: 0,
    };
    for (filesystem_name, jcr_name) in &details.directory_mappings {
        crate::index::lucene::layout::validate_directory_mapping_name(filesystem_name)?;
        let source = local_directory.join(filesystem_name);
        if crate::index::lucene::is_suggest_directory_name(jcr_name) {
            resolved
                .skipped
                .push((jcr_name.clone(), SUGGEST_SKIP_REASON.to_owned()));
            continue;
        }
        if !crate::index::lucene::is_index_directory_name(jcr_name) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{index_path}'s {INDEX_DETAILS_FILE_NAME} maps {filesystem_name} to \
                     {jcr_name}, which is neither an index nor a suggester directory"
                ),
            });
        }
        let source_metadata = std::fs::symlink_metadata(&source)?;
        if !source_metadata.file_type().is_dir() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{index_path}'s {INDEX_DETAILS_FILE_NAME} maps {filesystem_name} to {}, \
                     which is not a regular directory",
                    source.display()
                ),
            });
        }
        for entry in std::fs::read_dir(&source)? {
            let entry = entry?;
            let metadata = std::fs::symlink_metadata(entry.path())?;
            if metadata.file_type().is_file() {
                resolved.file_count += 1;
                resolved.byte_count += metadata.len();
            }
        }
        resolved.written.push((jcr_name.clone(), source));
    }
    Ok(resolved)
}

/// Reads a regular file without following symlinks, bounding the read to `limit + 1` bytes.
fn read_bounded_utf8_file(path: &Path, limit: usize) -> Result<String> {
    use std::io::Read as _;

    let file = crate::index::lucene::check::open_regular_file_no_follow(path)?;
    let mut bytes = Vec::new();
    let max_read = (limit as u64).saturating_add(1);
    file.take(max_read).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(Error::InvalidFormat {
            details: format!("{} exceeds the {limit}-byte size limit", path.display()),
        });
    }
    String::from_utf8(bytes).map_err(|error| Error::InvalidFormat {
        details: format!("{} is not valid UTF-8: {error}", path.display()),
    })
}

/// `indexer-info.properties`, refused when absent.
fn read_indexer_info(input: &Path) -> Result<IndexerInfo> {
    let path = input.join(INDEXER_INFO_FILE_NAME);
    let content = read_bounded_utf8_file(&path, MAXIMUM_METADATA_FILE_BYTES).map_err(|error| {
        match error {
            Error::InvalidFormat { .. } => error,
            other => Error::InvalidFormat {
                details: format!(
                    "{} could not be read ({other}); an import needs the checkpoint the index was \
                     built at, and a dump writes none when it could not name one",
                    path.display()
                ),
            },
        }
    })?;
    IndexerInfo::parse(&content)
}

/// One local index directory's `index-details.txt`.
fn read_index_details(local: &Path) -> Result<IndexDetails> {
    let path = local.join(INDEX_DETAILS_FILE_NAME);
    let content = read_bounded_utf8_file(&path, MAXIMUM_METADATA_FILE_BYTES)?;
    IndexDetails::parse(&content)
}

/// Every local directory, by the index path its details name.
fn read_local_directories(input: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(input)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        if !std::fs::symlink_metadata(path.join(INDEX_DETAILS_FILE_NAME))
            .is_ok_and(|metadata| metadata.file_type().is_file())
        {
            continue;
        }
        let details = read_index_details(&path)?;
        if details.index_path.is_empty() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{}/{INDEX_DETAILS_FILE_NAME} names no indexPath",
                    path.display()
                ),
            });
        }
        found.push((details.index_path, path));
    }
    found.sort();
    Ok(found)
}

/// The definitions file, parsed.
fn read_definitions_file(
    input: &Path,
) -> Result<crate::index::definitions_json_reader::ParsedDefinitions> {
    let path = input.join(INDEX_DEFINITIONS_FILE_NAME);
    let content = read_bounded_utf8_file(&path, MAXIMUM_DEFINITIONS_FILE_BYTES).map_err(
        |error| match error {
            Error::InvalidFormat { .. } => error,
            other => Error::InvalidFormat {
                details: format!(
                    "{} could not be read ({other}); oak-run's importer requires it and froe reads \
                     it back to check the definition has not drifted",
                    path.display()
                ),
            },
        },
    )?;
    crate::index::definitions_json_reader::parse(&content).map_err(index_error)
}

/// A checkpoint's `root` record, refused when the checkpoint is gone.
///
/// Checkpoints hang off the **super-root**, not the content root, which is
/// what `Repository::checkpoints` reads. A lookup under the content root
/// would find nothing in every real store and call every checkpoint
/// dangling.
fn resolve_checkpoint_root(repository: &Repository, checkpoint: &str) -> Result<RecordIdentifier> {
    let root = repository
        .checkpoints()?
        .into_iter()
        .find(|(name, _)| name == checkpoint)
        .map(|(_, node)| node.child_node("root"))
        .transpose()?
        .flatten()
        .ok_or_else(|| Error::InvalidFormat {
            details: format!("checkpoint {checkpoint} does not resolve in this store"),
        })?;
    Ok(root.record_identifier())
}

/// An index-layer failure, as a store error.
fn index_error(error: crate::index::IndexError) -> Error {
    match error {
        crate::index::IndexError::Record(source) => source,
        other => Error::InvalidFormat {
            details: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        INDEX_DETAILS_FILE_NAME, INDEXER_INFO_FILE_NAME, MAXIMUM_METADATA_FILE_BYTES,
        next_reindex_count, read_index_details, read_indexer_info, read_mappings,
    };

    #[test]
    fn reindex_count_overflow_is_refused_as_invalid_format() {
        let json = format!(
            r#"{{ "/oak:index/lucene": {{ "reindexCount": {} }} }}"#,
            u64::MAX
        );
        let parsed = crate::index::definitions_json_reader::parse(&json).expect("parse json");
        let error = next_reindex_count(&parsed, "/oak:index/lucene")
            .expect_err("u64::MAX reindexCount must refuse overflow");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. })
                && error.to_string().contains("overflows u64"),
            "{error}"
        );
    }

    #[test]
    fn oversized_metadata_files_are_refused_without_full_read() {
        let root =
            std::env::temp_dir().join(format!("froe-import-plan-oversized-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create root");

        let oversized = vec![b'x'; MAXIMUM_METADATA_FILE_BYTES + 1];
        std::fs::write(root.join(INDEXER_INFO_FILE_NAME), &oversized).expect("write info");
        std::fs::write(root.join(INDEX_DETAILS_FILE_NAME), &oversized).expect("write details");

        let info_err = read_indexer_info(&root).expect_err("oversized indexer-info must fail");
        assert!(
            matches!(info_err, crate::error::Error::InvalidFormat { .. })
                && info_err.to_string().contains("size limit"),
            "{info_err}"
        );

        let details_err = read_index_details(&root).expect_err("oversized index-details must fail");
        assert!(
            matches!(details_err, crate::error::Error::InvalidFormat { .. })
                && details_err.to_string().contains("size limit"),
            "{details_err}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_mappings_rejects_traversal_and_absolute_directory_names() {
        let root =
            std::env::temp_dir().join(format!("froe-import-plan-traversal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("idx");
        std::fs::create_dir_all(&local).expect("create local dir");

        for entry in [
            "dir.../escape=\\:data\n",
            "dir./etc/passwd=\\:data\n",
            "dir...=\\:data\n",
        ] {
            std::fs::write(local.join(INDEX_DETAILS_FILE_NAME), entry).expect("write details");
            let error = read_mappings("/oak:index/lucene", &local)
                .err()
                .expect(entry);
            assert!(
                error.to_string().contains("invalid directory mapping name"),
                "unexpected error for {entry:?}: {error}"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn read_mappings_ignores_symlinked_files_and_refuses_symlinked_directory() {
        let root =
            std::env::temp_dir().join(format!("froe-import-plan-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("idx");
        let data = local.join("data");
        std::fs::create_dir_all(&data).expect("create data dir");
        let outside = root.join("outside.txt");
        std::fs::write(&outside, b"outside-secret").expect("write outside");
        std::os::unix::fs::symlink(&outside, data.join("_0.cfs")).expect("symlink file");
        std::fs::write(
            local.join(INDEX_DETAILS_FILE_NAME),
            "metaFormatVersion=1\nindexPath=/oak\\:index/lucene\ndir.data=\\:data\n",
        )
        .expect("write details");

        let mappings = read_mappings("/oak:index/lucene", &local).expect("read_mappings");
        assert_eq!(mappings.file_count, 0);
        assert_eq!(mappings.byte_count, 0);

        let outside_dir = root.join("outside_dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");
        std::fs::remove_dir_all(&data).expect("remove data dir");
        std::os::unix::fs::symlink(&outside_dir, &data).expect("symlink dir");
        let error = read_mappings("/oak:index/lucene", &local)
            .err()
            .expect("symlinked mapped dir must be refused");
        assert!(
            error.to_string().contains("not a regular directory"),
            "{error}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn plan_lucene_import_rejects_symlinked_archive_and_journal() {
        use super::{LuceneImportOptions, plan_lucene_import};
        use crate::writer::store_writer::WritableRepository;

        let root = std::env::temp_dir().join(format!(
            "froe-import-plan-store-symlink-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store");
        let outside = root.join("outside");
        let input = root.join("input");
        std::fs::create_dir_all(&store).expect("create store");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::create_dir_all(&input).expect("create input");
        WritableRepository::open(&store)
            .expect("bootstrap")
            .close()
            .expect("close");

        let external_tar = outside.join("data00000a.tar");
        std::fs::copy(store.join("data00000a.tar"), &external_tar).expect("copy tar");
        std::fs::remove_file(store.join("data00000a.tar")).expect("remove tar");
        std::os::unix::fs::symlink(&external_tar, store.join("data00000a.tar"))
            .expect("symlink tar");

        let error = plan_lucene_import(&store, &LuceneImportOptions::new(input.clone()))
            .expect_err("plan_lucene_import must reject symlinked data*.tar");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );

        std::fs::remove_file(store.join("data00000a.tar")).expect("remove symlink");
        std::fs::copy(&external_tar, store.join("data00000a.tar")).expect("restore tar");
        let external_journal = outside.join("journal.log");
        std::fs::copy(store.join("journal.log"), &external_journal).expect("copy journal");
        std::fs::remove_file(store.join("journal.log")).expect("remove journal");
        std::os::unix::fs::symlink(&external_journal, store.join("journal.log"))
            .expect("symlink journal");

        let error = plan_lucene_import(&store, &LuceneImportOptions::new(input))
            .expect_err("plan_lucene_import must reject symlinked journal.log");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
