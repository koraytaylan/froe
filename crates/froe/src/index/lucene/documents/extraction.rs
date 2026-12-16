//! Oak's text extraction for a binary property, as the pinned image runs
//! it: `FulltextBinaryTextExtractor.newBinary` and the
//! `ExtractedTextCache` every Lucene editor of the repository shares.
//!
//! `oak-search` 1.90.0, read from its sources:
//!
//! * `newBinary` takes the gating node's `jcr:mimeType` (`getString`, so a
//!   single `STRING`), maps it through the definition's `tika/mimeTypes`,
//!   and extracts nothing unless `MediaType.parse` of it is one of the
//!   parser's supported types and not one the Tika configuration hands to
//!   `EmptyParser` ([`super::image_tika`]). It then creates **one**
//!   `Metadata` for all of the property's values — `Content-Type` the
//!   mapped type, `Content-Encoding` the node's `jcr:encoding` when the
//!   property is `jcr:data` — and parses each value in order, so a value
//!   sees what the earlier values' parses left there.
//! * `parseStringValue` asks the cache first. A blob's key is its content
//!   identity, `SegmentBlob.getContentIdentity()`: the blob id of a binary
//!   kept in a data store (or an in-memory `0x` id), and nothing for a
//!   binary inlined in the segment store, which is therefore never cached.
//!   A cached value skips the parse and leaves the metadata untouched.
//! * `parseStringValue0` parses into a `WriteOutContentHandler` limited to
//!   `maxExtractLength` and indexes its text, cut at the limit, or
//!   `TextExtractionError` from any other exception; either result is
//!   cached. A blob of more than 16 KiB (`oak.search.smallBinary`) is
//!   parsed on the cache's executor with a 60 s timeout; a timeout indexes
//!   and caches `TextExtractionError` and records the blob in the timeout
//!   map the cache consults after a miss.
//!
//! # What froe reproduces, and what it assumes
//!
//! * The parse itself: `crate::tika_text` for `text/plain`, `text/csv` and
//!   `text/tsv` (Tika's `TextAndCSVParser`), `crate::tika` for every other
//!   type; both change the shared metadata exactly as Tika does.
//! * The cache: Guava's `LocalCache` as `LuceneIndexProviderService`
//!   configures it (20 MiB, four segments of 5 MiB, each evicting its least
//!   recently used entries once Oak's `EmpiricalWeigher` weights pass its
//!   share), keyed and filled exactly as above, shared by every
//!   definition of the batch in the order froe makes documents. froe
//!   assumes the cache and the timeout map are **empty when the batch
//!   starts** — what an earlier extraction in the running JVM left there is
//!   that JVM's history — and that no 300 s access expiry passes inside
//!   the batch.
//! * The timeout: froe cannot time a parse, so it assumes every parse that
//!   returns does so within 60 s. A parse that never returns (a `PDFBox`
//!   loop the port recognises) is decided: on a blob Oak parses on the
//!   executor it is the timeout's `TextExtractionError`, and the executor's
//!   single core thread stays busy for good, so every later large blob
//!   queues behind it and times out too; on a smaller blob Oak's commit
//!   hangs in the committing thread, which froe refuses.
//! * A negative write limit other than `-1` (`maxFieldLength` negative) makes
//!   `WriteOutContentHandler` write a negative length on its first event,
//!   which throws `IndexOutOfBoundsException`: `TextExtractionError`, or the
//!   empty text of a parser that writes no event at all.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::content::BinaryValue;
use crate::tika::anpa::WireFormat;
use crate::tika::oakstream::BlobStream;
use crate::tika::{self, ExtractionError, JavaCharsets, Metadata, Undecidable};
use crate::tika_text::{self, Availability, TextExtractor};

/// `FulltextBinaryTextExtractor.TEXT_EXTRACTION_ERROR`.
pub const TEXT_EXTRACTION_ERROR: &str = "TextExtractionError";

/// `oak.search.smallBinary`'s default: a longer blob is parsed on the
/// cache's executor, under its timeout.
pub const SMALL_BINARY: u64 = 16 * 1024;

/// `LuceneIndexProviderService`'s `extractedTextCacheSizeInMB` default, in
/// bytes (`ONE_MB` is 1 MiB).
const CACHE_MAXIMUM_WEIGHT: i64 = 20 * 1024 * 1024;

/// `CacheBuilder`'s default concurrency level.
const CONCURRENCY_LEVEL: usize = 4;

