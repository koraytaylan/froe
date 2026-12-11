//! `java.util.GregorianCalendar` field arithmetic as froe's date parsers
//! drive it: a calendar is cleared, some fields are set, and the instant
//! is read back (`getTimeInMillis`), leniently or not; and the fields of
//! an instant in a zone.
//!
//! The calendar is the default hybrid one: Julian before 1582-10-15,
//! Gregorian from then on (`super::date_of_day`). Behaviour pinned by
//! `LegacyDateTimeProbe.java compute`, `compute-grid` and `compute-fuzz`
//! (`tests/fixtures/clean-room/wp11-legacy-datetime/`).
//!
//! Scope: the fields `ERA`, `YEAR`, `MONTH`, `DAY_OF_MONTH`,
//! `DAY_OF_WEEK` (only together with `DAY_OF_MONTH`, where it never moves
//! the date), `AM_PM`, `HOUR`, `HOUR_OF_DAY`, `MINUTE`, `SECOND`,
//! `MILLISECOND`, `ZONE_OFFSET` and `DST_OFFSET`; no week fields, no
//! `add`/`roll`.
//!
//! Spec: `docs/clean-room/spec-java-legacy-datetime.md` §3. Public
//! references: the Java SE 21 Javadoc of `Calendar` (fields, leniency,
//! "Calendar Fields Resolution") and `GregorianCalendar` (cutover, Julian
//! leap years, minimum and maximum field values). Written clean-room; no
//! JDK or prior-port source consulted.

use super::time_zone::TimeZone;
use super::{CUTOVER_DAY, date_of_day, gregorian_month_start};

/// Milliseconds in a day.
const DAY: i64 = 86_400_000;
/// The year of the Julian/Gregorian cutover (1582-10-15).
const CUTOVER_YEAR: i64 = 1582;

/// The calendar fields froe sets, in the order of their public
/// `Calendar` constants (which is also the order the calendar checks and
/// reports them in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Era,
    Year,
    Month,
    DayOfMonth,
    DayOfWeek,
    AmPm,
    Hour,
    HourOfDay,
    Minute,
    Second,
    Millisecond,
    ZoneOffset,
    DstOffset,
}

/// Every field, in order.
const FIELDS: [Field; 13] = [
    Field::Era,
    Field::Year,
    Field::Month,
    Field::DayOfMonth,
    Field::DayOfWeek,
    Field::AmPm,
    Field::Hour,
    Field::HourOfDay,
    Field::Minute,
    Field::Second,
    Field::Millisecond,
    Field::ZoneOffset,
    Field::DstOffset,
];

impl Field {
    /// The field's position in the calendar's arrays.
    fn slot(self) -> usize {
        self as usize
    }

    /// The `Calendar` constant's name, as exception messages spell it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Era => "ERA",
            Self::Year => "YEAR",
            Self::Month => "MONTH",
            Self::DayOfMonth => "DAY_OF_MONTH",
            Self::DayOfWeek => "DAY_OF_WEEK",
            Self::AmPm => "AM_PM",
            Self::Hour => "HOUR",
            Self::HourOfDay => "HOUR_OF_DAY",
            Self::Minute => "MINUTE",
            Self::Second => "SECOND",
            Self::Millisecond => "MILLISECOND",
            Self::ZoneOffset => "ZONE_OFFSET",
            Self::DstOffset => "DST_OFFSET",
        }
    }

    /// `getMinimum`/`getMaximum`: the values a non-lenient calendar accepts.
    fn range(self) -> (i32, i32) {
        match self {
            Self::Era | Self::AmPm => (0, 1),
            Self::Year => (1, 292_278_994),
            Self::Month | Self::Hour => (0, 11),
            Self::DayOfMonth => (1, 31),
            Self::DayOfWeek => (1, 7),
            Self::HourOfDay => (0, 23),
            Self::Minute | Self::Second => (0, 59),
            Self::Millisecond => (0, 999),
            Self::ZoneOffset => (-13 * 3_600_000, 14 * 3_600_000),
            Self::DstOffset => (0, 2 * 3_600_000),
        }
    }

    /// The field's value in a set of fields.
    fn of(self, fields: &Fields) -> i32 {
        match self {
            Self::Era => fields.era,
            Self::Year => fields.year,
            Self::Month => fields.month,
            Self::DayOfMonth => fields.day_of_month,
            Self::DayOfWeek => fields.day_of_week,
            Self::AmPm => i32::from(fields.hour_of_day >= 12),
            Self::Hour => fields.hour_of_day % 12,
            Self::HourOfDay => fields.hour_of_day,
            Self::Minute => fields.minute,
            Self::Second => fields.second,
            Self::Millisecond => fields.millisecond,
            Self::ZoneOffset => fields.zone_offset,
            Self::DstOffset => fields.dst_offset,
        }
    }
}

