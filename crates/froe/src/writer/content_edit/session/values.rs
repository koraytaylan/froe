//! The values Oak's session draws rather than reads from the batch — the
//! session user id, the clock, random identifiers — and the log of every
//! one a batch generated (`write-session-semantics.md` §1.7–§1.10).
//!
//! Oak reads the clock once per autocreated date; froe uses one instant
//! for the whole batch, which is what a fast enough Oak writes. The log is
//! reported with the outcome so a user sees `jcr:createdBy = admin` before
//! confirming, and so a comparison with Oak can map the values it drew.
//!
//! A log can be fed back as pins ([`SessionValues::with_pins`]): each draw
//! then reuses the first unused pinned value of its kind for its path and
//! property, so a batch replays exactly — the apply under the lock replays
//! its own plan this way, and `--generated` a log a run printed.
//!
//! A value's path is logged and matched in its *stored form*: a segment
//! only Java holds (`crate::java_name`, a cut inside a supplementary
//! character) is written as the segment writer stores it, `?` in place of
//! the lone surrogate — the path Oak's stored state, its hooks and froe's
//! other reports name — so a log reads back as a pin, and a pin taken from
//! Oak's store fits.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::error::Result;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::tree::{BinaryFiles, DataStore};

/// The user id an administrative Oak session reports, and froe's default.
pub const DEFAULT_USER: &str = "admin";

/// What a generated value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneratedKind {
    /// A random `jcr:uuid`, autocreated or given to a copied node.
    Identifier,
    /// An autocreated `DATE` (`jcr:created`, `jcr:lastModified`).
    Time,
    /// The session user id (`jcr:createdBy`, `jcr:lastModifiedBy`,
    /// `jcr:lockOwner`).
    User,
    /// An atomic counter's consolidated `oak:counter`.
    Counter,
    /// A random index `seed` a commit's index editor drew
    /// (`write-index-lifecycle.md` §2.3).
    Seed,
    /// A new authorizable's random node name
    /// (`write-user-management.md` §1.2).
    NodeName,
    /// A password hash's random salt (`write-user-management.md` §2.6).
    Salt,
    /// The seed of the `java.util.Random` every approximate counter of the
    /// batch draws from — presence, value and `:count_` name
    /// (`write-index-lifecycle.md` §6.3).
    CounterSeed,
    /// A Lucene index file's random `uniqueKey`, 32 lower-case hex digits
    /// (`write-index-lifecycle.md` §6.6).
    UniqueKey,
}

impl GeneratedKind {
    /// The kind's name in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            GeneratedKind::Identifier => "identifier",
            GeneratedKind::Time => "time",
            GeneratedKind::User => "user",
            GeneratedKind::Counter => "counter",
            GeneratedKind::Seed => "seed",
            GeneratedKind::NodeName => "node-name",
            GeneratedKind::Salt => "salt",
            GeneratedKind::CounterSeed => "counter-seed",
            GeneratedKind::UniqueKey => "unique-key",
        }
    }

    /// The kind a report names `name`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [
            GeneratedKind::Identifier,
            GeneratedKind::Time,
            GeneratedKind::User,
            GeneratedKind::Counter,
            GeneratedKind::Seed,
            GeneratedKind::NodeName,
            GeneratedKind::Salt,
            GeneratedKind::CounterSeed,
            GeneratedKind::UniqueKey,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }
}

/// One value the batch generated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedValue {
    /// The node it was written on.
    pub path: ContentPath,
    /// The property.
    pub property: String,
    /// What it is.
    pub kind: GeneratedKind,
    /// The value, as it is stored.
    pub value: String,
}

/// `Calendar.getInstance()` on the host: the current instant, truncated
/// to the millisecond.
#[must_use]
pub fn host_now() -> i64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    i64::try_from(elapsed).unwrap_or(i64::MAX)
}

