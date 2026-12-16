//! Binary text, and the marker froe writes in its place.
//!
//! `docs/analysis/lucene-oak-documents.md` §6. Oak runs Tika over a binary
//! property's content and adds the extracted text as a **stored**
//! `:fulltext` value — or `fullnode:<include path>` for a `relativeNode`
//! aggregate — with a `TextExtractionError` marker from its exception
//! branches.
//!
//! # Where the text comes from
//!
//! With [`OakExtraction`] — the synchronous content-edit path, and plan
//! 0010's reindex under `--binary-text oak` — froe runs Oak's own
//! extraction (`extraction.rs`): the image's Tika parsers over the
//! content, with `maxExtractLength`, the extracted-text cache and the
//! `TextExtractionError` branches, and in reindex mode the pre-extracted
//! text first, as Oak's `ExtractedTextCache` consults it first.
//!
//! Without it, froe extracts nothing, in order:
//!
//! 1. **Nothing at all without `jcr:mimeType`** on the node holding the
//!    binary. That is the gate Oak's own extraction applies first, so a
//!    node whose binary has no declared type contributes no text either
//!    way.
//! 2. **The pre-extracted text** Oak's own store holds, when the blob has
//!    an external identity and the operator points froe at that store.
//! 3. **The fallback**: `TextExtractionError`, or nothing.
//!
//! An **inline** segment blob can never be pre-extracted: the store is
//! keyed by the blob's content identity, which an inlined value does not
//! have.

use std::collections::BTreeMap;
use std::fs::{File, FileType};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::content::BinaryValue;
use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::index::lucene::documents::extraction::{
    BinaryGate, BlobSource, ExtractionRefusal, ExtractionRuntime, PropertyExtraction,
};
use crate::index::lucene::documents::image_tika::{ImageTika, PropertyPlan};

/// How the extraction reads a binary: `Blob.length()` and its stream.
pub trait BlobReader {
    /// The binary's length.
    ///
    /// # Errors
    ///
    /// Why froe cannot know it.
    fn length(
        &self,
        provider: &dyn crate::SegmentProvider,
        value: &BinaryValue,
    ) -> Result<u64, ExtractionRefusal>;

    /// The binary's content.
    ///
    /// # Errors
    ///
    /// Why froe cannot read it.
    fn content(
        &self,
        provider: &dyn crate::SegmentProvider,
        value: &BinaryValue,
    ) -> Result<Vec<u8>, ExtractionRefusal>;
}

/// Reads an external blob's content by its id.
pub type ExternalReader = dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync;

/// The blobs of a segment store, and of a `FileDataStore` directory when
/// one is named: what `SegmentBlob` and `DataStoreBlobStore` read.
#[derive(Clone, Default)]
pub struct StoreBlobs {
    /// Reads an external blob's content by its id, when froe can.
    external: Option<Arc<ExternalReader>>,
}

impl StoreBlobs {
    /// Blobs whose external ones are read by `read`.
    #[must_use]
    pub fn with_external(read: Arc<ExternalReader>) -> Self {
        Self {
            external: Some(read),
        }
    }

    fn external(&self, identifier: &str) -> Result<Vec<u8>, ExtractionRefusal> {
        let unreadable = |reason: String| ExtractionRefusal {
            rule: "R-external-blob-store",
            reason: format!(
                "Oak reads the external binary {identifier} from its blob store, which froe \
                 cannot read: {reason}"
            ),
        };
        match &self.external {
            Some(read) => read(identifier).map_err(unreadable),
            None => Err(unreadable("no data store is named".to_owned())),
        }
    }
}

impl std::fmt::Debug for StoreBlobs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StoreBlobs")
            .field("external", &self.external.is_some())
            .finish()
    }
}