/// A refusal of the extraction: the rule and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractionRefusal {
    /// The rule the refusal is reported under.
    pub rule: &'static str,
    /// Why, naming the parser and the input.
    pub reason: String,
}

/// The node that gates a binary property: what `newBinary` reads of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BinaryGate {
    /// Whether the node has a `jcr:mimeType` of any type: the gate froe's
    /// fallback applies when it does not extract.
    pub declares_mime_type: bool,
    /// `getString("jcr:mimeType")`: a single `STRING` value only.
    pub mime_type: Option<String>,
    /// `getString("jcr:encoding")`, likewise.
    pub encoding: Option<String>,
}

/// Reads one value's content, as [`BlobSource::content`] does.
pub type ContentReader<'a> = dyn Fn() -> Result<Vec<u8>, ExtractionRefusal> + 'a;

/// One binary value, as the extraction reads it.
pub struct BlobSource<'a> {
    /// The value.
    pub value: &'a BinaryValue,
    /// Its length, `Blob.length()`.
    pub length: u64,
    /// Its content, or why froe cannot read it.
    pub content: &'a dyn Fn() -> Result<Vec<u8>, ExtractionRefusal>,
}

/// The state Oak's extraction keeps for the life of the JVM — the cache,
/// the timeout map, the executor and the parser singleton's own field —
/// which froe keeps for one batch, starting empty.
#[derive(Default)]
pub struct ExtractionRuntime {
    state: Mutex<RuntimeState>,
}

/// [`ExtractionRuntime`]'s state.
#[derive(Default)]
struct RuntimeState {
    cache: TextCache,
    timeouts: BTreeMap<String, Vec<u16>>,
    executor_busy_for_good: bool,
    anpa_format: Option<WireFormat>,
}

impl std::fmt::Debug for ExtractionRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExtractionRuntime")
            .finish_non_exhaustive()
    }
}