/// Why a calendar has no instant: the `IllegalArgumentException` message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CalendarError(pub(crate) String);

/// The calendar fields of an instant in a zone, as `Calendar.get` reads
/// them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fields {
    /// 0 (BC) or 1 (AD).
    pub(crate) era: i32,
    /// The year of the era (1 BC is 1).
    pub(crate) year: i32,
    /// 0-based.
    pub(crate) month: i32,
    pub(crate) day_of_month: i32,
    /// 1 (Sunday) – 7.
    pub(crate) day_of_week: i32,
    pub(crate) hour_of_day: i32,
    pub(crate) minute: i32,
    pub(crate) second: i32,
    pub(crate) millisecond: i32,
    pub(crate) zone_offset: i32,
    pub(crate) dst_offset: i32,
}

/// The fields of `instant` read with the given offsets (ms).
pub(crate) fn fields_with_offsets(instant: i64, zone_offset: i32, dst_offset: i32) -> Fields {
    // Probed: the offsets add in 32 bits; the local time does not wrap at
    // the ends of the `long` range.
    let local = i128::from(instant) + i128::from(zone_offset.wrapping_add(dst_offset));
    let day = i64::try_from(local.div_euclid(i128::from(DAY))).unwrap_or(0);
    let of_day = i64::try_from(local.rem_euclid(i128::from(DAY))).unwrap_or(0);
    let date = date_of_day(day);
    let (era, year) = if date.year > 0 {
        (1, date.year)
    } else {
        (0, 1 - date.year)
    };
    Fields {
        era,
        year: i32::try_from(year).unwrap_or(i32::MAX),
        month: i32::try_from(date.month).unwrap_or(1) - 1,
        day_of_month: i32::try_from(date.day).unwrap_or(1),
        day_of_week: i32::try_from((day + 4).rem_euclid(7) + 1).unwrap_or(1),
        hour_of_day: i32::try_from(of_day / 3_600_000).unwrap_or(0),
        minute: i32::try_from(of_day / 60_000 % 60).unwrap_or(0),
        second: i32::try_from(of_day / 1000 % 60).unwrap_or(0),
        millisecond: i32::try_from(of_day % 1000).unwrap_or(0),
        zone_offset,
        dst_offset,
    }
}

/// The fields of `instant` in `zone`.
pub(crate) fn fields_at(instant: i64, zone: &TimeZone) -> Fields {
    let (raw, dst) = zone.offsets_at(instant);
    fields_with_offsets(instant, raw, dst)
}

/// Days from 1970-01-01 to the first of `month` (0-based, 0–11) of the
/// proleptic Julian `year` (astronomical numbering).
fn julian_month_start(year: i64, month: i64) -> i64 {
    const BEFORE: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let previous = year - 1;
    let leap_day = i64::from(year.rem_euclid(4) == 0 && month > 1);
    // Julian 0001-01-01 is 719 164 days before 1970-01-01.
    -719_164
        + 365 * previous
        + previous.div_euclid(4)
        + BEFORE[usize::try_from(month).unwrap_or(0)]
        + leap_day
}