/// Parses a time zone for generated dates: `Z`, `UTC` or a fixed offset
/// `±hh:mm`, as minutes east of UTC.
#[must_use]
pub fn parse_time_zone(text: &str) -> Option<i32> {
    if text == "Z" || text == "UTC" {
        return Some(0);
    }
    let bytes = text.as_bytes();
    if bytes.len() != 6 || bytes[3] != b':' || !matches!(bytes[0], b'+' | b'-') {
        return None;
    }
    let digits = [bytes[1], bytes[2], bytes[4], bytes[5]];
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let value = |at: usize| i32::from(digits[at] - b'0');
    let (hours, minutes) = (value(0) * 10 + value(1), value(2) * 10 + value(3));
    if hours > 23 || minutes > 59 {
        return None;
    }
    let magnitude = hours * 60 + minutes;
    Some(if bytes[0] == b'-' {
        -magnitude
    } else {
        magnitude
    })
}

/// Parses `--now`: a date Jackrabbit's `ISO8601.parse` accepts **and**
/// writes back unchanged, so it is exactly what an Oak with that clock and
/// zone stores. Returns the instant and the zone's offset in minutes.
#[must_use]
pub fn parse_now(text: &str) -> Option<(i64, i32)> {
    let (milliseconds, offset) = crate::java::parse_with_offset(text)?;
    (crate::java::format_iso8601(milliseconds, offset)?.as_str() == text)
        .then_some((milliseconds, offset))
}

/// `path` in its stored form (module documentation): every segment only
/// Java holds as the segment writer stores it.
fn stored_path(path: &ContentPath) -> ContentPath {
    match crate::java_name::scrub(path.as_str()) {
        std::borrow::Cow::Borrowed(_) => path.clone(),
        std::borrow::Cow::Owned(stored) => {
            ContentPath::parse(&stored).unwrap_or_else(|_| path.clone())
        }
    }
}

/// Node names are drawn before their paths exist, and one counter seed
/// serves the batch. Only the other kinds match by stored path and property.
#[derive(Debug, PartialEq, Eq, Hash)]
enum PinKey {
    Item(GeneratedKind, ContentPath, String),
    NodeName,
    CounterSeed,
}

/// Immutable across trial runs. Each run advances its own cursor, while
/// input positions preserve the first-unused diagnostic across queues.
#[derive(Debug)]
struct PinQueue {
    cursor_index: usize,
    entries: Vec<(usize, GeneratedValue)>,
}

/// Generated values a replay pins: each is used, in order, by the first
/// draw of its kind for its path and property, instead of a fresh draw.
/// Shared by every clone of a [`SessionValues`], so a value is used once
/// however many commits of the batch draw.
#[derive(Clone, Debug, Default)]
struct Pins {
    queues: Arc<HashMap<PinKey, PinQueue>>,
    cursors: Vec<usize>,
    /// The first pinned value that did not fit where it was used.
    conflict: Option<(String, String)>,
    /// The first draw without a pin. Partial overrides permit these,
    /// but a complete replay must refuse even when the log was empty.
    missing: Option<(ContentPath, String, GeneratedKind)>,
    /// The approximate counters' generator, once the batch's first counter
    /// draw seeded it: one stream for every commit of the batch, as Oak's
    /// static `ApproximateCounter.RANDOM` is one.
    counters: Option<crate::java::JavaRandom>,
    /// Every `time` the batch's commits drew, by path and property: what a
    /// later commit of the batch reads back as written earlier in it.
    times: Vec<(ContentPath, String, String)>,
}

impl Pins {
    /// One pass over the log, then one hash lookup per draw. For fixed
    /// key and value sizes, replay takes expected linear time and space.
    fn new(pinned: &[GeneratedValue]) -> Self {
        let mut queues = HashMap::new();
        for (position, value) in pinned.iter().enumerate() {
            let key = match value.kind {
                GeneratedKind::NodeName => PinKey::NodeName,
                GeneratedKind::CounterSeed => PinKey::CounterSeed,
                kind => PinKey::Item(kind, value.path.clone(), value.property.clone()),
            };
            let cursor_index = queues.len();
            let queue = queues.entry(key).or_insert_with(|| PinQueue {
                cursor_index,
                entries: Vec::with_capacity(1),
            });
            queue.entries.push((position, value.clone()));
        }
        Self {
            cursors: vec![0; queues.len()],
            queues: Arc::new(queues),
            ..Self::default()
        }
    }

