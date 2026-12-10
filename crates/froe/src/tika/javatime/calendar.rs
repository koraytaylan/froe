//! `java.util.GregorianCalendar`'s field arithmetic as date parsers drive
//! it: fields set in order (`set`, `CalendarBuilder.establish`), then
//! `computeTime` — `selectFields`, the hybrid Julian/Gregorian fixed date,
//! the zone's offsets — and, for a calendar that is not lenient, the range
//! check before and the round trip through `computeFields` after.
//! Arithmetic wraps where Java's `int` and `long` wrap.

use super::zone::Zone;

/// `Calendar.ERA`.
pub(crate) const ERA: usize = 0;
/// `Calendar.YEAR`.
pub(crate) const YEAR: usize = 1;
/// `Calendar.MONTH`.
pub(crate) const MONTH: usize = 2;
/// `Calendar.DAY_OF_MONTH`.
pub(crate) const DAY_OF_MONTH: usize = 5;
/// `Calendar.DAY_OF_WEEK`.
pub(crate) const DAY_OF_WEEK: usize = 7;
/// `Calendar.AM_PM`.
pub(crate) const AM_PM: usize = 9;
/// `Calendar.HOUR`.
pub(crate) const HOUR: usize = 10;
/// `Calendar.HOUR_OF_DAY`.
pub(crate) const HOUR_OF_DAY: usize = 11;
/// `Calendar.MINUTE`.
pub(crate) const MINUTE: usize = 12;
/// `Calendar.SECOND`.
pub(crate) const SECOND: usize = 13;
/// `Calendar.MILLISECOND`.
pub(crate) const MILLISECOND: usize = 14;
/// `Calendar.ZONE_OFFSET`.
pub(crate) const ZONE_OFFSET: usize = 15;
/// `Calendar.DST_OFFSET`.
pub(crate) const DST_OFFSET: usize = 16;
/// `Calendar.FIELD_COUNT`.
const FIELD_COUNT: usize = 17;

/// Milliseconds in a day.
const DAY: i64 = 86_400_000;
/// The fixed day of 1970-01-01.
const EPOCH_OFFSET: i64 = 719_163;
/// The fixed day of the Gregorian cutover, 1582-10-15.
const CUTOVER: i64 = 577_736;
/// `getMinimum` of each field for `GregorianCalendar`.
const MINIMUM: [i32; FIELD_COUNT] = [0, 1, 0, 1, 0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, -46_800_000, 0];
/// `getMaximum` of each field.
const MAXIMUM: [i32; FIELD_COUNT] = [
    1,
    292_278_994,
    11,
    53,
    6,
    31,
    366,
    7,
    6,
    1,
    11,
    23,
    59,
    59,
    999,
    50_400_000,
    7_200_000,
];

/// The calendar fields and when each was set (`0` unset).
#[derive(Clone, Default)]
pub(crate) struct Fields {
    /// `fields`.
    values: [i32; FIELD_COUNT],
    /// `stamp`: `0` unset, from `2` the order of `set` calls.
    stamps: [i32; FIELD_COUNT],
    /// `nextStamp`.
    next: i32,
}

/// The fields `computeFields` derives from a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Computed {
    /// Every field.
    pub(crate) values: [i32; FIELD_COUNT],
}

impl Fields {
    /// A cleared calendar.
    pub(crate) fn new() -> Self {
        Self {
            next: 2,
            ..Self::default()
        }
    }

    /// `set(field, value)`.
    pub(crate) fn set(&mut self, field: usize, value: i32) {
        self.values[field] = value;
        self.stamps[field] = self.next;
        self.next += 1;
    }

    /// `CalendarBuilder.addYear`: a new value, the field keeping its place
    /// in the order.
    pub(crate) fn replace(&mut self, field: usize, value: i32) {
        self.values[field] = value;
    }