impl BlobReader for StoreBlobs {
    fn length(
        &self,
        _provider: &dyn crate::SegmentProvider,
        value: &BinaryValue,
    ) -> Result<u64, ExtractionRefusal> {
        match value {
            BinaryValue::Inline { length, .. } => Ok(*length),
            BinaryValue::External { blob_identifier } => blob_identifier
                .rsplit_once('#')
                .and_then(|(_, length)| length.parse().ok())
                .map_or_else(
                    || {
                        self.external(blob_identifier)
                            .map(|content| content.len() as u64)
                    },
                    Ok,
                ),
        }
    }

    fn content(
        &self,
        provider: &dyn crate::SegmentProvider,
        value: &BinaryValue,
    ) -> Result<Vec<u8>, ExtractionRefusal> {
        match value {
            BinaryValue::Inline {
                record_identifier, ..
            } => crate::content::value::read_binary_content(provider, *record_identifier).map_err(
                |error| ExtractionRefusal {
                    rule: "R-store",
                    reason: format!("reading the binary {record_identifier}: {error}"),
                },
            ),
            BinaryValue::External { blob_identifier } => self.external(blob_identifier),
        }
    }
}

/// Oak's own extraction, as [`super::extraction`] reproduces it: the
/// definition's settings, the batch's shared runtime and the store's
/// blobs.
#[derive(Clone)]
pub struct OakExtraction {
    /// The definition's side; `None` until [`BinaryTextPolicy::for_definition`]
    /// reads it.
    pub image: Option<ImageTika>,
    /// What every definition of the batch shares.
    pub runtime: Arc<ExtractionRuntime>,
    /// The store's blobs.
    pub reader: Arc<dyn BlobReader + Send + Sync>,
    /// Whether the extractor runs in reindex mode, which consults the
    /// pre-extracted text store first.
    pub reindex: bool,
}

impl std::fmt::Debug for OakExtraction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OakExtraction")
            .field("image", &self.image)
            .field("reindex", &self.reindex)
            .finish_non_exhaustive()
    }
}

impl PartialEq for OakExtraction {
    fn eq(&self, other: &Self) -> bool {
        self.image == other.image
            && Arc::ptr_eq(&self.runtime, &other.runtime)
            && self.reindex == other.reindex
    }
}

impl Eq for OakExtraction {}

/// The marker Oak's own extraction writes when Tika threw, and what froe
/// writes in place of an extraction it did not perform.
pub const TEXT_EXTRACTION_ERROR: &str = "TextExtractionError";

/// How many leading characters of a blob identifier name the directory
/// levels of Oak's pre-extracted text store: `stripLength` in
/// `DataStoreTextWriter`, whose store lays a blob out as
/// `<first two>/<next two>/<next two>/<the whole identifier>`.
const STRIP_LENGTH: usize = 6;

/// What froe writes for a binary it did not extract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryTextFallback {
    /// Oak's own `TextExtractionError` marker, which keeps the field
    /// present and makes the absence of text visible to a query.
    Marker,
    /// Nothing: the binary contributes no field.
    Skip,
}

/// Where a binary's text comes from, taken by the document maker at
/// construction the way Oak's own maker takes its extractor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinaryTextPolicy {
    fallback: BinaryTextFallback,
    pre_extracted_text_directory: Option<PathBuf>,
    /// What Oak's own extraction yields for particular values, decided
    /// before the rebuild ([`super::image_tika`]).
    /// Keyed by the value's debug form, which names its record or blob.
    known: BTreeMap<String, Option<String>>,
    /// Oak's own extraction, which answers ahead of the fallback.
    extraction: Option<OakExtraction>,
}

impl BinaryTextPolicy {
    /// A policy with no pre-extracted store.
    #[must_use]
    pub const fn new(fallback: BinaryTextFallback) -> Self {
        Self {
            fallback,
            pre_extracted_text_directory: None,
            known: BTreeMap::new(),
            extraction: None,
        }
    }

    /// The same, extracting every binary as Oak does.
    #[must_use]
    pub fn with_extraction(mut self, extraction: OakExtraction) -> Self {
        self.extraction = Some(extraction);
        self
    }