    fn take(&mut self, key: &PinKey) -> Option<&GeneratedValue> {
        let queue = self.queues.get(key)?;
        let cursor = &mut self.cursors[queue.cursor_index];
        let (_, value) = queue.entries.get(*cursor)?;
        *cursor += 1;
        Some(value)
    }

    fn first_unused(&self) -> Option<&GeneratedValue> {
        self.queues
            .values()
            .filter_map(|queue| queue.entries.get(self.cursors[queue.cursor_index]))
            .min_by_key(|(position, _)| *position)
            .map(|(_, value)| value)
    }

    /// Records the first pin that did not fit.
    fn conflict(&mut self, path: &ContentPath, details: String) {
        self.conflict
            .get_or_insert_with(|| (path.as_str().to_owned(), details));
    }

    fn missing(&mut self, path: &ContentPath, property: &str, kind: GeneratedKind) {
        self.missing
            .get_or_insert_with(|| (stored_path(path), property.to_owned(), kind));
    }
}

/// The session's user and clock for one segment, and the log of what it
/// generated.
#[derive(Clone, Debug)]
pub(crate) struct SessionValues {
    user: String,
    now: String,
    log: Vec<GeneratedValue>,
    pins: Arc<Mutex<Pins>>,
    /// The `FileDataStore` existing external binaries are read from when a
    /// conversion needs their content.
    data_store: Option<DataStore>,
    /// File content pinned across every read, trial commits included.
    pub(crate) binary_files: BinaryFiles,
    /// Permit bounded non-binary previews on a failed property test.
    pub(crate) show_test_values: bool,
    /// Whether the store uses an external blob store none is named for, so
    /// new binary content — index files included — has nowhere to go.
    external_blob_store_unnamed: bool,
    /// Oak's text extraction state — the `ExtractedTextCache`, its
    /// executor and the parser singletons — shared by every commit of the
    /// batch, as one running Oak shares it.
    extraction: std::sync::Arc<crate::index::lucene::documents::extraction::ExtractionRuntime>,
}

impl Default for SessionValues {
    /// The default user and the host clock in UTC.
    fn default() -> Self {
        let now = crate::java::format_iso8601(host_now(), 0)
            .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_owned());
        SessionValues::new(DEFAULT_USER, now)
    }
}

/// `property` of `path` as reports name it.
fn item(path: &ContentPath, property: &str) -> String {
    if property.is_empty() {
        path.as_str().to_owned()
    } else {
        format!("{path}/@{property}")
    }
}

impl SessionValues {
    /// A session of `user` whose clock reads `now`, a stored `DATE` text.
    pub(crate) fn new(user: &str, now: String) -> Self {
        SessionValues {
            user: user.to_owned(),
            now,
            log: Vec::new(),
            pins: Arc::default(),
            data_store: None,
            binary_files: BinaryFiles::default(),
            show_test_values: false,
            external_blob_store_unnamed: false,
            extraction: std::sync::Arc::default(),
        }
    }

    /// This session reading existing external binaries from `data_store`.
    pub(crate) fn with_data_store(mut self, data_store: Option<&DataStore>) -> Self {
        self.data_store = data_store.cloned();
        self
    }

    /// Oak's extraction state for the batch.
    pub(crate) fn extraction(
        &self,
    ) -> std::sync::Arc<crate::index::lucene::documents::extraction::ExtractionRuntime> {
        std::sync::Arc::clone(&self.extraction)
    }

    /// The data store existing external binaries are read from.
    pub(crate) fn data_store(&self) -> Option<&DataStore> {
        self.data_store.as_ref()
    }

    /// This session in a store whose external blob store is not named.
    pub(crate) fn with_external_blob_store_unnamed(mut self, unnamed: bool) -> Self {
        self.external_blob_store_unnamed = unnamed;
        self
    }

    /// Refuses new binary inputs on this session.
    pub(crate) fn refuse_new_binaries(&mut self) {
        self.external_blob_store_unnamed = true;
    }