    /// `clear(field)`.
    pub(crate) fn clear(&mut self, field: usize) {
        self.values[field] = 0;
        self.stamps[field] = 0;
    }

    /// `isSet(field)`.
    fn is_set(&self, field: usize) -> bool {
        self.stamps[field] != 0
    }

    /// The value of a set field.
    pub(crate) fn get(&self, field: usize) -> Option<i32> {
        self.is_set(field).then_some(self.values[field])
    }

    /// `aggregateStamp`.
    fn aggregate(a: i32, b: i32) -> i32 {
        if a == 0 || b == 0 { 0 } else { a.max(b) }
    }

    /// `selectFields()`, for the date and hour groups these parsers set:
    /// the mask as a list of booleans per field.
    fn select(&self) -> [bool; FIELD_COUNT] {
        let mut mask = [false; FIELD_COUNT];
        mask[YEAR] = true;
        mask[ERA] = self.is_set(ERA);
        // Only DAY_OF_MONTH or nothing names the day: DAY_OF_WEEK alone
        // joins no group.
        mask[MONTH] = true;
        mask[DAY_OF_MONTH] = self.is_set(DAY_OF_MONTH) || !self.is_set(DAY_OF_WEEK);
        let hour_of_day = self.stamps[HOUR_OF_DAY];
        let hour = Self::aggregate(self.stamps[HOUR], self.stamps[AM_PM]);
        let mut best = hour.max(hour_of_day);
        if best == 0 {
            best = self.stamps[HOUR].max(self.stamps[AM_PM]);
        }
        if best != 0 {
            if best == hour_of_day {
                mask[HOUR_OF_DAY] = true;
            } else {
                mask[HOUR] = true;
                mask[AM_PM] = self.is_set(AM_PM);
            }
        }
        for field in [MINUTE, SECOND, MILLISECOND] {
            mask[field] = self.is_set(field);
        }
        for field in [ZONE_OFFSET, DST_OFFSET] {
            mask[field] = self.stamps[field] >= 2;
        }
        mask
    }

    /// `getFixedDate(cal, year, fieldMask)` with `julian` choosing the
    /// calendar system.
    fn fixed_date(&self, julian: bool, mut year: i32, mask: &[bool; FIELD_COUNT]) -> i64 {
        let mut month = 0;
        if mask[MONTH] {
            month = self.values[MONTH];
            if month > 11 {
                year = year.wrapping_add(month / 12);
                month %= 12;
            } else if month < 0 {
                year = year.wrapping_add(month.div_euclid(12));
                month = month.rem_euclid(12);
            }
        }
        let mut fixed = if julian {
            julian_fixed(i64::from(year), i64::from(month) + 1, 1)
        } else {
            gregorian_fixed(i64::from(year), i64::from(month) + 1, 1)
        };
        if mask[MONTH] && mask[DAY_OF_MONTH] && self.is_set(DAY_OF_MONTH) {
            fixed = fixed.wrapping_add(i64::from(self.values[DAY_OF_MONTH]) - 1);
        }
        fixed
    }

