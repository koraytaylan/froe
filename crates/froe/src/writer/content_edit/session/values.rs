//! The values Oak's session draws rather than reads from the batch — the
//! session user id, the clock, random identifiers — and the log of every
//! one a batch generated (`write-session-semantics.md` §1.7–§1.10).
//!
//! Oak reads the clock once per autocreated date; froe uses one instant
//! for the whole batch, which is what a fast enough Oak writes. The log is
//! reported with the outcome so a user sees `jcr:createdBy = admin` before
//! confirming, and so a comparison with Oak can map the values it drew.

use crate::error::Result;
use crate::writer::content_edit::model::ContentPath;

/// The user id an administrative Oak session reports, and froe's default.
pub const DEFAULT_USER: &str = "admin";

/// What a generated value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
        }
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

/// The session's user and clock for one segment, and the log of what it
/// generated.
#[derive(Clone, Debug)]
pub(crate) struct SessionValues {
    user: String,
    now: String,
    log: Vec<GeneratedValue>,
}

impl Default for SessionValues {
    /// The default user and the host clock in UTC.
    fn default() -> Self {
        let now = crate::java::format_iso8601(host_now(), 0)
            .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_owned());
        SessionValues::new(DEFAULT_USER, now)
    }
}

impl SessionValues {
    /// A session of `user` whose clock reads `now`, a stored `DATE` text.
    pub(crate) fn new(user: &str, now: String) -> Self {
        SessionValues {
            user: user.to_owned(),
            now,
            log: Vec::new(),
        }
    }

    fn record(&mut self, path: &ContentPath, property: &str, kind: GeneratedKind, value: &str) {
        self.log.push(GeneratedValue {
            path: path.clone(),
            property: property.to_owned(),
            kind,
            value: value.to_owned(),
        });
    }

    /// Records a value a caller generated itself for `property` of `path`
    /// (an empty `property` for the node's own name).
    pub(crate) fn generated(
        &mut self,
        path: &ContentPath,
        property: &str,
        kind: GeneratedKind,
        value: &str,
    ) {
        self.record(path, property, kind, value);
    }

    /// A fresh random identifier for `property` of `path`.
    pub(crate) fn identifier(&mut self, path: &ContentPath, property: &str) -> Result<String> {
        let identifier = fresh_uuid()?;
        self.record(path, property, GeneratedKind::Identifier, &identifier);
        Ok(identifier)
    }

    /// The session clock's instant (epoch milliseconds) and zone (minutes
    /// east of UTC).
    pub(crate) fn instant(&self) -> (i64, i32) {
        crate::java::parse_with_offset(&self.now).unwrap_or_else(|| (host_now(), 0))
    }

    /// A time the version code takes from the batch's clock
    /// (`write-versioning.md` §5.6) for `property` of `path`, written in the
    /// zone `offset_minutes`; `None` when the instant has no JCR date.
    pub(crate) fn clock_time(
        &mut self,
        path: &ContentPath,
        property: &str,
        milliseconds: i64,
        offset_minutes: i32,
    ) -> Option<String> {
        let text = crate::java::format_iso8601(milliseconds, offset_minutes)?;
        self.record(path, property, GeneratedKind::Time, &text);
        Some(text)
    }

    /// The clock's reading for `property` of `path`.
    pub(crate) fn time(&mut self, path: &ContentPath, property: &str) -> String {
        let now = self.now.clone();
        self.record(path, property, GeneratedKind::Time, &now);
        now
    }

    /// The user id for `property` of `path`.
    pub(crate) fn user(&mut self, path: &ContentPath, property: &str) -> String {
        let user = self.user.clone();
        self.record(path, property, GeneratedKind::User, &user);
        user
    }

    /// A random `seed` for `property` of `path`, drawn as Oak's index
    /// editors draw one: the most significant 64 bits of a fresh version 4
    /// UUID.
    pub(crate) fn seed(&mut self, path: &ContentPath, property: &str) -> Result<i64> {
        let mut bytes = [0u8; 16];
        crate::writer::identifier_generator::random_bytes(&mut bytes)?;
        bytes[6] = (bytes[6] & 0x0F) | 0x40;
        let mut most_significant = [0u8; 8];
        most_significant.copy_from_slice(&bytes[..8]);
        let seed = i64::from_be_bytes(most_significant);
        self.record(path, property, GeneratedKind::Seed, &seed.to_string());
        Ok(seed)
    }

    /// The clock's reading in epoch milliseconds for the `LONG` `property`
    /// of `path`, as `Clock.SIMPLE.getTime()` gives it.
    pub(crate) fn epoch_time(&mut self, path: &ContentPath, property: &str) -> i64 {
        let milliseconds =
            crate::java::parse_epoch_milliseconds(&self.now).unwrap_or_else(host_now);
        self.record(
            path,
            property,
            GeneratedKind::Time,
            &milliseconds.to_string(),
        );
        milliseconds
    }

    /// Records a counter value a commit consolidated.
    pub(crate) fn counter(&mut self, path: &ContentPath, property: &str, value: i64) {
        self.record(path, property, GeneratedKind::Counter, &value.to_string());
    }

    /// Everything generated so far.
    pub(crate) fn take_log(&mut self) -> Vec<GeneratedValue> {
        std::mem::take(&mut self.log)
    }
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
    use super::{parse_now, parse_time_zone};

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