    /// The same, Oak's extraction reading external binaries from
    /// `data_store`, as `DataStoreBlobStore` does.
    #[must_use]
    pub(crate) fn reading_external_from(
        mut self,
        data_store: &crate::writer::content_edit::DataStore,
    ) -> Self {
        if let Some(extraction) = &mut self.extraction {
            let data_store = data_store.clone();
            let read = move |identifier: &str| {
                crate::writer::content_edit::external_content(Some(&data_store), identifier)
                    .map_err(|problem| format!("{problem:?}"))
            };
            extraction.reader = Arc::new(StoreBlobs::with_external(Arc::new(read)));
        }
        self
    }

    /// The same, with Oak's extraction configured for the definition at
    /// `definition_path` — a policy built for every definition of a run
    /// before any was read.
    ///
    /// # Errors
    ///
    /// Propagates the definition's reads.
    pub fn for_definition(
        &self,
        definition: &crate::content::node::NodeState<'_>,
        definition_path: &str,
    ) -> crate::index::IndexResult<Self> {
        let mut policy = self.clone();
        if let Some(extraction) = &mut policy.extraction {
            extraction.image = Some(ImageTika::for_definition(definition, definition_path)?);
        }
        Ok(policy)
    }

    /// Whether Oak's extraction is reproduced.
    #[must_use]
    pub const fn extracts(&self) -> bool {
        self.extraction.is_some()
    }

    /// The text of each value of the binary `property`, gated by `gate` —
    /// `newBinary`'s list, as UTF-16 units.
    ///
    /// # Errors
    ///
    /// [`ExtractionRefusal`] where Oak's extraction depends on what froe
    /// cannot know, the definition has its own Tika configuration, or a
    /// pre-extracted record cannot be read.
    pub fn property_texts(
        &self,
        provider: &dyn crate::SegmentProvider,
        property_name: &str,
        values: &PropertyValues,
        gate: &BinaryGate,
    ) -> Result<Vec<Vec<u16>>, ExtractionRefusal> {
        let binaries: Vec<&BinaryValue> = match values {
            PropertyValues::Single(value) => vec![value],
            PropertyValues::Multiple(values) => values.iter().collect(),
        }
        .into_iter()
        .filter_map(|value| match value {
            PropertyValue::Binary(binary) => Some(binary),
            _ => None,
        })
        .collect();
        let Some(extraction) = &self.extraction else {
            let mut texts = Vec::new();
            for binary in binaries {
                if let Some(text) = self.try_text_of(binary, gate.declares_mime_type)? {
                    texts.push(text.encode_utf16().collect());
                }
            }
            return Ok(texts);
        };
        let Some(image) = &extraction.image else {
            return Err(ExtractionRefusal {
                rule: "R-tika-config",
                reason: "the definition's Tika settings were not read".to_owned(),
            });
        };
        let plan = image.plan(
            gate.mime_type.as_deref(),
            gate.encoding.as_deref(),
            property_name,
        );
        let (media_type, canonical, encoding, write_limit) = match plan {
            PropertyPlan::Nothing => return Ok(Vec::new()),
            PropertyPlan::Refused(reason) => {
                return Err(ExtractionRefusal {
                    rule: "R-tika-config",
                    reason,
                });
            }
            PropertyPlan::Parse {
                media_type,
                canonical,
                encoding,
                write_limit,
            } => (media_type, canonical, encoding, write_limit),
        };
        let mut sources = Vec::with_capacity(binaries.len());
        let mut readers: Vec<Box<super::extraction::ContentReader<'_>>> = Vec::new();
        for binary in &binaries {
            let binary: &BinaryValue = binary;
            readers.push(Box::new(move || {
                extraction.reader.content(provider, binary)
            }));
        }
        for (binary, read) in binaries.iter().zip(&readers) {
            sources.push(BlobSource {
                value: binary,
                length: extraction.reader.length(provider, binary)?,
                content: read.as_ref(),
            });
        }
        let pre_extracted = |value: &BinaryValue| match value {
            BinaryValue::External { blob_identifier } if extraction.reindex => self
                .pre_extracted_text(blob_identifier)
                .map(|text| text.map(|text| text.encode_utf16().collect())),
            _ => Ok(None),
        };
        extraction.runtime.extract_property_checked(
            &PropertyExtraction {
                media_type: &media_type,
                canonical: &canonical,
                encoding: encoding.as_deref(),
                write_limit,
            },
            &sources,
            pre_extracted,
        )
    }