    /// `computeTime()` in `zone`: the time in milliseconds, or `None` where
    /// it throws `IllegalArgumentException` (a calendar that is not
    /// lenient).
    pub(crate) fn compute_time(&self, zone: &Zone, lenient: bool) -> Option<i64> {
        if !lenient {
            for field in 0..FIELD_COUNT {
                if self.stamps[field] >= 2
                    && !(MINIMUM[field]..=MAXIMUM[field]).contains(&self.values[field])
                {
                    return None;
                }
            }
        }
        let mask = self.select();
        let mut year = self.get(YEAR).unwrap_or(1970);
        let era = self.get(ERA).unwrap_or(1);
        if era == 0 {
            year = 1_i32.wrapping_sub(year);
        } else if era != 1 {
            return None;
        }
        let mut time_of_day: i64 = if mask[HOUR_OF_DAY] {
            i64::from(self.values[HOUR_OF_DAY])
        } else {
            let mut hours = i64::from(self.values[HOUR]);
            if mask[AM_PM] {
                hours += i64::from(12_i32.wrapping_mul(self.values[AM_PM]));
            }
            hours
        };
        time_of_day = time_of_day
            .wrapping_mul(60)
            .wrapping_add(i64::from(self.values[MINUTE]))
            .wrapping_mul(60)
            .wrapping_add(i64::from(self.values[SECOND]))
            .wrapping_mul(1000)
            .wrapping_add(i64::from(self.values[MILLISECOND]));
        let mut fixed = time_of_day / DAY;
        time_of_day %= DAY;
        while time_of_day < 0 {
            time_of_day += DAY;
            fixed -= 1;
        }
        let fixed = match year.cmp(&1582) {
            std::cmp::Ordering::Greater => {
                let gregorian = fixed.wrapping_add(self.fixed_date(false, year, &mask));
                if gregorian >= CUTOVER {
                    gregorian
                } else {
                    let julian = fixed.wrapping_add(self.fixed_date(true, year, &mask));
                    choose(gregorian, julian, lenient)?
                }
            }
            std::cmp::Ordering::Less => {
                let julian = fixed.wrapping_add(self.fixed_date(true, year, &mask));
                if julian < CUTOVER {
                    julian
                } else {
                    choose(julian, julian, lenient)?
                }
            }
            std::cmp::Ordering::Equal => {
                let julian = fixed.wrapping_add(self.fixed_date(true, year, &mask));
                let gregorian = fixed.wrapping_add(self.fixed_date(false, year, &mask));
                choose(gregorian, julian, lenient)?
            }
        };
        let mut millis = (fixed.wrapping_sub(EPOCH_OFFSET))
            .wrapping_mul(DAY)
            .wrapping_add(time_of_day);
        let (mut raw, mut dst) = if mask[ZONE_OFFSET] && mask[DST_OFFSET] {
            (0, 0)
        } else {
            match zone {
                Zone::Info(..) => zone.offsets_by_wall(millis),
                Zone::Fixed(..) => zone.offsets(millis),
            }
        };
        if mask[ZONE_OFFSET] {
            raw = self.values[ZONE_OFFSET];
        }
        if mask[DST_OFFSET] {
            dst = self.values[DST_OFFSET];
        }
        millis = millis.wrapping_sub(i64::from(raw.wrapping_add(dst)));
        if !lenient {
            let computed = compute_fields(
                millis,
                zone,
                mask[ZONE_OFFSET].then_some(raw),
                mask[DST_OFFSET].then_some(dst),
            );
            for field in 0..FIELD_COUNT {
                if self.stamps[field] >= 2 && computed.values[field] != self.values[field] {
                    return None;
                }
            }
        }
        Some(millis)
    }
}

/// The overlap and gap rules of `calculateFixedDate` once both dates are
/// known.
fn choose(gregorian: i64, julian: i64, lenient: bool) -> Option<i64> {
    if gregorian >= CUTOVER {
        // In an overlap the calendar's last system decides: a calendar
        // made now was last Gregorian.
        Some(gregorian)
    } else if julian < CUTOVER {
        Some(julian)
    } else if lenient {
        // A date in the gap: the Julian date, for compatibility.
        Some(julian)
    } else {
        None
    }
}

/// `BaseCalendar.getFixedDate` (Gregorian) for a month from 1 to 12.
fn gregorian_fixed(year: i64, month: i64, day: i64) -> i64 {
    let previous = year - 1;
    let mut days = day + 365 * previous + previous.div_euclid(4) - previous.div_euclid(100)
        + previous.div_euclid(400)
        + (367 * month - 362) / 12;
    if month > 2 {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        days -= if leap { 1 } else { 2 };
    }
    days
}