impl ExtractionRuntime {
    /// A runtime as a freshly started Oak holds it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, RuntimeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `newBinary` over one property's values: the text of each value that
    /// yields one, in order.
    ///
    /// `media_type` is the mapped `jcr:mimeType` as written, already known
    /// to be supported (`MediaType.parse` of it, printed, is `canonical`);
    /// `encoding` the node's `jcr:encoding` when the property is
    /// `jcr:data`.
    ///
    /// # Errors
    ///
    /// [`ExtractionRefusal`] for a parse whose outcome in the image froe
    /// cannot know.
    ///
    /// # Panics
    ///
    /// Not in practice: a `canonical` of exactly `text/plain`, `text/csv`
    /// or `text/tsv` is `MediaType.parse` of `media_type` printed with no
    /// parameters, which [`TextExtractor::new`] accepts.
    pub fn extract_property(
        &self,
        request: &PropertyExtraction<'_>,
        values: &[BlobSource<'_>],
        pre_extracted: &dyn Fn(&BinaryValue) -> Option<Vec<u16>>,
    ) -> Result<Vec<Vec<u16>>, ExtractionRefusal> {
        self.extract_property_checked(request, values, |value| Ok(pre_extracted(value)))
    }

    /// Extracts a property's texts while propagating pre-extracted lookup failures.
    pub(crate) fn extract_property_checked(
        &self,
        request: &PropertyExtraction<'_>,
        values: &[BlobSource<'_>],
        pre_extracted: impl Fn(&BinaryValue) -> Result<Option<Vec<u16>>, ExtractionRefusal>,
    ) -> Result<Vec<Vec<u16>>, ExtractionRefusal> {
        let mut texts = Vec::with_capacity(values.len());
        let mut text_path = if is_text_type(request.canonical) {
            Some(
                TextExtractor::new(
                    Some(request.media_type),
                    request.encoding,
                    request.write_limit,
                )
                .expect("a canonical text/plain, text/csv or text/tsv is a text path"),
            )
        } else {
            None
        };
        let mut metadata = Metadata::new();
        metadata.set_name("Content-Type", request.media_type);
        if let Some(encoding) = request.encoding {
            metadata.set_name("Content-Encoding", encoding);
        }
        for (at, blob) in values.iter().enumerate() {
            let identity = content_identity(blob.value);
            if let Some(text) = pre_extracted(blob.value)?.or_else(|| self.state().cached(identity))
            {
                texts.push(text);
                continue;
            }
            let on_executor = blob.length > SMALL_BINARY;
            if on_executor && self.state().executor_busy_for_good {
                // Queued behind a parse that never returns: the timeout.
                let error = error_text();
                self.state().remember(identity, &error);
                self.state().timed_out(identity, &error);
                texts.push(error);
                continue;
            }
            let content = (blob.content)()?;
            let outcome = match text_path.as_mut() {
                Some(extractor) => Ok(text_parse(extractor, &content, blob, request.write_limit)),
                None => self.tika_parse(&content, blob, &mut metadata, request.write_limit),
            };
            let text = match outcome {
                Ok(text) => text,
                Err(ExtractionError::Failed { .. }) => error_text(),
                Err(ExtractionError::Undecidable {
                    cause: Undecidable::Hang,
                    reason,
                }) if on_executor => {
                    if values[at + 1..]
                        .iter()
                        .any(|later| !self.state().holds(content_identity(later.value)))
                    {
                        return Err(ExtractionRefusal {
                            rule: "R-tika-undecidable",
                            reason: format!(
                                "{reason}; Oak's extraction times out on it, and the property's \
                                 later values parse with the metadata the parse left when it \
                                 stalled"
                            ),
                        });
                    }
                    self.state().executor_busy_for_good = true;
                    let error = error_text();
                    self.state().timed_out(identity, &error);
                    error
                }
                Err(ExtractionError::Undecidable { cause, reason }) => {
                    return Err(ExtractionRefusal {
                        rule: "R-tika-undecidable",
                        reason: format!("{reason}: Oak's outcome depends on {}", cause.describe()),
                    });
                }
            };
            self.state().remember(identity, &text);
            texts.push(text);
        }
        Ok(texts)
    }

    /// One value through `crate::tika`.
    fn tika_parse(
        &self,
        content: &[u8],
        blob: &BlobSource<'_>,
        metadata: &mut Metadata,
        write_limit: i32,
    ) -> Result<Vec<u16>, ExtractionError> {
        // `AutoDetectParser`'s `TypeDetector` parses the `Content-Type` the
        // metadata holds now — the property's type, or what an earlier
        // value's parse set there.
        let hint = metadata.get("Content-Type").unwrap_or_default().to_owned();
        let detected = tika_text::media_type::MediaType::parse_any(&hint).map_or_else(
            || "application/octet-stream".to_owned(),
            |parsed| parsed.to_string(),
        );
        let anpa_format = Cell::new(self.state().anpa_format);
        let blob_context = tika::BlobContext {
            stream: blob_stream(blob),
            anpa_format: &anpa_format,
        };
        let options = |write_limit| tika::Options {
            write_limit,
            charsets: charsets(),
        };
        let outcome = match usize::try_from(write_limit) {
            Ok(limit) => tika::parse_blob(
                content,
                &detected,
                metadata,
                options(Some(limit)),
                &blob_context,
            ),
            Err(_) if write_limit == -1 => {
                tika::parse_blob(content, &detected, metadata, options(None), &blob_context)
            }
            Err(_) => {
                let text =
                    tika::parse_blob(content, &detected, metadata, options(None), &blob_context)?;
                if text.is_empty() {
                    Ok(text)
                } else {
                    Err(ExtractionError::Failed {
                        reason: "IndexOutOfBoundsException: a negative write limit".to_owned(),
                    })
                }
            }
        };
        self.state().anpa_format = anpa_format.get();
        outcome
    }
}

/// What `newBinary` hands each value's parse of one property.
pub struct PropertyExtraction<'a> {
    /// The mapped `jcr:mimeType`, as written: the initial `Content-Type`.
    pub media_type: &'a str,
    /// `MediaType.parse(media_type).toString()`.
    pub canonical: &'a str,
    /// `jcr:encoding`, for `jcr:data` only.
    pub encoding: Option<&'a str>,
    /// The definition's resolved `maxExtractLength`.
    pub write_limit: i32,
}

impl RuntimeState {
    /// `ExtractedTextCache.get`: the cached text, then the timeout map's.
    fn cached(&mut self, identity: Option<&str>) -> Option<Vec<u16>> {
        let identity = identity?;
        self.cache
            .get(identity)
            .or_else(|| self.timeouts.get(identity).cloned())
    }

    /// Whether `get` would answer, without recording an access.
    fn holds(&self, identity: Option<&str>) -> bool {
        identity.is_some_and(|identity| {
            self.cache.holds(identity) || self.timeouts.contains_key(identity)
        })
    }