    /// Whether the store's external blob store is not named
    /// (`NewBinaries::Refused`).
    pub(crate) fn external_blob_store_unnamed(&self) -> bool {
        self.external_blob_store_unnamed
    }

    /// This session drawing `pinned` (a log a run printed, in order)
    /// instead of fresh values wherever the batch generates the same
    /// value again.
    pub(crate) fn with_pins(mut self, pinned: &[GeneratedValue]) -> Self {
        self.pins = Arc::new(Mutex::new(Pins::new(pinned)));
        self
    }

    /// A session drawing as this one does from here on, whose draws leave
    /// this one's pins untouched: for a trial run whose values are
    /// discarded.
    pub(crate) fn forked(&self) -> Self {
        let pins = self.lock_pins().clone();
        SessionValues {
            pins: Arc::new(Mutex::new(pins)),
            ..self.clone()
        }
    }

    fn lock_pins(&self) -> std::sync::MutexGuard<'_, Pins> {
        self.pins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn pinned(&self, path: &ContentPath, property: &str, kind: GeneratedKind) -> Option<String> {
        let mut pins = self.lock_pins();
        if !pins.queues.is_empty()
            && let Some(pin) =
                pins.take(&PinKey::Item(kind, stored_path(path), property.to_owned()))
        {
            return Some(pin.value.clone());
        }
        pins.missing(path, property, kind);
        None
    }

    fn conflict(&self, path: &ContentPath, details: String) {
        self.lock_pins().conflict(path, details);
    }

    /// Refuses the batch when a pinned value did not fit where it was
    /// used, or the batch never generated it: the replay was not exact.
    pub(crate) fn check_pins(&self) -> EditResult<()> {
        let pins = self.lock_pins();
        if let Some((path, details)) = &pins.conflict {
            return Err(EditError::refused(EditProblem::PinnedValue {
                path: path.clone(),
                details: details.clone(),
            }));
        }
        if let Some(value) = pins.first_unused() {
            return Err(EditError::refused(EditProblem::PinnedValue {
                path: value.path.as_str().to_owned(),
                details: format!(
                    "the batch generates no {} for {}, so {:?} cannot be reused",
                    value.kind.name(),
                    item(&value.path, &value.property),
                    value.value
                ),
            }));
        }
        Ok(())
    }

    /// After staging has checked every supplied pin, require that every
    /// draw had one. Discarded trial commits used forked pins.
    pub(crate) fn check_replay(&self) -> EditResult<()> {
        if let Some((path, property, kind)) = &self.lock_pins().missing {
            return Err(EditError::refused(EditProblem::PinnedValue {
                path: path.as_str().to_owned(),
                details: format!("missing {} for {}", kind.name(), item(path, property)),
            }));
        }
        Ok(())
    }

    /// Whether an earlier [`SessionValues::time`] draw of this batch, in
    /// any of its commits, gave `value` for `property` of `path`.
    pub(crate) fn drew(&self, path: &ContentPath, property: &str, value: &str) -> bool {
        self.lock_pins()
            .times
            .iter()
            .any(|(at, name, drawn)| at == path && name == property && drawn == value)
    }

    fn record(&mut self, path: &ContentPath, property: &str, kind: GeneratedKind, value: &str) {
        self.log.push(GeneratedValue {
            path: stored_path(path),
            property: property.to_owned(),
            kind,
            value: value.to_owned(),
        });
    }

    /// Records a value derived from the batch rather than drawn — an
    /// authorizable's name-based `jcr:uuid` — for `property` of `path`. A
    /// pinned value must be this one.
    pub(crate) fn derived(
        &mut self,
        path: &ContentPath,
        property: &str,
        kind: GeneratedKind,
        value: &str,
    ) {
        if let Some(pinned) = self.pinned(path, property, kind)
            && pinned != value
        {
            self.conflict(
                path,
                format!(
                    "{} is {value:?}, derived from the batch, not the pinned {pinned:?}",
                    item(path, property)
                ),
            );
        }
        self.record(path, property, kind, value);
    }

