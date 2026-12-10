//! `java.util.TimeZone` as JDK 21.0.10 resolves it: `TimeZone.getTimeZone`
//! over the image's `tzdb.dat` (`sun.util.calendar.ZoneInfo`, with its
//! last `SimpleTimeZone` rule past the transition table), the custom
//! `GMT±hh:mm` zones, and the `GMT` fallback; plus `SimpleTimeZone`s with a
//! fixed offset.
//!
//! `zones.txt` is the image's tables, dumped by
//! `tests/fixtures/tika/generator/TzDump.java` and compacted by
//! `compact_zones.py`: one line per distinct `ZoneInfo` (raw offset, DST
//! savings, whether the GMT offset changes, offsets, last-rule parameters,
//! transitions), then one line per ID naming its table.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Milliseconds in a day.
const DAY: i64 = 86_400_000;
/// Days from 0001-01-01 (Gregorian, fixed day 1) to 1970-01-01.
const EPOCH_OFFSET: i64 = 719_163;

/// `SimpleTimeZone`'s rule modes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `DOM_MODE`: a fixed day of the month.
    DayOfMonth,
    /// `DOW_IN_MONTH_MODE`: the nth weekday of the month.
    WeekdayInMonth,
    /// `DOW_GE_DOM_MODE`: the weekday on or after a day.
    WeekdayOnOrAfter,
    /// `DOW_LE_DOM_MODE`: the weekday on or before a day.
    WeekdayOnOrBefore,
}

/// One end of a `SimpleTimeZone` daylight rule, decoded as
/// `decodeStartRule` / `decodeEndRule` decode it.
#[derive(Clone, Copy)]
struct Rule {
    /// The month (0-based).
    month: i32,
    /// The day, as the mode reads it.
    day: i32,
    /// The day of the week (1 = Sunday), or 0.
    day_of_week: i32,
    /// The time of day in milliseconds.
    time: i32,
    /// `WALL_TIME` (0), `STANDARD_TIME` (1) or `UTC_TIME` (2).
    time_mode: i32,
    /// How the day is read.
    mode: Mode,
}

impl Rule {
    /// `decodeStartRule`'s mode for raw `day` and `day_of_week`.
    fn decode(month: i32, day: i32, day_of_week: i32, time: i32, time_mode: i32) -> Self {
        let (mode, day, day_of_week) = if day_of_week == 0 {
            (Mode::DayOfMonth, day, day_of_week)
        } else if day_of_week > 0 {
            (Mode::WeekdayInMonth, day, day_of_week)
        } else if day > 0 {
            (Mode::WeekdayOnOrAfter, day, -day_of_week)
        } else {
            (Mode::WeekdayOnOrBefore, -day, -day_of_week)
        };
        Self {
            month,
            day,
            day_of_week,
            time,
            time_mode,
            mode,
        }
    }
}

/// The `SimpleTimeZone` `ZoneInfo.getLastRuleInstance` builds.
struct LastRule {
    /// The raw offset.
    raw: i32,
    /// The daylight saving.
    savings: i32,
    /// When daylight time starts.
    start: Rule,
    /// When it ends.
    end: Rule,
}

/// A `ZoneInfo` table.
pub(crate) struct ZoneInfo {
    /// `rawOffset`.
    raw: i32,
    /// `dstSavings`.
    savings: i32,
    /// `offsets`.
    offsets: Vec<i32>,
    /// Each transition's UTC time in milliseconds, DST offset index and
    /// offset index.
    transitions: Vec<(i64, usize, usize)>,
    /// The last rule, where there is one.
    last_rule: Option<LastRule>,
}