    /// `ExtractedTextCache.put`.
    fn remember(&mut self, identity: Option<&str>, text: &[u16]) {
        if let Some(identity) = identity {
            self.cache.put(identity, text.to_vec());
        }
    }

    /// `putTimeout`.
    fn timed_out(&mut self, identity: Option<&str>, text: &[u16]) {
        if let Some(identity) = identity {
            self.timeouts.insert(identity.to_owned(), text.to_vec());
        }
    }
}

/// One value through `crate::tika_text`.
fn text_parse(
    extractor: &mut TextExtractor,
    content: &[u8],
    blob: &BlobSource<'_>,
    write_limit: i32,
) -> Vec<u16> {
    let availability = match blob_stream(blob) {
        BlobStream::Remaining => Availability::Remaining,
        BlobStream::BlockList => Availability::Zero,
    };
    let extracted = extractor.extract(content, availability);
    if write_limit < -1 && !extracted.units().is_empty() {
        // The first event writes a negative length.
        return error_text();
    }
    extracted.units().to_vec()
}

/// Whether `TextAndCSVParser` takes the type.
fn is_text_type(canonical: &str) -> bool {
    matches!(canonical, "text/plain" | "text/csv" | "text/tsv")
}

/// `TextExtractionError` as units.
fn error_text() -> Vec<u16> {
    TEXT_EXTRACTION_ERROR.encode_utf16().collect()
}

/// `SegmentBlob.getContentIdentity()`.
fn content_identity(value: &BinaryValue) -> Option<&str> {
    match value {
        BinaryValue::External { blob_identifier } => Some(blob_identifier),
        BinaryValue::Inline { .. } => None,
    }
}

/// What `available()` answers on the blob's stream (`tika::oakstream`).
fn blob_stream(blob: &BlobSource<'_>) -> BlobStream {
    match blob.value {
        BinaryValue::External { .. } => BlobStream::Remaining,
        BinaryValue::Inline { .. } => BlobStream::segment(blob.length),
    }
}

/// The image's JDK charsets.
fn charsets() -> &'static dyn JavaCharsets {
    &crate::java_charset::JdkCharsets
}

/// Guava's `LocalCache` with `maximumWeight` and Oak's weigher: four
/// segments, each a least-recently-used queue under its share of the
/// weight.
struct TextCache {
    segments: Vec<CacheSegment>,
}

/// One `LocalCache.Segment`.
#[derive(Default)]
struct CacheSegment {
    maximum_weight: i64,
    total_weight: i64,
    /// Least recently used first: the access queue.
    entries: VecDeque<(String, Vec<u16>, i64)>,
}

impl Default for TextCache {
    fn default() -> Self {
        // `LocalCache`'s constructor: double the segments while under the
        // concurrency level and while each keeps at least 20 units.
        let mut count = 1_usize;
        while count < CONCURRENCY_LEVEL && (count as i64) * 20 <= CACHE_MAXIMUM_WEIGHT {
            count <<= 1;
        }
        let mut share = CACHE_MAXIMUM_WEIGHT / count as i64 + 1;
        let remainder = CACHE_MAXIMUM_WEIGHT % count as i64;
        let segments = (0..count)
            .map(|index| {
                if index as i64 == remainder {
                    share -= 1;
                }
                CacheSegment {
                    maximum_weight: share,
                    ..CacheSegment::default()
                }
            })
            .collect();
        Self { segments }
    }
}

impl TextCache {
    /// `segmentFor(hash(key))`.
    fn segment(&mut self, key: &str) -> &mut CacheSegment {
        let shift = 32 - self.segments.len().trailing_zeros();
        let hash = rehash(java_string_hash(key));
        let index = if shift >= 32 {
            0
        } else {
            ((hash as u32) >> shift) as usize & (self.segments.len() - 1)
        };
        &mut self.segments[index]
    }

    /// Whether the cache holds `key`.
    fn holds(&self, key: &str) -> bool {
        self.segments
            .iter()
            .any(|segment| segment.entries.iter().any(|(name, ..)| name == key))
    }

    /// `getIfPresent`, which records the access.
    fn get(&mut self, key: &str) -> Option<Vec<u16>> {
        let segment = self.segment(key);
        let at = segment.entries.iter().position(|(name, ..)| name == key)?;
        let entry = segment.entries.remove(at)?;
        let value = entry.1.clone();
        segment.entries.push_back(entry);
        Some(value)
    }