/// A cleared calendar with some fields set.
#[derive(Clone, Debug)]
pub(crate) struct Calendar {
    zone: TimeZone,
    lenient: bool,
    values: [i32; 13],
    /// 0: unset; otherwise the order in which the field was last set.
    set_order: [u32; 13],
    next_set_order: u32,
}

impl Calendar {
    /// `new GregorianCalendar(zone)` after `clear()` and `setLenient`.
    pub(crate) fn new(zone: TimeZone, lenient: bool) -> Self {
        Self {
            zone,
            lenient,
            values: [0; 13],
            set_order: [0; 13],
            next_set_order: 1,
        }
    }

    /// `set(field, value)`.
    pub(crate) fn set(&mut self, field: Field, value: i32) {
        self.values[field.slot()] = value;
        self.set_order[field.slot()] = self.next_set_order;
        self.next_set_order += 1;
    }

    /// The calendar's zone.
    pub(crate) fn zone(&self) -> &TimeZone {
        &self.zone
    }

    /// `setTimeZone(zone)`.
    pub(crate) fn set_zone(&mut self, zone: TimeZone) {
        self.zone = zone;
    }

    fn is_set(&self, field: Field) -> bool {
        self.set_order[field.slot()] != 0
    }

    fn get(&self, field: Field) -> i32 {
        self.values[field.slot()]
    }

    /// `getTimeInMillis()`: the instant the set fields denote.
    pub(crate) fn time(&self) -> Result<i64, CalendarError> {
        self.time_and_offsets().map(|(instant, _, _)| instant)
    }

    /// The instant and the zone and DST offsets its fields read back with.
    pub(crate) fn time_and_offsets(&self) -> Result<(i64, i32, i32), CalendarError> {
        if !self.lenient {
            for field in FIELDS {
                let (low, high) = field.range();
                if self.is_set(field) && !(low..=high).contains(&self.get(field)) {
                    return Err(CalendarError(field.name().to_owned()));
                }
            }
        }
        let (instant, zone_offset, dst_offset) = self.compute()?;
        // Probed: the fields read back with the offsets as set, else with
        // the zone's offsets at the instant (so a wall time in a DST gap
        // reads back moved, which non-lenient validation rejects).
        let (raw, dst) = self.zone.offsets_at(instant);
        let zone_offset = if self.is_set(Field::ZoneOffset) {
            zone_offset
        } else {
            raw
        };
        let dst_offset = if self.is_set(Field::DstOffset) {
            dst_offset
        } else {
            dst
        };
        if !self.lenient {
            let fields = fields_with_offsets(instant, zone_offset, dst_offset);
            for field in FIELDS {
                if self.is_set(field) && field.of(&fields) != self.get(field) {
                    return Err(CalendarError(format!(
                        "{}: {} -> {}",
                        field.name(),
                        self.get(field),
                        field.of(&fields)
                    )));
                }
            }
        }
        Ok((instant, zone_offset, dst_offset))
    }

    /// The hour of the day the hour fields resolve to: `HOUR_OF_DAY` when
    /// it was set more recently than both `HOUR` and `AM_PM` were (an
    /// incomplete pair counts as never set), else `HOUR + 12 × AM_PM`.
    fn hour(&self) -> i64 {
        let pair = if self.is_set(Field::Hour) && self.is_set(Field::AmPm) {
            self.set_order[Field::Hour.slot()].max(self.set_order[Field::AmPm.slot()])
        } else {
            0
        };
        if self.set_order[Field::HourOfDay.slot()] > pair {
            i64::from(self.get(Field::HourOfDay))
        } else {
            // Probed: `12 × AM_PM` wraps in 32 bits, the sum does not.
            i64::from(self.get(Field::Hour)) + i64::from(self.get(Field::AmPm).wrapping_mul(12))
        }
    }