/// A time zone.
#[derive(Clone)]
pub(crate) enum Zone {
    /// A table zone with its ID.
    Info(String, &'static ZoneInfo),
    /// A zone with one fixed offset: a `SimpleTimeZone` without daylight
    /// time, or a custom `ZoneInfo`.
    Fixed(String, i32),
}

/// Days from 1970-01-01 to the first of `month` (1-based) of a proleptic
/// Gregorian `year`, plus `day - 1`.
fn gregorian_day(year: i64, month: i64, day: i64) -> i64 {
    super::gregorian_month_start(year, month - 1) + day - 1
}

/// The proleptic Gregorian `(year, month, day)` of a day since 1970.
fn gregorian_date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `BaseCalendar.getDayOfWeekDateOnOrBefore` over fixed days.
fn weekday_on_or_before(fixed: i64, day_of_week: i32) -> i64 {
    fixed - (fixed - i64::from(day_of_week - 1)).rem_euclid(7)
}

/// The days in a Gregorian month.
fn month_length(year: i64, month: i64) -> i64 {
    gregorian_day(year, month + 1, 1) - gregorian_day(year, month, 1)
}

impl LastRule {
    /// `getTransition`: the UTC time the rule names in `year`.
    fn transition(rule: Rule, year: i64, time_of_day: i64) -> i64 {
        let month = i64::from(rule.month) + 1;
        let fixed = match rule.mode {
            Mode::DayOfMonth => gregorian_day(year, month, i64::from(rule.day)) + EPOCH_OFFSET,
            Mode::WeekdayInMonth => {
                let base = if rule.day < 0 {
                    gregorian_day(year, month, month_length(year, month))
                } else {
                    gregorian_day(year, month, 1)
                } + EPOCH_OFFSET;
                nth_weekday(rule.day, rule.day_of_week, base)
            }
            Mode::WeekdayOnOrAfter => nth_weekday(
                1,
                rule.day_of_week,
                gregorian_day(year, month, i64::from(rule.day)) + EPOCH_OFFSET,
            ),
            Mode::WeekdayOnOrBefore => nth_weekday(
                -1,
                rule.day_of_week,
                gregorian_day(year, month, i64::from(rule.day)) + EPOCH_OFFSET,
            ),
        };
        (fixed - EPOCH_OFFSET) * DAY + time_of_day
    }

    /// `getStart`.
    fn start(&self, year: i64) -> i64 {
        let mut time = i64::from(self.start.time);
        if self.start.time_mode != 2 {
            time -= i64::from(self.raw);
        }
        Self::transition(self.start, year, time)
    }

    /// `getEnd`.
    fn end(&self, year: i64) -> i64 {
        let mut time = i64::from(self.end.time);
        if self.end.time_mode != 2 {
            time -= i64::from(self.raw);
        }
        if self.end.time_mode == 0 {
            time -= i64::from(self.savings);
        }
        Self::transition(self.end, year, time)
    }

    /// `SimpleTimeZone.getOffset(long)` (the rule applies past 2037, so
    /// in the Gregorian calendar).
    fn offset(&self, date: i64) -> i32 {
        let local = date + i64::from(self.raw);
        let (year, _, _) = gregorian_date(local.div_euclid(DAY));
        let mut offset = self.raw;
        let (mut start, mut end) = (self.start(year), self.end(year));
        if start <= end {
            if date >= start && date < end {
                offset += self.savings;
            }
        } else if date < end {
            start = self.start(year - 1);
            if date >= start {
                offset += self.savings;
            }
        } else if date >= start {
            end = self.end(year + 1);
            if date < end {
                offset += self.savings;
            }
        }
        offset
    }
}

/// `getNthDayOfWeek(nth, dayOfWeek, date)` over fixed days.
fn nth_weekday(nth: i32, day_of_week: i32, fixed: i64) -> i64 {
    if nth > 0 {
        7 * i64::from(nth) + weekday_on_or_before(fixed - 1, day_of_week)
    } else {
        7 * i64::from(nth) + weekday_on_or_before(fixed + 7, day_of_week)
    }
}

/// How `getOffsets` reads its date.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TimeType {
    /// `UTC_TIME`.
    Utc,
    /// `WALL_TIME`.
    Wall,
}

impl ZoneInfo {
    /// `getTransitionIndex`.
    fn transition_index(&self, date: i64, kind: TimeType) -> usize {
        let (mut low, mut high) = (0_i64, self.transitions.len() as i64 - 1);
        while low <= high {
            let mid = i64::midpoint(low, high);
            let (time, _, offset) = self.transitions[mid as usize];
            let mut value = time;
            if kind != TimeType::Utc {
                value += i64::from(self.offsets[offset]);
            }
            match value.cmp(&date) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid - 1,
                std::cmp::Ordering::Equal => return mid as usize,
            }
        }
        if low as usize >= self.transitions.len() {
            return low as usize;
        }
        // `low - 1`, with -1 for "before the table".
        (low - 1).max(-1) as usize
    }

    /// The `(raw, dst)` offsets of one transition.
    fn split(&self, dst: usize, offset: usize) -> (i32, i32) {
        let total = self.offsets[offset];
        let save = if dst == 0 { 0 } else { self.offsets[dst] };
        (total - save, save)
    }

    /// `getOffsets(date, offsets, type)`.
    fn offsets_at(&self, date: i64, kind: TimeType) -> (i32, i32) {
        if self.transitions.is_empty() {
            return (self.raw, 0);
        }
        let index = self.transition_index(date, kind);
        if index == usize::MAX {
            return (self.raw, 0);
        }
        if index < self.transitions.len() {
            let (_, dst, offset) = self.transitions[index];
            return self.split(dst, offset);
        }
        if let Some(rule) = &self.last_rule {
            let mut msec = date;
            if kind != TimeType::Utc {
                msec -= i64::from(self.raw);
            }
            let mut dst = rule.offset(msec) - self.raw;
            if dst > 0 && rule.offset(msec - i64::from(dst)) == rule.raw && kind == TimeType::Wall {
                dst = 0;
            }
            return (rule.raw, dst);
        }
        let (_, dst, offset) = self.transitions[self.transitions.len() - 1];
        self.split(dst, offset)
    }
}