    /// The same, answering `text` for `value` — `None` for no field —
    /// ahead of the pre-extracted store and the fallback.
    #[must_use]
    pub fn with_known_text(mut self, value: &BinaryValue, text: Option<String>) -> Self {
        self.known.insert(format!("{value:?}"), text);
        self
    }

    /// The same, reading Oak's own pre-extracted text store first.
    #[must_use]
    pub fn with_pre_extracted_text_directory(mut self, directory: PathBuf) -> Self {
        self.pre_extracted_text_directory = Some(directory);
        self
    }

    /// What the fallback is.
    #[must_use]
    pub const fn fallback(&self) -> BinaryTextFallback {
        self.fallback
    }

    /// The pre-extracted store, when one was given.
    #[must_use]
    pub fn pre_extracted_text_directory(&self) -> Option<&Path> {
        self.pre_extracted_text_directory.as_deref()
    }

    /// The text for one binary value, or `None` when it contributes
    /// nothing.
    ///
    /// `has_mime_type` is whether the node holding the property declares
    /// `jcr:mimeType`, which is the gate Oak applies before anything else.
    /// Use [`Self::try_text_of`] to report errors instead of falling back
    /// when the pre-extracted store cannot be read.
    #[must_use]
    pub fn text_of(&self, value: &BinaryValue, has_mime_type: bool) -> Option<String> {
        self.try_text_of(value, has_mime_type)
            .unwrap_or_else(|_| self.fallback_text())
    }

    /// The text for one binary value, distinguishing an absent
    /// pre-extracted record from one that cannot be read.
    ///
    /// # Errors
    ///
    /// A configured store or record cannot be read as expected.
    pub fn try_text_of(
        &self,
        value: &BinaryValue,
        has_mime_type: bool,
    ) -> Result<Option<String>, ExtractionRefusal> {
        if !has_mime_type {
            return Ok(None);
        }
        if let Some(text) = self.known.get(&format!("{value:?}")) {
            return Ok(text.clone());
        }
        if let BinaryValue::External { blob_identifier } = value
            && let Some(text) = self.pre_extracted_text(blob_identifier)?
        {
            return Ok(Some(text));
        }
        Ok(self.fallback_text())
    }

    fn fallback_text(&self) -> Option<String> {
        match self.fallback {
            BinaryTextFallback::Marker => Some(TEXT_EXTRACTION_ERROR.to_owned()),
            BinaryTextFallback::Skip => None,
        }
    }

    /// Reads one blob's text out of Oak's own pre-extracted store.
    fn pre_extracted_text(
        &self,
        blob_identifier: &str,
    ) -> Result<Option<String>, ExtractionRefusal> {
        let Some(directory) = self.pre_extracted_text_directory.as_deref() else {
            return Ok(None);
        };
        // The identity is the part before the first `#`, which Oak appends
        // the length to.
        let identity = blob_identifier
            .split_once('#')
            .map_or(blob_identifier, |(identity, _)| identity);
        if !is_valid_blob_identity(identity) {
            return Ok(None);
        }
        read_pre_extracted_text(directory, identity)
    }
}