    /// `put`, then `evictEntries`.
    fn put(&mut self, key: &str, value: Vec<u16>) {
        let weight = weigh(key, &value);
        let segment = self.segment(key);
        if let Some(at) = segment.entries.iter().position(|(name, ..)| name == key)
            && let Some((_, _, old)) = segment.entries.remove(at)
        {
            segment.total_weight -= old;
        }
        segment.total_weight += weight;
        segment.entries.push_back((key.to_owned(), value, weight));
        if weight > segment.maximum_weight
            && let Some((_, _, newest)) = segment.entries.pop_back()
        {
            segment.total_weight -= newest;
        }
        while segment.total_weight > segment.maximum_weight {
            let Some(at) = segment
                .entries
                .iter()
                .position(|(_, _, weight)| *weight > 0)
            else {
                break;
            };
            if let Some((_, _, evicted)) = segment.entries.remove(at) {
                segment.total_weight -= evicted;
            }
        }
    }
}

/// `ExtractedTextCache.EmpiricalWeigher.weigh`.
fn weigh(key: &str, value: &[u16]) -> i64 {
    let memory = |units: usize| 16 + 40 + (units as i64) * 2;
    let size = 168 + memory(key.encode_utf16().count()) + memory(value.len());
    size.min(i64::from(i32::MAX))
}

/// `String.hashCode`.
fn java_string_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `LocalCache.rehash`, the single-word Wang/Jenkins spread.
fn rehash(hash: i32) -> i32 {
    let mut h = hash;
    h = h.wrapping_add((h << 15) ^ 0xffff_cd7d_u32.cast_signed());
    h ^= ((h as u32) >> 10).cast_signed();
    h = h.wrapping_add(h << 3);
    h ^= ((h as u32) >> 6).cast_signed();
    h = h.wrapping_add((h << 2).wrapping_add(h << 14));
    h ^ ((h as u32) >> 16).cast_signed()
}

#[cfg(test)]
mod tests {
    use super::{
        BlobSource, ExtractionRefusal, ExtractionRuntime, PropertyExtraction, TextCache,
        java_string_hash, rehash, weigh,
    };
    use crate::content::BinaryValue;

    fn external(identifier: &str) -> BinaryValue {
        BinaryValue::External {
            blob_identifier: identifier.to_owned(),
        }
    }

    /// `newBinary` over `values`, each an external blob `(id, content)`.
    fn extract(
        runtime: &ExtractionRuntime,
        media_type: &str,
        values: &[(&str, &[u8])],
    ) -> Result<Vec<String>, ExtractionRefusal> {
        let blobs: Vec<BinaryValue> = values.iter().map(|(id, _)| external(id)).collect();
        let readers: Vec<Box<super::ContentReader<'_>>> = values
            .iter()
            .map(|(_, content)| {
                let content = content.to_vec();
                Box::new(move || Ok(content.clone())) as Box<dyn Fn() -> _>
            })
            .collect();
        let sources: Vec<BlobSource<'_>> = blobs
            .iter()
            .zip(&readers)
            .zip(values)
            .map(|((value, read), (_, content))| BlobSource {
                value,
                length: content.len() as u64,
                content: read.as_ref(),
            })
            .collect();
        let canonical = crate::tika_text::media_type::MediaType::parse(media_type)
            .unwrap()
            .to_string();
        runtime
            .extract_property(
                &PropertyExtraction {
                    media_type,
                    canonical: &canonical,
                    encoding: None,
                    write_limit: 100_000,
                },
                &sources,
                &|_| None,
            )
            .map(|texts| {
                texts
                    .iter()
                    .map(|text| String::from_utf16_lossy(text))
                    .collect()
            })
    }

    const META: &[u8] = b"<meta charset=\"UTF-8\"> caf\xc3\xa9";

    #[test]
    fn later_values_parse_with_the_metadata_earlier_ones_left() {
        // The second value names no charset: only the `charset` parameter
        // the first parse put into `Content-Type` lets it be read.
        let runtime = ExtractionRuntime::new();
        let texts = extract(&runtime, "text/plain", &[("a#40", META), ("b#4", b"plain")]).unwrap();
        assert!(texts[0].contains("café"), "{texts:?}");
        assert!(texts[1].contains("plain"), "{texts:?}");
        // Alone, the second value fails to detect a charset.
        let alone = extract(
            &ExtractionRuntime::new(),
            "text/plain",
            &[("c#4", b"plain")],
        )
        .unwrap();
        assert_eq!(alone, ["TextExtractionError"]);
    }

