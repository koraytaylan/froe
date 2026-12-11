//! `java.util.TimeZone` as the legacy calendar sees it: which zone
//! `TimeZone.getTimeZone(id)` answers, and the raw and daylight-saving
//! offsets that zone reports at an instant and for a wall-clock time.
//!
//! The zone data is `zones.tsv`, written by `LegacyDateTimeProbe.java
//! zones` (`tests/fixtures/clean-room/wp11-legacy-datetime/`) from what
//! the pinned image's public API reports: every change of a calendar's
//! `ZONE_OFFSET`/`DST_OFFSET` from 1800 (none precede 1900) to 2100, located to the
//! millisecond, less the trailing changes the zone's yearly rules predict,
//! and those yearly rules (the public `java.time` rules, checked against
//! the legacy zone in 2101–2400) that continue it. The names
//! `getZoneStrings()` lists, used by date parsing, are `zone-names.tsv`
//! from the same probe.
//!
//! Spec: `docs/clean-room/spec-java-legacy-datetime.md` §4. Public
//! references: the Java SE 21 Javadoc of `TimeZone`, `SimpleTimeZone` and
//! `java.time.zone.ZoneOffsetTransitionRule`; IANA tzdb 2025b as the image
//! ships it. Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::days_from_civil;

/// Milliseconds in a second, minute, hour and day.
const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// A recurring yearly transition, as a public `ZoneOffsetTransitionRule`
/// describes it (all offsets in seconds).
#[derive(Clone, Copy, Debug)]
struct Rule {
    /// 1–12.
    month: u32,
    /// The day of the month, or (negative) counted from its end, −1 being
    /// the last day.
    day_indicator: i64,
    /// ISO weekday 1 (Monday) – 7, or 0: the date itself. With a weekday,
    /// the first such day on or after the indicated day (on or before it
    /// for a negative indicator).
    weekday: i64,
    /// Seconds after midnight of the local time; 86 400 is the end of day.
    second_of_day: i64,
    /// What the local time is measured in: `U`TC, `W`all (the offset
    /// before the transition) or `S`tandard time.
    definition: u8,
    standard: i64,
    before: i64,
    after: i64,
}

impl Rule {
    /// The instant (ms) of this rule's transition in `year`.
    fn instant(&self, year: i64) -> i128 {
        let month_start = days_from_civil(year, self.month, 1);
        let next_month = if self.month == 12 {
            days_from_civil(year + 1, 1, 1)
        } else {
            days_from_civil(year, self.month + 1, 1)
        };
        let mut day = if self.day_indicator < 0 {
            next_month + self.day_indicator
        } else {
            month_start + self.day_indicator - 1
        };
        if self.weekday != 0 {
            // ISO weekday of `day`: 1970-01-01 was a Thursday (4).
            let current = (day + 3).rem_euclid(7) + 1;
            if self.day_indicator < 0 {
                day -= (current - self.weekday).rem_euclid(7);
            } else {
                day += (self.weekday - current).rem_euclid(7);
            }
        }
        let offset = match self.definition {
            b'U' => 0,
            b'S' => self.standard,
            _ => self.before,
        };
        let seconds =
            i128::from(day) * 86_400 + i128::from(self.second_of_day) - i128::from(offset);
        seconds * 1000
    }
}

/// A recorded change: its instant (ms) and the raw and DST offsets (ms)
/// from then.
type Change = (i64, i32, i32);

/// One zone's history.
#[derive(Debug)]
struct Table {
    /// `getRawOffset()`, `getDSTSavings()` (ms) and `useDaylightTime()`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the vector tests ask for it")
    )]
    raw: i32,
    savings: i32,
    uses_daylight: bool,
    /// The offsets before the first transition.
    initial: (i32, i32),
    /// Each change: its instant (ms) and the raw and DST offsets from then.
    transitions: Vec<Change>,
    /// The yearly rules that follow the last transition.
    rules: Vec<Rule>,
}

impl Table {
    /// The raw and DST offsets (ms) at `instant`.
    fn offsets_at(&self, instant: i64) -> (i32, i32) {
        let recorded = self
            .transitions
            .partition_point(|&(at, _, _)| at <= instant);
        let last = self.transitions.last().map_or(i64::MIN, |&(at, _, _)| at);
        // Probed: a zone that reports no daylight time today
        // (`useDaylightTime()` false) applies no yearly rule either.
        if self.uses_daylight
            && !self.rules.is_empty()
            && recorded == self.transitions.len()
            && instant > last
            && let Some(offsets) = self.rule_offsets(instant, last)
        {
            return offsets;
        }
        match recorded.checked_sub(1) {
            Some(index) => {
                let (_, raw, dst) = self.transitions[index];
                (raw, dst)
            }
            None => self.initial,
        }
    }