/// `JulianCalendar.getFixedDate` for a month from 1 to 12 (the year
/// normalized: 0 is 1 BC).
fn julian_fixed(year: i64, month: i64, day: i64) -> i64 {
    let mut days =
        -2 + 365 * (year - 1) + day + (year - 1).div_euclid(4) + (367 * month - 362) / 12;
    if month > 2 {
        days -= if year.rem_euclid(4) == 0 { 1 } else { 2 };
    }
    days
}

/// `computeFields` at `millis` in `zone`, with set zone fields kept.
pub(crate) fn compute_fields(
    millis: i64,
    zone: &Zone,
    raw: Option<i32>,
    dst: Option<i32>,
) -> Computed {
    let (zone_raw, zone_dst) = zone.offsets(millis);
    let raw = raw.unwrap_or(zone_raw);
    let dst = dst.unwrap_or(zone_dst);
    let local = millis.wrapping_add(i64::from(raw) + i64::from(dst));
    let days = local.div_euclid(DAY);
    let of_day = local.rem_euclid(DAY);
    let date = super::date_of_day(days);
    let mut values = [0; FIELD_COUNT];
    values[ERA] = i32::from(date.year > 0);
    values[YEAR] = i32::try_from(date.year_of_era()).unwrap_or(i32::MAX);
    values[MONTH] = i32::try_from(date.month).unwrap_or(1) - 1;
    values[DAY_OF_MONTH] = i32::try_from(date.day).unwrap_or(1);
    values[DAY_OF_WEEK] = i32::try_from((days + 4).rem_euclid(7) + 1).unwrap_or(1);
    let hour = i32::try_from(of_day / 3_600_000).unwrap_or(0);
    values[HOUR_OF_DAY] = hour;
    values[AM_PM] = hour / 12;
    values[HOUR] = hour % 12;
    values[MINUTE] = i32::try_from(of_day / 60_000 % 60).unwrap_or(0);
    values[SECOND] = i32::try_from(of_day / 1000 % 60).unwrap_or(0);
    values[MILLISECOND] = i32::try_from(of_day % 1000).unwrap_or(0);
    values[ZONE_OFFSET] = raw;
    values[DST_OFFSET] = dst;
    Computed { values }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() -> Zone {
        Zone::Fixed("UTC".to_owned(), 0)
    }

    fn date(fields: [i32; 6], lenient: bool) -> Option<String> {
        let mut calendar = Fields::new();
        for (field, value) in [YEAR, MONTH, DAY_OF_MONTH, HOUR_OF_DAY, MINUTE, SECOND]
            .into_iter()
            .zip(fields)
        {
            calendar.set(field, value);
        }
        calendar
            .compute_time(&utc(), lenient)
            .map(super::super::format_iso)
    }

    #[test]
    fn hybrid_dates() {
        assert_eq!(
            date([2001, 1, 3, 4, 5, 6], false).unwrap(),
            "2001-02-03T04:05:06Z"
        );
        assert_eq!(
            date([1500, 1, 29, 0, 0, 0], false).unwrap(),
            "1500-02-29T00:00:00Z"
        );
        assert_eq!(
            date([1582, 9, 4, 0, 0, 0], false).unwrap(),
            "1582-10-04T00:00:00Z"
        );
        assert_eq!(date([1582, 9, 10, 0, 0, 0], false), None);
        assert_eq!(
            date([1582, 9, 10, 0, 0, 0], true).unwrap(),
            "1582-10-20T00:00:00Z"
        );
        assert_eq!(date([2001, 1, 29, 0, 0, 0], false), None);
        assert_eq!(date([0, 0, 1, 0, 0, 0], false), None);
        assert_eq!(
            date([0, 0, 1, 0, 0, 0], true).unwrap(),
            "0001-01-01T00:00:00Z"
        );
        assert_eq!(
            date([2020, 12, 1, 0, 0, 0], true).unwrap(),
            "2021-01-01T00:00:00Z"
        );
    }
}