fn read_pre_extracted_text(
    directory: &Path,
    identity: &str,
) -> Result<Option<String>, ExtractionRefusal> {
    // The operator may name a symlink to the store itself.
    let metadata = std::fs::metadata(directory)
        .map_err(|error| pre_extracted_refusal(directory, identity, error))?;
    if !metadata.is_dir() {
        return Err(pre_extracted_refusal(
            directory,
            identity,
            "expected a directory",
        ));
    }

    let mut path = directory.to_path_buf();
    for level in 0..STRIP_LENGTH / 2 {
        path.push(&identity[level * 2..level * 2 + 2]);
        match pre_extracted_entry_type(&path, identity)? {
            None => return Ok(None),
            Some(kind) if kind.is_dir() => {}
            Some(_) => {
                return Err(pre_extracted_refusal(
                    &path,
                    identity,
                    "expected a directory without symlinks",
                ));
            }
        }
    }
    path.push(identity);
    match pre_extracted_entry_type(&path, identity)? {
        None => return Ok(None),
        Some(kind) if kind.is_file() => {}
        Some(_) => {
            return Err(pre_extracted_refusal(
                &path,
                identity,
                "expected a regular file without symlinks",
            ));
        }
    }
    let mut file =
        open_nofollow(&path).map_err(|error| pre_extracted_refusal(&path, identity, error))?;
    let metadata = file
        .metadata()
        .map_err(|error| pre_extracted_refusal(&path, identity, error))?;
    if !metadata.is_file() {
        return Err(pre_extracted_refusal(
            &path,
            identity,
            "expected a regular file",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|error| pre_extracted_refusal(&path, identity, error))?;
    Ok(Some(text))
}

fn pre_extracted_entry_type(
    path: &Path,
    identity: &str,
) -> Result<Option<FileType>, ExtractionRefusal> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(pre_extracted_refusal(path, identity, error)),
    }
}

fn pre_extracted_refusal(
    path: &Path,
    identity: &str,
    error: impl std::fmt::Display,
) -> ExtractionRefusal {
    ExtractionRefusal {
        rule: "R-pre-extracted-text",
        reason: format!(
            "cannot read pre-extracted text for blob {identity} at {}: {error}",
            path.display(),
        ),
    }
}

fn is_valid_blob_identity(identity: &str) -> bool {
    let bytes = identity.as_bytes();
    bytes.len() > STRIP_LENGTH
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && bytes[..STRIP_LENGTH]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|segment| segment != b"..")
}