impl Zone {
    /// `getID()`.
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Info(id, _) | Self::Fixed(id, _) => id,
        }
    }

    /// `ZONE_OFFSET` and `DST_OFFSET` at a UTC time.
    pub(crate) fn offsets(&self, utc: i64) -> (i32, i32) {
        match self {
            Self::Info(_, info) => info.offsets_at(utc, TimeType::Utc),
            Self::Fixed(_, raw) => (*raw, 0),
        }
    }

    /// What `GregorianCalendar.computeTime` subtracts from local `wall`
    /// time: `ZoneInfo.getOffsetsByWall`, or a fixed zone's offset.
    pub(crate) fn offsets_by_wall(&self, wall: i64) -> (i32, i32) {
        match self {
            Self::Info(_, info) => info.offsets_at(wall, TimeType::Wall),
            Self::Fixed(_, raw) => (*raw, 0),
        }
    }

    /// `getDSTSavings()`.
    pub(crate) fn dst_savings(&self) -> i32 {
        match self {
            Self::Info(_, info) => info.savings,
            Self::Fixed(..) => 0,
        }
    }
}

/// The image's tables by zone ID.
fn tables() -> &'static HashMap<&'static str, &'static ZoneInfo> {
    static TABLES: OnceLock<HashMap<&'static str, &'static ZoneInfo>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut infos: HashMap<&str, &'static ZoneInfo> = HashMap::new();
        let mut ids = HashMap::new();
        for line in include_str!("zones.txt").lines() {
            if let Some(body) = line.strip_prefix('=') {
                let mut parts = body.split('\t');
                let mut next = || parts.next().unwrap_or_default();
                let name = next();
                let info: &'static ZoneInfo = Box::leak(Box::new(parse_info(
                    next(),
                    next(),
                    next(),
                    next(),
                    next(),
                    next(),
                )));
                infos.insert(name, info);
            } else if let Some((id, name)) = line.split_once('\t')
                && let Some(info) = infos.get(name)
            {
                ids.insert(id, *info);
            }
        }
        ids
    })
}

/// One `zones.txt` table.
fn parse_info(
    raw: &str,
    savings: &str,
    _changes: &str,
    offsets: &str,
    params: &str,
    transitions: &str,
) -> ZoneInfo {
    let numbers = |text: &str| -> Vec<i32> {
        text.split(',')
            .filter(|item| !item.is_empty())
            .map(|item| item.parse().unwrap_or_default())
            .collect()
    };
    let raw: i32 = raw.parse().unwrap_or_default();
    let savings: i32 = savings.parse().unwrap_or_default();
    let mut time = 0_i64;
    let transitions = transitions
        .split(' ')
        .filter(|item| !item.is_empty())
        .map(|item| {
            let (delta, indices) = item.split_at(item.len() - 2);
            time += i64::from_str_radix(delta, 36).unwrap_or_default();
            let indices = usize::from_str_radix(indices, 16).unwrap_or_default();
            (time * 1000, indices >> 4, indices & 0xF)
        })
        .collect();
    let params = numbers(params);
    let last_rule = match params.as_slice() {
        [sm, sd, sw, st, em, ed, ew, et] => Some((*sm, *sd, *sw, *st, 0, *em, *ed, *ew, *et, 0)),
        [sm, sd, sw, st, sk, em, ed, ew, et, ek] => {
            Some((*sm, *sd, *sw, *st, *sk, *em, *ed, *ew, *et, *ek))
        }
        _ => None,
    }
    .map(|(sm, sd, sw, st, sk, em, ed, ew, et, ek)| LastRule {
        raw,
        savings,
        start: Rule::decode(sm, sd, sw, st, sk),
        end: Rule::decode(em, ed, ew, et, ek),
    });
    ZoneInfo {
        raw,
        savings,
        offsets: numbers(offsets),
        transitions,
        last_rule,
    }
}