    #[test]
    fn a_cached_blob_skips_the_parse_and_leaves_the_metadata_alone() {
        let runtime = ExtractionRuntime::new();
        // Extracted first on its own: `TextExtractionError`, cached under
        // its id.
        assert_eq!(
            extract(&runtime, "text/plain", &[("x#5", b"plain")]).unwrap(),
            ["TextExtractionError"]
        );
        // After a value that sets the charset, the same blob would now
        // decode — but the cache answers first.
        let texts = extract(&runtime, "text/plain", &[("y#40", META), ("x#5", b"plain")]).unwrap();
        assert_eq!(texts[1], "TextExtractionError");
        // An inline binary has no content identity and is parsed again.
        let fresh = ExtractionRuntime::new();
        let texts = extract(&fresh, "text/plain", &[("y#40", META), ("z#5", b"plain")]).unwrap();
        assert!(texts[1].contains("plain"));
    }

    #[test]
    fn other_types_go_through_the_images_parsers() {
        let runtime = ExtractionRuntime::new();
        let texts = extract(
            &runtime,
            "application/rtf",
            &[("r#30", br"{\rtf1\ansi hello zebra\par}")],
        )
        .unwrap();
        assert!(texts[0].contains("hello zebra"), "{texts:?}");
        let texts = extract(
            &runtime,
            "application/xml",
            &[("x#30", b"<a>quick fox</a>")],
        )
        .unwrap();
        assert!(texts[0].contains("quick fox"), "{texts:?}");
        let texts = extract(&runtime, "application/pdf", &[("p#4", b"%PDF")]).unwrap();
        assert_eq!(texts, ["TextExtractionError"]);
        let texts = extract(&runtime, "application/pdf", &[("e#0", b"")]).unwrap();
        assert_eq!(texts, ["TextExtractionError"]);
    }

    #[test]
    fn the_cache_has_four_segments_of_five_mebibytes() {
        let cache = TextCache::default();
        assert_eq!(cache.segments.len(), 4);
        assert!(
            cache
                .segments
                .iter()
                .all(|segment| segment.maximum_weight == 5 * 1024 * 1024)
        );
    }

    #[test]
    fn guava_spreads_java_hashes() {
        assert_eq!(java_string_hash("abc"), 96_354);
        // `LocalCache.rehash(0)` and of a small value, computed by hand
        // from the shifts.
        assert_eq!(rehash(0), {
            let mut h: i32 = 0xffff_cd7d_u32.cast_signed();
            h ^= ((h as u32) >> 10).cast_signed();
            h = h.wrapping_add(h << 3);
            h ^= ((h as u32) >> 6).cast_signed();
            h = h.wrapping_add((h << 2).wrapping_add(h << 14));
            h ^ ((h as u32) >> 16).cast_signed()
        });
    }

    #[test]
    fn an_entry_heavier_than_its_segment_is_evicted_at_once() {
        let mut cache = TextCache::default();
        let huge = vec![0x41_u16; 3 * 1024 * 1024];
        cache.put("big#1", huge);
        assert_eq!(cache.get("big#1"), None);
        cache.put("small#1", vec![0x41]);
        assert_eq!(cache.get("small#1"), Some(vec![0x41]));
        assert_eq!(weigh("a", &[0x41]), 168 + 58 + 58);
    }

    #[test]
    fn the_least_recently_used_entry_goes_first() {
        let mut cache = TextCache::default();
        // Keys that share a segment, each weighing a little over 1 MiB.
        let value = vec![0x41_u16; 600_000];
        let shift = 30;
        let target = ((rehash(java_string_hash("k0")) as u32) >> shift) as usize;
        let keys: Vec<String> = (0..200)
            .map(|index| format!("k{index}"))
            .filter(|key| ((rehash(java_string_hash(key)) as u32) >> shift) as usize == target)
            .take(5)
            .collect();
        for key in &keys[..4] {
            cache.put(key, value.clone());
        }
        // Touch the first, so the second is the least recently used.
        assert!(cache.get(&keys[0]).is_some());
        cache.put(&keys[4], value);
        assert!(cache.get(&keys[1]).is_none());
        assert!(cache.get(&keys[0]).is_some());
    }
}
