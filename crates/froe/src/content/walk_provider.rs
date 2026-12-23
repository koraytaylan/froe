//! A single-threaded provider in front of a shared one.
//!
//! A walk over many threads reads through one repository, whose caches sit
//! behind locks that every record access would take. Each worker puts one of
//! these in front instead: its segments, strings and templates are its own,
//! so the shared provider is asked about once per segment rather than once
//! per record. Everything cached derives from immutable record bytes, so an
//! evicted entry costs a repeated decode and never a different answer.

use std::cell::RefCell;
use std::sync::Arc;

use crate::cache::{BoundedCache, CacheWeight};
use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::error::Result;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::{SegmentBytes, SegmentView};

/// Per-worker budgets. Small on purpose: they multiply by the worker count,
/// and a depth-first walk returns mostly to what it read last.
const SEGMENT_BUDGET_BYTES: usize = 64 * 1024 * 1024;
const STRING_BUDGET_BYTES: usize = 4 * 1024 * 1024;
const TEMPLATE_BUDGET_BYTES: usize = 4 * 1024 * 1024;

/// One worker's private view of a shared provider.
pub(crate) struct WalkProvider<'shared> {
    shared: &'shared (dyn SegmentProvider + Sync),
    /// The segment read last, which is usually the one read next.
    latest: RefCell<Option<(SegmentIdentifier, SegmentView<'shared>)>>,
    segments: RefCell<BoundedCache<SegmentIdentifier, SegmentView<'shared>>>,
    strings: RefCell<BoundedCache<RecordIdentifier, Arc<str>>>,
    templates: RefCell<BoundedCache<RecordIdentifier, Arc<Template>>>,
}

impl<'shared> WalkProvider<'shared> {
    pub(crate) fn new(shared: &'shared (dyn SegmentProvider + Sync)) -> Self {
        Self {
            shared,
            latest: RefCell::new(None),
            segments: RefCell::new(BoundedCache::new(SEGMENT_BUDGET_BYTES)),
            strings: RefCell::new(BoundedCache::new(STRING_BUDGET_BYTES)),
            templates: RefCell::new(BoundedCache::new(TEMPLATE_BUDGET_BYTES)),
        }
    }
}

impl SegmentProvider for WalkProvider<'_> {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        if let Some((identifier, view)) = &*self.latest.borrow()
            && *identifier == segment_identifier
        {
            return Ok(view.clone());
        }
        let cached = self.segments.borrow().get(&segment_identifier);
        let view = if let Some(view) = cached {
            view
        } else {
            let view = self.shared.segment(segment_identifier)?;
            self.segments
                .borrow_mut()
                .insert(segment_identifier, view.clone());
            view
        };
        *self.latest.borrow_mut() = Some((segment_identifier, view.clone()));
        Ok(view)
    }

    fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
        load(&self.strings, record_identifier, || {
            read_string(self, record_identifier).map(Arc::from)
        })
    }

    fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
        load(&self.templates, record_identifier, || {
            read_template(self, record_identifier).map(Arc::new)
        })
    }

    fn data_store(&self) -> Option<&std::path::Path> {
        self.shared.data_store()
    }
}

/// Fills a miss without holding the borrow across the decode, which reads
/// other records through the same caches.
fn load<Value: Clone + CacheWeight>(
    cache: &RefCell<BoundedCache<RecordIdentifier, Value>>,
    key: RecordIdentifier,
    decode: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    if let Some(value) = cache.borrow().get(&key) {
        return Ok(value);
    }
    let value = decode()?;
    cache.borrow_mut().insert(key, value.clone());
    Ok(value)
}

/// A mapped payload costs nothing to keep; a shared buffer is pinned by the
/// view and is charged in full.
impl CacheWeight for SegmentView<'_> {
    fn cache_weight(&self) -> usize {
        self.structure
            .cache_weight()
            .saturating_add(match &self.bytes {
                SegmentBytes::Borrowed(_) => 0,
                SegmentBytes::Shared(bytes) => bytes.len(),
            })
    }
}