    /// A fresh random identifier for `property` of `path`, or the pinned
    /// one.
    pub(crate) fn identifier(&mut self, path: &ContentPath, property: &str) -> Result<String> {
        let identifier = match self.pinned(path, property, GeneratedKind::Identifier) {
            Some(pinned) => pinned,
            None => fresh_uuid()?,
        };
        self.record(path, property, GeneratedKind::Identifier, &identifier);
        Ok(identifier)
    }

    /// The session clock's instant (epoch milliseconds) and zone (minutes
    /// east of UTC).
    pub(crate) fn instant(&self) -> (i64, i32) {
        crate::java::parse_with_offset(&self.now).unwrap_or_else(|| (host_now(), 0))
    }

    /// A pinned `DATE` for `property` of `path`, when one is pinned and is
    /// a date Oak writes.
    fn pinned_date(&self, path: &ContentPath, property: &str) -> Option<String> {
        let pinned = self.pinned(path, property, GeneratedKind::Time)?;
        if parse_now(&pinned).is_some() {
            Some(pinned)
        } else {
            self.conflict(
                path,
                format!(
                    "{} is a date, and the pinned {pinned:?} is not one as Oak writes it",
                    item(path, property)
                ),
            );
            None
        }
    }

    /// A time the version code takes from the batch's clock
    /// (`write-versioning.md` §5.6) for `property` of `path`, written in the
    /// zone `offset_minutes`, or the pinned one; `None` when the instant
    /// has no JCR date.
    pub(crate) fn clock_time(
        &mut self,
        path: &ContentPath,
        property: &str,
        milliseconds: i64,
        offset_minutes: i32,
    ) -> Option<String> {
        let text = match self.pinned_date(path, property) {
            Some(pinned) => pinned,
            None => crate::java::format_iso8601(milliseconds, offset_minutes)?,
        };
        self.record(path, property, GeneratedKind::Time, &text);
        Some(text)
    }

    /// The clock's reading for `property` of `path`, or the pinned one.
    pub(crate) fn time(&mut self, path: &ContentPath, property: &str) -> String {
        let now = self
            .pinned_date(path, property)
            .unwrap_or_else(|| self.now.clone());
        self.record(path, property, GeneratedKind::Time, &now);
        self.lock_pins()
            .times
            .push((path.clone(), property.to_owned(), now.clone()));
        now
    }

    /// The user id for `property` of `path`, or the pinned one.
    pub(crate) fn user(&mut self, path: &ContentPath, property: &str) -> String {
        let user = self
            .pinned(path, property, GeneratedKind::User)
            .unwrap_or_else(|| self.user.clone());
        self.record(path, property, GeneratedKind::User, &user);
        user
    }

    /// A pinned whole number of `kind` for `property` of `path`.
    fn pinned_number(
        &self,
        path: &ContentPath,
        property: &str,
        kind: GeneratedKind,
    ) -> Option<i64> {
        let pinned = self.pinned(path, property, kind)?;
        let parsed = pinned.parse::<i64>().ok();
        if parsed.is_none() {
            self.conflict(
                path,
                format!(
                    "{} is a whole number, and the pinned {pinned:?} is not one",
                    item(path, property)
                ),
            );
        }
        parsed
    }

    /// A random `seed` for `property` of `path`, drawn as Oak's index
    /// editors draw one: the most significant 64 bits of a fresh version 4
    /// UUID; or the pinned one.
    pub(crate) fn seed(&mut self, path: &ContentPath, property: &str) -> Result<i64> {
        let seed = if let Some(pinned) = self.pinned_number(path, property, GeneratedKind::Seed) {
            pinned
        } else {
            let mut bytes = [0u8; 16];
            crate::writer::identifier_generator::random_bytes(&mut bytes)?;
            bytes[6] = (bytes[6] & 0x0F) | 0x40;
            let mut most_significant = [0u8; 8];
            most_significant.copy_from_slice(&bytes[..8]);
            i64::from_be_bytes(most_significant)
        };
        self.record(path, property, GeneratedKind::Seed, &seed.to_string());
        Ok(seed)
    }