    /// The day `DAY_OF_WEEK` names without a day of the month: that
    /// weekday on or before the 7th, i.e. its first occurrence in the
    /// month (probed). `first` is the day number of the 1st plus `carry`
    /// whole days of time-of-day overflow. Probed for extreme values:
    /// `DAY_OF_WEEK − 1` wraps in 32 bits, the rest does not.
    fn week_based(&self, first: i64, carry: i64) -> i64 {
        let seventh = first - carry + 6;
        let weekday_index = i64::from(self.get(Field::DayOfWeek).wrapping_sub(1));
        // Day 0, 1970-01-01, was a Thursday: index 4 counting Sunday as 0.
        seventh - (seventh + 4 - weekday_index).rem_euclid(7) + carry
    }

    /// The instant and the zone and DST offsets used for it.
    fn compute(&self) -> Result<(i64, i32, i32), CalendarError> {
        let year = if self.is_set(Field::Year) {
            i64::from(self.get(Field::Year))
        } else {
            1970
        };
        let year = if self.is_set(Field::Era) {
            match self.get(Field::Era) {
                0 => 1 - year,
                1 => year,
                _ => return Err(CalendarError("Invalid era".to_owned())),
            }
        } else {
            year
        };
        // Probed: a year set before the cutover year stays Julian whatever
        // the month carries into it; later years choose by date.
        let year_as_set = year;
        let month = i64::from(self.get(Field::Month));
        // Probed: the year (`1 − YEAR` for BC included) and the months
        // carried into it add as `int`s, wrapping.
        #[allow(
            clippy::cast_possible_truncation,
            reason = "probed: only the low 32 bits of the year count"
        )]
        let year =
            i64::from((year as i32).wrapping_add(i32::try_from(month.div_euclid(12)).unwrap_or(0)));
        let month = month.rem_euclid(12);
        let time_of_day = ((self.hour() * 60 + i64::from(self.get(Field::Minute))) * 60
            + i64::from(self.get(Field::Second)))
            * 1000
            + i64::from(self.get(Field::Millisecond));
        // Probed: whole days of time-of-day overflow move the day of the
        // month before the Julian/Gregorian choice is made.
        let day = if self.is_set(Field::DayOfMonth) {
            i64::from(self.get(Field::DayOfMonth))
        } else {
            1
        } + time_of_day.div_euclid(DAY);
        let gregorian = gregorian_month_start(year, month) + day - 1;
        let julian = julian_month_start(year, month) + day - 1;
        let day_number = if year_as_set < CUTOVER_YEAR {
            julian
        } else if gregorian >= CUTOVER_DAY {
            gregorian
        } else if julian < CUTOVER_DAY || self.lenient {
            julian
        } else {
            return Err(CalendarError("the specified date doesn't exist".to_owned()));
        };
        let day_number = if self.is_set(Field::DayOfWeek) && !self.is_set(Field::DayOfMonth) {
            let resolved = self.week_based(day_number, time_of_day.div_euclid(DAY));
            // Probed (October 1582): a weekday counted on the Julian side
            // that lands past the cutover is a missing date when strict.
            if !self.lenient
                && year_as_set >= CUTOVER_YEAR
                && gregorian < CUTOVER_DAY
                && resolved >= CUTOVER_DAY
            {
                return Err(CalendarError("the specified date doesn't exist".to_owned()));
            }
            resolved
        } else {
            day_number
        };
        let wall = day_number
            .wrapping_mul(DAY)
            .wrapping_add(time_of_day.rem_euclid(DAY));
        let (zone_offset, dst_offset) = match (
            self.is_set(Field::ZoneOffset),
            self.is_set(Field::DstOffset),
        ) {
            (true, true) => (self.get(Field::ZoneOffset), self.get(Field::DstOffset)),
            (zone_set, dst_set) => {
                let (raw, dst) = self.zone.offsets_for_wall(wall);
                (
                    if zone_set {
                        self.get(Field::ZoneOffset)
                    } else {
                        raw
                    },
                    if dst_set {
                        self.get(Field::DstOffset)
                    } else {
                        dst
                    },
                )
            }
        };
        // Probed: the two offsets add in 32 bits.
        let instant = wall.wrapping_sub(i64::from(zone_offset.wrapping_add(dst_offset)));
        Ok((instant, zone_offset, dst_offset))
    }
}