    /// The offsets the yearly rules give at `instant`, if one of their
    /// transitions after `last` precedes it.
    fn rule_offsets(&self, instant: i64, last: i64) -> Option<(i32, i32)> {
        let year = super::date_of_day(instant.div_euclid(DAY)).year;
        self.latest_rule(year, last, |at, _| at <= i128::from(instant))
    }

    /// The offsets after the latest rule transition after `last` that
    /// `reached` accepts, among those of the years around `year`.
    fn latest_rule(
        &self,
        year: i64,
        last: i64,
        reached: impl Fn(i128, &Rule) -> bool,
    ) -> Option<(i32, i32)> {
        let fits = |at: i128| i64::try_from(at).is_ok();
        let mut best: Option<(i128, &Rule)> = None;
        for candidate in [year - 1, year, year + 1] {
            // Probed (the last years of the `long` range): in a year whose
            // transitions do not all fit in a `long`, only the changes back
            // to standard time happen.
            let whole = self.rules.iter().all(|rule| fits(rule.instant(candidate)));
            for rule in &self.rules {
                let at = rule.instant(candidate);
                if fits(at)
                    && (whole || rule.after == rule.standard)
                    && reached(at, rule)
                    && at > i128::from(last)
                    && best.is_none_or(|(found, _)| at > found)
                {
                    best = Some((at, rule));
                }
            }
        }
        let (_, rule) = best?;
        let raw = i32::try_from(rule.standard * SECOND).ok()?;
        let dst = i32::try_from((rule.after - rule.standard) * SECOND).ok()?;
        Some((raw, dst))
    }

    /// See [`TimeZone::offsets_for_wall`].
    fn offsets_for_wall(&self, wall: i64) -> (i32, i32) {
        let wall = i128::from(wall);
        let wall_of = |&(at, raw, dst): &Change| i128::from(at) + i128::from(raw) + i128::from(dst);
        let recorded = self
            .transitions
            .partition_point(|change| wall_of(change) <= wall);
        if self.uses_daylight && !self.rules.is_empty() && recorded == self.transitions.len() {
            let last = self.transitions.last().map_or(i64::MIN, |&(at, _, _)| at);
            if let Some(offsets) = self.rule_offsets_for_wall(wall, last) {
                return offsets;
            }
        }
        match recorded.checked_sub(1) {
            Some(index) => {
                let (_, raw, dst) = self.transitions[index];
                (raw, dst)
            }
            None => self.initial,
        }
    }

    /// [`Table::rule_offsets`] for a wall time.
    fn rule_offsets_for_wall(&self, wall: i128, last: i64) -> Option<(i32, i32)> {
        let day = i64::try_from(wall.div_euclid(i128::from(DAY))).ok()?;
        let year = super::date_of_day(day).year;
        self.latest_rule(year, last, |at, rule| {
            at + i128::from(rule.after) * i128::from(SECOND) <= wall
        })
    }
}

/// Every zone of `zones.tsv`, and the index of each ID.
struct Zones {
    tables: Vec<Table>,
    by_id: HashMap<String, usize>,
}

fn zones() -> &'static Zones {
    static ZONES: OnceLock<Zones> = OnceLock::new();
    ZONES.get_or_init(|| parse_zones(include_str!("zones.tsv")))
}

/// The data rows of a probe output: `(input, result)` per case, unescaped.
pub(super) fn probe_rows(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.starts_with("case_id\t"))
        .map(|line| {
            let mut columns = line.split('\t');
            let _case = columns.next();
            let input = unescape(columns.next().unwrap_or_default());
            let result = unescape(columns.next().unwrap_or_default());
            (input, result)
        })
}