    /// The clock's reading in epoch milliseconds for the `LONG` `property`
    /// of `path`, as `Clock.SIMPLE.getTime()` gives it; or the pinned one.
    pub(crate) fn epoch_time(&mut self, path: &ContentPath, property: &str) -> i64 {
        let milliseconds = self
            .pinned_number(path, property, GeneratedKind::Time)
            .unwrap_or_else(|| {
                crate::java::parse_epoch_milliseconds(&self.now).unwrap_or_else(host_now)
            });
        self.record(
            path,
            property,
            GeneratedKind::Time,
            &milliseconds.to_string(),
        );
        milliseconds
    }

    /// Runs `draw` over the batch's approximate-counter generator: seeded
    /// by the first call — with the pinned seed, or a fresh one recorded
    /// for the definition at `path` — and continued by every later one,
    /// across the batch's commits.
    pub(crate) fn with_counter_random<T>(
        &mut self,
        path: &ContentPath,
        draw: impl FnOnce(&mut dyn crate::writer::index::approximate_counter::CounterRandom) -> T,
    ) -> Result<T> {
        let mut pins = self
            .pins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pins.counters.is_none() {
            let pinned = pins
                .take(&PinKey::CounterSeed)
                .map(|pinned| (pinned.value.parse::<i64>(), pinned.value.clone()));
            let seed = match pinned {
                Some((Ok(seed), _)) => seed,
                Some((Err(_), text)) => {
                    pins.conflict(
                        path,
                        format!(
                            "the counter seed is a whole number, and the pinned {text:?} is not one"
                        ),
                    );
                    fresh_seed()?
                }
                None => {
                    pins.missing(path, "", GeneratedKind::CounterSeed);
                    fresh_seed()?
                }
            };
            pins.counters = Some(crate::java::JavaRandom::new(seed));
            drop(pins);
            self.record(path, "", GeneratedKind::CounterSeed, &seed.to_string());
            pins = self
                .pins
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        let random = pins
            .counters
            .as_mut()
            .unwrap_or_else(|| unreachable!("seeded above"));
        Ok(draw(random))
    }

    /// The batch's approximate-counter generator as a source a builder
    /// holds, seeded now as [`Self::with_counter_random`] seeds it.
    pub(crate) fn counter_random(&mut self, path: &ContentPath) -> Result<SessionCounters<'_>> {
        self.with_counter_random(path, |_| ())?;
        Ok(SessionCounters { values: self })
    }

    /// A Lucene index file's random `uniqueKey` for `property` of `path`,
    /// as `OakDirectory` draws one from its `SecureRandom`; or the pinned
    /// one.
    pub(crate) fn unique_key(&mut self, path: &ContentPath, property: &str) -> Result<[u8; 16]> {
        let mut key = [0u8; 16];
        let pinned = self.pinned(path, property, GeneratedKind::UniqueKey);
        match pinned.as_deref().map(parse_unique_key) {
            Some(Some(parsed)) => key = parsed,
            Some(None) => {
                self.conflict(
                    path,
                    format!(
                        "{} is 32 lower-case hex digits, and the pinned {:?} is not",
                        item(path, property),
                        pinned.unwrap_or_default()
                    ),
                );
                crate::writer::identifier_generator::random_bytes(&mut key)?;
            }
            None => crate::writer::identifier_generator::random_bytes(&mut key)?,
        }
        self.record(
            path,
            property,
            GeneratedKind::UniqueKey,
            &crate::sha256::lower_hex(&key),
        );
        Ok(key)
    }

    /// Records a counter value a commit consolidated.
    pub(crate) fn counter(&mut self, path: &ContentPath, property: &str, value: i64) {
        self.derived(path, property, GeneratedKind::Counter, &value.to_string());
    }

    /// A password salt of `bytes` random bytes, as lower-case hex, for
    /// `property` of `path`; or the pinned one.
    pub(crate) fn salt(
        &mut self,
        path: &ContentPath,
        property: &str,
        bytes: usize,
    ) -> Result<String> {
        let salt = if let Some(pinned) = self.pinned(path, property, GeneratedKind::Salt) {
            pinned
        } else {
            let mut salt = vec![0u8; bytes];
            crate::writer::identifier_generator::random_bytes(&mut salt)?;
            crate::sha256::lower_hex(&salt)
        };
        self.record(path, property, GeneratedKind::Salt, &salt);
        Ok(salt)
    }