fn open_nofollow(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{BinaryTextFallback, BinaryTextPolicy, TEXT_EXTRACTION_ERROR};
    use crate::content::BinaryValue;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("froe_binaries_test_{}_{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_known_text_answers_ahead_of_the_fallback() {
        let known = BinaryValue::External {
            blob_identifier: "known#3".to_owned(),
        };
        let other = BinaryValue::External {
            blob_identifier: "other#3".to_owned(),
        };
        let policy =
            BinaryTextPolicy::new(BinaryTextFallback::Marker).with_known_text(&known, None);
        assert_eq!(policy.text_of(&known, true), None);
        assert_eq!(
            policy.text_of(&other, true),
            Some(TEXT_EXTRACTION_ERROR.to_owned())
        );
        assert_eq!(policy.text_of(&known, false), None);
    }

    #[test]
    fn pre_extracted_text_reads_valid_ascii_identifier() {
        let root = TestDir::new("valid");
        let dir = root.0.join("ab/cd/ef");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("abcdef123"), "extracted text").unwrap();

        let policy = BinaryTextPolicy::new(BinaryTextFallback::Skip)
            .with_pre_extracted_text_directory(root.0.clone());
        let value = BinaryValue::External {
            blob_identifier: "abcdef123#14".to_owned(),
        };
        assert_eq!(
            policy.try_text_of(&value, true).unwrap(),
            Some("extracted text".to_owned())
        );
    }

    #[test]
    fn missing_pre_extracted_record_uses_the_fallback() {
        let root = TestDir::new("missing");
        let value = BinaryValue::External {
            blob_identifier: "abcdef123#14".to_owned(),
        };
        let policy = BinaryTextPolicy::new(BinaryTextFallback::Marker)
            .with_pre_extracted_text_directory(root.0.clone());

        assert_eq!(
            policy.try_text_of(&value, true).unwrap().as_deref(),
            Some(TEXT_EXTRACTION_ERROR)
        );
        let dir = root.0.join("ab/cd/ef");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            policy.try_text_of(&value, true).unwrap().as_deref(),
            Some(TEXT_EXTRACTION_ERROR)
        );
    }

    #[test]
    fn a_directory_at_a_records_path_is_refused() {
        let root = TestDir::new("wrong-type");
        let record = root.0.join("ab/cd/ef/abcdef123");
        std::fs::create_dir_all(&record).unwrap();
        let policy = BinaryTextPolicy::new(BinaryTextFallback::Skip)
            .with_pre_extracted_text_directory(root.0.clone());

        let failure = policy.pre_extracted_text("abcdef123#14").unwrap_err();
        assert_eq!(failure.rule, "R-pre-extracted-text");
        assert!(
            failure.reason.contains("expected a regular file"),
            "{failure:?}"
        );
        assert!(
            failure.reason.contains(&record.display().to_string()),
            "{failure:?}"
        );
    }

    #[test]
    fn pre_extracted_text_rejects_multibyte_utf8_ids_without_panicking() {
        let root = TestDir::new("utf8");
        let policy = BinaryTextPolicy::new(BinaryTextFallback::Skip)
            .with_pre_extracted_text_directory(root.0.clone());
        for bad in ["éabcde#1", "aébcde#1", "éééé#1"] {
            assert_eq!(policy.pre_extracted_text(bad).unwrap(), None, "{bad}");
        }
    }

    #[test]
    fn pre_extracted_text_rejects_absolute_paths_and_dot_dot_traversal() {
        let root = TestDir::new("traversal");
        let store = root.0.join("store");
        let escaped_dir = root.0.join("ab/cd");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(&escaped_dir).unwrap();
        std::fs::write(escaped_dir.join("..abcdef"), "secret").unwrap();
        std::fs::write(root.0.join("secret"), "secret").unwrap();

        let policy = BinaryTextPolicy::new(BinaryTextFallback::Skip)
            .with_pre_extracted_text_directory(store);
        for bad in [
            "/etc/passwd#1",
            "../../secret#1",
            "..#1",
            ".#1",
            "..abcdef#1",
            "ab..cdef#1",
            "abcd..ef#1",
            "abc\\defg#1",
        ] {
            assert_eq!(policy.pre_extracted_text(bad).unwrap(), None, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn pre_extracted_text_refuses_symlinks_on_dirs_and_files() {
        let root = TestDir::new("symlinks");
        let store = root.0.join("store");
        let outside = root.0.join("outside");
        std::fs::create_dir_all(store.join("ab/cd/ef")).unwrap();
        std::fs::create_dir_all(outside.join("ij/kl")).unwrap();
        let outside_file = outside.join("secret.txt");
        std::fs::write(&outside_file, "secret").unwrap();
        std::fs::write(outside.join("ij/kl/ghijklm1"), "secret").unwrap();

        // Target file is a symlink.
        std::os::unix::fs::symlink(&outside_file, store.join("ab/cd/ef/abcdefg1")).unwrap();
        // Intermediate level-0 directory is a symlink.
        std::os::unix::fs::symlink(&outside, store.join("gh")).unwrap();
        // Intermediate level-2 directory is a symlink.
        std::fs::create_dir_all(store.join("kl/mn")).unwrap();
        std::fs::create_dir_all(outside.join("op")).unwrap();
        std::fs::write(outside.join("op/klmnopq1"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("op"), store.join("kl/mn/op")).unwrap();

        let policy = BinaryTextPolicy::new(BinaryTextFallback::Skip)
            .with_pre_extracted_text_directory(store);
        for identifier in ["abcdefg1#6", "ghijklm1#6", "klmnopq1#6"] {
            let failure = policy.pre_extracted_text(identifier).unwrap_err();
            assert_eq!(failure.rule, "R-pre-extracted-text");
            assert!(failure.reason.contains("symlinks"), "{failure:?}");
        }
    }
}