/// The probe's escaping undone: `\\`, `\t`, `\n`, `\r`, `\uXXXX`.
fn unescape(field: &str) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buffer = [0; 2];
            units.extend_from_slice(c.encode_utf16(&mut buffer));
            continue;
        }
        match chars.next() {
            Some('t') => units.push(0x09),
            Some('n') => units.push(0x0A),
            Some('r') => units.push(0x0D),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                units.push(u16::from_str_radix(&hex, 16).expect("zone data: bad \\u escape"));
            }
            Some(other) => units.push(u16::try_from(u32::from(other)).unwrap_or(0xFFFD)),
            None => units.push(u16::from(b'\\')),
        }
    }
    String::from_utf16_lossy(&units)
}

fn number(field: &str) -> i64 {
    field
        .parse()
        .unwrap_or_else(|_| panic!("zones.tsv: bad number {field:?}"))
}

fn seconds_to_millis(field: &str) -> i32 {
    i32::try_from(number(field) * SECOND).expect("zones.tsv: offset out of range")
}

fn parse_zones(text: &str) -> Zones {
    let mut tables: Vec<Table> = Vec::new();
    let mut by_id = HashMap::new();
    for (id, record) in probe_rows(text) {
        if let Some(earlier) = record.strip_prefix('=') {
            let index = by_id[earlier];
            by_id.insert(id, index);
            continue;
        }
        let parts: Vec<&str> = record.split('|').collect();
        assert_eq!(parts.len(), 4, "zones.tsv: bad record for {id}");
        let head: Vec<&str> = parts[0].split(' ').collect();
        let initial: Vec<&str> = parts[1].split(' ').collect();
        let mut transitions = Vec::new();
        let mut at = 0;
        for transition in parts[2].split(',').filter(|part| !part.is_empty()) {
            let values: Vec<&str> = transition.split(' ').collect();
            at += number(values[0]);
            transitions.push((
                at * SECOND,
                seconds_to_millis(values[1]),
                seconds_to_millis(values[2]),
            ));
        }
        let rules = parts[3]
            .split(',')
            .filter(|part| !part.is_empty())
            .map(|rule| {
                let values: Vec<&str> = rule.split(' ').collect();
                Rule {
                    month: u32::try_from(number(values[0])).expect("zones.tsv: month"),
                    day_indicator: number(values[1]),
                    weekday: number(values[2]),
                    second_of_day: number(values[3]),
                    definition: values[4].as_bytes()[0],
                    standard: number(values[5]),
                    before: number(values[6]),
                    after: number(values[7]),
                }
            })
            .collect();
        tables.push(Table {
            raw: seconds_to_millis(head[0]),
            savings: seconds_to_millis(head[1]),
            uses_daylight: head[2] == "1",
            initial: (seconds_to_millis(initial[0]), seconds_to_millis(initial[1])),
            transitions,
            rules,
        });
        by_id.insert(id, tables.len() - 1);
    }
    Zones { tables, by_id }
}

/// What a zone's offsets come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A fixed offset (ms), as `new SimpleTimeZone(offset, id)` or a
    /// custom `GMT±hh:mm` ID.
    Fixed(i32),
    /// An entry of the zone table.
    Table(usize),
}

/// A `java.util.TimeZone`: its ID and offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimeZone {
    id: String,
    kind: Kind,
}

impl TimeZone {
    /// `TimeZone.getTimeZone(id)`: a zone of the image's list, else a
    /// custom `GMT±h[h][[:]mm]` zone, else `GMT`.
    pub(crate) fn get(id: &str) -> Self {
        if let Some(zone) = Self::listed(id) {
            return zone;
        }
        if let Some(offset) = custom_offset(id) {
            return Self::fixed(&custom_id(offset, id.as_bytes()[3] == b'-'), offset);
        }
        Self::listed("GMT").expect("zones.tsv lists GMT")
    }

    /// A zone of the image's `getAvailableIDs()` list, by exact ID.
    pub(crate) fn listed(id: &str) -> Option<Self> {
        zones().by_id.get(id).map(|&index| Self {
            id: id.to_owned(),
            kind: Kind::Table(index),
        })
    }

    /// `new SimpleTimeZone(offset, id)`: a fixed offset (ms) under any ID.
    pub(crate) fn fixed(id: &str, offset: i32) -> Self {
        Self {
            id: id.to_owned(),
            kind: Kind::Fixed(offset),
        }
    }

    /// The image's default zone, `Etc/UTC`.
    pub(crate) fn default_zone() -> Self {
        Self::listed("Etc/UTC").expect("zones.tsv lists Etc/UTC")
    }