    /// The next pinned authorizable node name, with the path it was
    /// generated for. A node name is drawn before its path is known, so
    /// node names are reused in order and checked against their path once
    /// it is ([`Self::node_name`]).
    pub(crate) fn pinned_node_name(&mut self) -> Option<(String, ContentPath)> {
        self.lock_pins()
            .take(&PinKey::NodeName)
            .map(|pinned| (pinned.value.clone(), pinned.path.clone()))
    }

    /// Records the node name of the authorizable created at `path`;
    /// `pinned_for` is the path a reused name was generated for.
    pub(crate) fn node_name(
        &mut self,
        path: &ContentPath,
        name: &str,
        pinned_for: Option<&ContentPath>,
    ) {
        if pinned_for.is_none() {
            self.lock_pins().missing(path, "", GeneratedKind::NodeName);
        }
        if let Some(expected) = pinned_for
            && *expected != stored_path(path)
        {
            self.conflict(
                path,
                format!("the pinned node name {name:?} was generated for {expected}"),
            );
        }
        self.record(path, "", GeneratedKind::NodeName, name);
    }

    /// A session drawing from this one's pins and counter generator, with
    /// a log of its own, which [`Self::extend_log`] folds back.
    pub(crate) fn sharing(&self) -> Self {
        SessionValues {
            log: Vec::new(),
            ..self.clone()
        }
    }

    /// Appends what a [`Self::sharing`] session generated.
    pub(crate) fn extend_log(&mut self, log: Vec<GeneratedValue>) {
        self.log.extend(log);
    }

    /// Everything generated so far.
    pub(crate) fn take_log(&mut self) -> Vec<GeneratedValue> {
        std::mem::take(&mut self.log)
    }
}

/// The batch's seeded approximate-counter generator, borrowed from a
/// session ([`SessionValues::counter_random`]).
pub(crate) struct SessionCounters<'values> {
    values: &'values mut SessionValues,
}

impl SessionCounters<'_> {
    fn draw<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn crate::writer::index::approximate_counter::CounterRandom) -> T,
    ) -> T {
        let mut pins = self.values.lock_pins();
        let random = pins
            .counters
            .as_mut()
            .unwrap_or_else(|| unreachable!("seeded when the source was made"));
        draw(random)
    }
}

impl crate::writer::index::approximate_counter::CounterRandom for SessionCounters<'_> {
    fn next_int(&mut self, bound: i32) -> i32 {
        self.draw(|random| random.next_int(bound))
    }

    fn uuid(&mut self) -> String {
        self.draw(|random| random.uuid())
    }
}

/// A fresh seed for the approximate counters' generator.
fn fresh_seed() -> Result<i64> {
    let mut bytes = [0u8; 8];
    crate::writer::identifier_generator::random_bytes(&mut bytes)?;
    Ok(i64::from_be_bytes(bytes))
}

/// Sixteen bytes from 32 lower-case hex digits, as a `uniqueKey` is
/// stored; `None` for any other text.
fn parse_unique_key(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let mut key = [0u8; 16];
    for (at, byte) in key.iter_mut().enumerate() {
        *byte = (nibble(digits[2 * at])? << 4) | nibble(digits[2 * at + 1])?;
    }
    Some(key)
}