/// `ZoneInfo.getTimeZone(id)`: a zone of the tables.
pub(crate) fn zone_info(id: &str) -> Option<Zone> {
    tables().get(id).map(|info| Zone::Info(id.to_owned(), info))
}

/// `TimeZone.getTimeZone(id)`: the table zone, else a custom `GMT±h[h][[:]mm]`
/// zone, else `GMT`.
pub(crate) fn time_zone(id: &str) -> Zone {
    zone_info(id)
        .or_else(|| custom_zone(id))
        .unwrap_or_else(|| Zone::Fixed("GMT".to_owned(), 0))
}

/// `TimeZone.parseCustomTimeZone`.
fn custom_zone(id: &str) -> Option<Zone> {
    let units: Vec<u16> = id.encode_utf16().collect();
    if units.len() < 5 || !id.starts_with("GMT") {
        return None;
    }
    let negative = match units[3] {
        0x2D => true,
        0x2B => false,
        _ => return None,
    };
    let (mut hours, mut number, mut delimiters, mut length) = (0_i32, 0_i32, 0, 0);
    for &unit in &units[4..] {
        if unit == u16::from(b':') {
            if delimiters > 0 || length > 2 {
                return None;
            }
            hours = number;
            delimiters += 1;
            number = 0;
            length = 0;
            continue;
        }
        if !(0x30..=0x39).contains(&unit) {
            return None;
        }
        number = number.wrapping_mul(10).wrapping_add(i32::from(unit - 0x30));
        length += 1;
    }
    if delimiters == 0 {
        if length <= 2 {
            hours = number;
            number = 0;
        } else {
            hours = number / 100;
            number %= 100;
        }
    } else if length != 2 {
        return None;
    }
    if hours > 23 || number > 59 {
        return None;
    }
    let offset = (hours * 60 + number) * 60 * 1000;
    let sign = if negative { '-' } else { '+' };
    if offset == 0 {
        return Some(Zone::Fixed(format!("GMT{sign}00:00"), 0));
    }
    Some(Zone::Fixed(
        format!("GMT{sign}{hours:02}:{number:02}"),
        if negative { -offset } else { offset },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2001-02-03T04:05:06Z and 2001-07-03T04:05:06Z.
    const WINTER: i64 = 981_173_106_000;
    const SUMMER: i64 = 994_133_106_000;

    #[test]
    fn table_zones_follow_the_images_rules() {
        let york = zone_info("America/New_York").unwrap();
        assert_eq!(york.offsets(WINTER), (-18_000_000, 0));
        assert_eq!(york.offsets(SUMMER), (-18_000_000, 3_600_000));
        // Past the table, the last rule (2100-07-01 is in daylight time).
        assert_eq!(york.offsets(4_118_083_200_000), (-18_000_000, 3_600_000));
        assert_eq!(york.offsets(4_102_444_800_000), (-18_000_000, 0));
        // Before the table: the last raw offset, not local mean time.
        assert_eq!(york.offsets(-10_000_000_000_000), (-18_000_000, 0));
        let howe = zone_info("Australia/Lord_Howe").unwrap();
        // Lord Howe saves half an hour.
        assert_eq!(howe.offsets(WINTER), (37_800_000, 1_800_000));
        assert_eq!(howe.offsets(SUMMER), (37_800_000, 0));
        assert!(zone_info("est").is_none());
    }

    #[test]
    fn custom_and_fallback_zones() {
        assert_eq!(time_zone("GMT+5").id(), "GMT+05:00");
        assert_eq!(time_zone("GMT+5").offsets(0), (18_000_000, 0));
        assert_eq!(time_zone("GMT-0").id(), "GMT-00:00");
        assert_eq!(time_zone("GMT-0530").offsets(0), (-19_800_000, 0));
        assert_eq!(time_zone("Z").id(), "GMT");
        assert_eq!(time_zone("GMT+24").id(), "GMT");
        assert_eq!(time_zone("GMT0").id(), "GMT0");
    }
}