    /// `getID()`.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    fn table(&self) -> Option<&'static Table> {
        match self.kind {
            Kind::Table(index) => Some(&zones().tables[index]),
            Kind::Fixed(_) => None,
        }
    }

    /// `getRawOffset()` (ms).
    #[cfg(test)]
    pub(crate) fn raw_offset(&self) -> i32 {
        match self.kind {
            Kind::Fixed(offset) => offset,
            Kind::Table(_) => self.table().map_or(0, |table| table.raw),
        }
    }

    /// `getDSTSavings()` (ms).
    pub(crate) fn dst_savings(&self) -> i32 {
        self.table().map_or(0, |table| table.savings)
    }

    /// `useDaylightTime()`.
    #[cfg(test)]
    pub(crate) fn uses_daylight_time(&self) -> bool {
        self.table().is_some_and(|table| table.uses_daylight)
    }

    /// The raw and DST offsets (ms) in effect at `instant`, as a calendar's
    /// `ZONE_OFFSET` and `DST_OFFSET` report them.
    pub(crate) fn offsets_at(&self, instant: i64) -> (i32, i32) {
        match self.kind {
            Kind::Fixed(offset) => (offset, 0),
            Kind::Table(_) => self
                .table()
                .map_or((0, 0), |table| table.offsets_at(instant)),
        }
    }

    /// The raw and DST offsets (ms) the calendar uses for the local
    /// wall-clock time `wall` (milliseconds of a clock without offset).
    ///
    /// Probed (`wall-*.tsv.gz`): the offsets of the last change whose own
    /// wall time (its instant plus its new offsets) is at or before
    /// `wall`. A wall time in a gap so reads with the offsets before the
    /// change, one in an overlap with those after it.
    pub(crate) fn offsets_for_wall(&self, wall: i64) -> (i32, i32) {
        match self.table() {
            Some(table) => table.offsets_for_wall(wall),
            None => self.offsets_at(wall),
        }
    }
}

/// The offset (ms) of a custom ID `GMT` + sign + `h`, `hh`, `hmm`, `hhmm`,
/// `h:mm` or `hh:mm` (ASCII digits, hours ≤ 23, minutes ≤ 59).
fn custom_offset(id: &str) -> Option<i32> {
    let rest = id.strip_prefix("GMT")?;
    let (negative, digits) = match rest.as_bytes().first()? {
        b'+' => (false, &rest[1..]),
        b'-' => (true, &rest[1..]),
        _ => return None,
    };
    let bytes = digits.as_bytes();
    let all_digits = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let value = |part: &[u8]| {
        part.iter()
            .fold(0_i32, |sum, digit| sum * 10 + i32::from(digit - b'0'))
    };
    let (hours, minutes) = if let Some(colon) = bytes.iter().position(|&byte| byte == b':') {
        let (hours, minutes) = (&bytes[..colon], &bytes[colon + 1..]);
        if !(1..=2).contains(&hours.len()) || minutes.len() != 2 {
            return None;
        }
        if !all_digits(hours) || !all_digits(minutes) {
            return None;
        }
        (value(hours), value(minutes))
    } else {
        if !all_digits(bytes) {
            return None;
        }
        match bytes.len() {
            1 | 2 => (value(bytes), 0),
            3 | 4 => (
                value(&bytes[..bytes.len() - 2]),
                value(&bytes[bytes.len() - 2..]),
            ),
            _ => return None,
        }
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    let offset = (hours * 60 + minutes) * 60_000;
    Some(if negative { -offset } else { offset })
}

/// The normalized custom ID, `GMT±hh:mm`.
fn custom_id(offset: i32, negative: bool) -> String {
    let minutes = offset.unsigned_abs() / 60_000;
    let sign = if negative { '-' } else { '+' };
    format!("GMT{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

impl TimeZone {
    /// The offsets before the first recorded change, and every recorded
    /// change (instant, raw, DST), for the probe comparisons.
    #[cfg(test)]
    pub(crate) fn recorded(&self) -> ((i32, i32), Vec<Change>) {
        self.table()
            .map_or(((self.raw_offset(), 0), Vec::new()), |table| {
                (table.initial, table.transitions.clone())
            })
    }
}

/// Every listed ID, in the table's order.
#[cfg(test)]
pub(crate) fn listed_ids() -> Vec<String> {
    probe_rows(include_str!("zones.tsv"))
        .map(|(id, _)| id)
        .collect()
}