/// A fresh random identifier, as `UUIDUtils.generateUUID` makes one: a
/// version 4 UUID from the operating system's entropy.
pub(crate) fn fresh_uuid() -> Result<String> {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 16];
    crate::writer::identifier_generator::random_bytes(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex = bytes
        .iter()
        .fold(String::with_capacity(32), |mut hex, byte| {
            // Writing to a `String` cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        Arc, ContentPath, EditError, EditProblem, GeneratedKind, GeneratedValue, SessionValues,
        parse_now, parse_time_zone,
    };

    fn pin(path: &str, property: &str, kind: GeneratedKind, value: &str) -> GeneratedValue {
        GeneratedValue {
            path: ContentPath::parse(path).unwrap(),
            property: property.to_owned(),
            kind,
            value: value.to_owned(),
        }
    }

    #[test]
    fn duplicate_pins_follow_draw_order_across_commits_but_not_trials() {
        let log = [
            pin("/?", "owner", GeneratedKind::User, "first"),
            pin("/?", "other", GeneratedKind::User, "another"),
            pin("/?", "owner", GeneratedKind::Counter, "42"),
            pin("/?", "owner", GeneratedKind::User, "second"),
        ];
        let path = ContentPath::root().stored_child(&crate::java_name::name_of_units(&[0xd800]));
        let mut session = SessionValues::default().with_pins(&log);
        assert_eq!(session.user(&path, "owner"), "first");
        let mut trial = session.forked();
        assert_eq!(trial.user(&path, "owner"), "second");
        let mut commit = session.sharing();
        assert_eq!(commit.user(&path, "owner"), "second");
        commit.counter(&path, "owner", 42);
        assert_eq!(commit.user(&path, "other"), "another");
        session.check_pins().unwrap();
        session.check_replay().unwrap();
    }

    #[test]
    fn node_names_follow_log_order_and_unused_errors_cross_queue_boundaries() {
        let log = [
            pin("/z", "", GeneratedKind::NodeName, "z"),
            pin("/b", "owner", GeneratedKind::User, "editor"),
            pin("/a", "", GeneratedKind::NodeName, "a"),
        ];
        let mut session = SessionValues::default().with_pins(&log);
        for index in [0, 2] {
            let (name, path) = session.pinned_node_name().unwrap();
            assert_eq!(name, log[index].value);
            session.node_name(&path, &name, Some(&path));
            let Err(EditError::Refused {
                problem: EditProblem::PinnedValue { path, .. },
                ..
            }) = session.check_pins()
            else {
                panic!("unused user pin was accepted");
            };
            assert_eq!(path, "/b");
        }
        assert!(session.pinned_node_name().is_none());
    }

    #[test]
    fn a_large_reverse_replay_advances_one_cursor_per_key_and_shares_the_index() {
        let log: Vec<_> = (0..16_384)
            .map(|index| {
                pin(
                    &format!("/n{index}"),
                    "owner",
                    GeneratedKind::User,
                    &index.to_string(),
                )
            })
            .collect();
        let session = SessionValues::default().with_pins(&log);
        let mut trial = session.forked();
        for value in log.iter().rev() {
            assert_eq!(trial.user(&value.path, "owner"), value.value);
        }
        trial.check_pins().unwrap();
        trial.check_replay().unwrap();
        let queues = Arc::clone(&session.lock_pins().queues);
        assert!(
            session
                .lock_pins()
                .cursors
                .iter()
                .all(|&cursor| cursor == 0)
        );
        let used = trial.lock_pins();
        assert!(Arc::ptr_eq(&queues, &used.queues));
        assert_eq!(used.cursors.len(), log.len());
        assert!(used.cursors.iter().all(|&cursor| cursor == 1));
    }

    #[test]
    fn now_must_be_written_back_unchanged() {
        assert_eq!(
            parse_now("2024-05-06T07:08:09.010Z"),
            Some((1_714_979_289_010, 0))
        );
        assert_eq!(
            parse_now("2024-05-06T10:08:09.010+03:00"),
            Some((1_714_979_289_010, 180))
        );
        // Accepted by ISO8601.parse, but formatted back as `Z`.
        assert_eq!(parse_now("2024-05-06T07:08:09.010+00:00"), None);
        assert_eq!(parse_now("2024-05-06T07:08:09Z"), None);
    }

    #[test]
    fn time_zones_are_utc_or_fixed_offsets() {
        assert_eq!(parse_time_zone("Z"), Some(0));
        assert_eq!(parse_time_zone("UTC"), Some(0));
        assert_eq!(parse_time_zone("-05:30"), Some(-330));
        assert_eq!(parse_time_zone("+0530"), None);
        assert_eq!(parse_time_zone("Europe/Istanbul"), None);
    }
}
